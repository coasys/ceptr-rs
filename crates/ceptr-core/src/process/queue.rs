//! Process queue — manages multiple run contexts with round-robin scheduling.
//!
//! Maps from C: `Q` struct (ceptr_types.h:205), `_p_reduceq` (process.c:2126).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::path;

use super::{
    ReductionContext, ReductionError, RunState, NodeProcessState,
    p_step, unwind_to_point,
};
use crate::receptor::SignalUuid;

/// A deferred unblock request created by COMPLETE to wake a blocked process.
///
/// Stored on the completing context's `RunContext` so that
/// [`ProcessQueue::step`] can carry out the unblock after `p_step`
/// returns — this avoids needing the process queue inside reduce functions.
///
/// Maps from C: the wakeup path in `__r_cleanup_conversation` +
/// `__p_find_context` + `__p_unblock` (process.c:831-857).
#[derive(Debug)]
pub struct PendingUnblock {
    /// The context id of the blocked process to wake.
    pub target_process_id: usize,
    /// Path to the CONVERSE node in the blocked context's run tree.
    pub code_path: Vec<i32>,
    /// Cloned completion value to inject at the code path.
    pub with_value: NodeId,
}

/// Run context for a single executing process.
///
/// Tracks the execution position within a run tree and the current
/// state-machine state. Contexts form a call stack via `caller`.
///
/// Maps from C: `R` struct (ceptr_types.h:168).
pub struct RunContext {
    /// Unique context id within the queue.
    pub id: usize,
    /// Current state-machine state.
    pub state: RunState,
    /// Root of the run tree being executed.
    pub run_tree: NodeId,
    /// Current node being evaluated.
    pub node_pointer: NodeId,
    /// Cached parent of `node_pointer`.
    pub parent: Option<NodeId>,
    /// 1-based child index within parent (0 if root).
    pub idx: usize,
    /// ID of the calling context (for sub-process returns).
    pub caller: Option<usize>,
    /// Stack of conversation IDs (CONVERSE pushes, pops on exit).
    /// Maps from C: `R.conversation` linked list.
    pub conversation_stack: Vec<SignalUuid>,
    /// The signal that triggered this action (for SIGNAL_REF / RESPOND).
    /// Maps from C: the signal context available to action code.
    pub incoming_signal: Option<NodeId>,
    /// Last reduction error (for error handler invocation).
    pub err: ReductionError,
    /// Per-node state for multi-phase processes (COND, ITERATE).
    pub(super) process_state: HashMap<NodeId, NodeProcessState>,
    /// Deferred unblock request from COMPLETE — processed by
    /// [`ProcessQueue::step`] after `p_step` returns.
    pub pending_unblock: Option<PendingUnblock>,
    /// Run tree for a Pushed state — holds the new run tree NodeId
    /// to be executed as a child context. Set by `handle_pushed` in p_step,
    /// consumed by `ProcessQueue::step()`.
    ///
    /// Maps from C: the run tree passed to `__p_make_context` (process.c:1819).
    pub pending_run_tree: Option<NodeId>,
    /// When this context began execution.
    ///
    /// Maps from C: `R.start` (ceptr_types.h).
    pub start_time: Instant,
    /// Total wall-clock time elapsed during execution.
    ///
    /// Updated when the context completes (Done/Pop/Error).
    ///
    /// Maps from C: `R.elapsed` (ceptr_types.h).
    pub elapsed: Duration,
}

impl RunContext {
    /// Create a new context for a run tree. The node pointer starts at the
    /// code node (first child of the run tree).
    pub(super) fn new(id: usize, tree: &Tree, run_tree: NodeId) -> Self {
        let code = tree.child(run_tree, 1);
        RunContext {
            id,
            state: RunState::Eval,
            run_tree,
            node_pointer: code,
            parent: Some(run_tree),
            idx: 1,
            caller: None,
            conversation_stack: Vec::new(),
            incoming_signal: None,
            err: ReductionError::None,
            process_state: HashMap::new(),
            pending_unblock: None,
            pending_run_tree: None,
            start_time: Instant::now(),
            elapsed: Duration::ZERO,
        }
    }
}

/// Process queue managing active, blocked, and completed contexts.
///
/// Provides round-robin scheduling: each call to [`step`](Self::step)
/// advances the current active context by one state transition, then
/// rotates to the next. Contexts that finish or block are moved to
/// the appropriate list.
///
/// Maps from C: `Q` struct (ceptr_types.h:205).
pub struct ProcessQueue {
    /// All contexts indexed by id.
    pub(super) contexts: Vec<RunContext>,
    /// Active context ids (round-robin order).
    pub(super) active: VecDeque<usize>,
    /// Blocked context ids.
    pub blocked: Vec<usize>,
    /// Completed context ids.
    pub completed: Vec<usize>,
    /// Next context id to assign.
    next_id: usize,
}

impl ProcessQueue {
    /// Create an empty process queue.
    pub fn new() -> Self {
        ProcessQueue {
            contexts: Vec::new(),
            active: VecDeque::new(),
            blocked: Vec::new(),
            completed: Vec::new(),
            next_id: 0,
        }
    }

    /// Add a run tree to the queue, returning its context id.
    ///
    /// The run tree must already exist in `tree`. A new [`RunContext`] is
    /// created in [`Eval`](RunState::Eval) state and added to the active
    /// queue.
    pub fn add(&mut self, tree: &Tree, run_tree: NodeId) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let ctx = RunContext::new(id, tree, run_tree);
        // Ensure the contexts vec is large enough
        if id >= self.contexts.len() {
            self.contexts.resize_with(id + 1, || RunContext {
                id: 0,
                state: RunState::Done,
                run_tree: NodeId::sentinel(),
                node_pointer: NodeId::sentinel(),
                parent: None,
                idx: 0,
                caller: None,
                conversation_stack: Vec::new(),
                incoming_signal: None,
                err: ReductionError::None,
                process_state: HashMap::new(),
                pending_unblock: None,
                pending_run_tree: None,
                start_time: Instant::now(),
                elapsed: Duration::ZERO,
            });
        }
        self.contexts[id] = ctx;
        self.active.push_back(id);
        id
    }

    /// Number of active (running) contexts.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Number of blocked contexts.
    pub fn blocked_count(&self) -> usize {
        self.blocked.len()
    }

    /// Number of completed contexts.
    pub fn completed_count(&self) -> usize {
        self.completed.len()
    }

    /// Get a context by id.
    pub fn context(&self, id: usize) -> &RunContext {
        &self.contexts[id]
    }

    /// Set the incoming signal for a context (for SIGNAL_REF / RESPOND).
    pub fn set_incoming_signal(&mut self, ctx_id: usize, signal: NodeId) {
        self.contexts[ctx_id].incoming_signal = Some(signal);
    }

    /// Execute one step of the front active context.
    ///
    /// Returns the [`RunState`] after the step, or `None` if the active
    /// queue is empty. Contexts that reach [`Done`](RunState::Done) or
    /// [`Block`](RunState::Block) are moved to the appropriate list.
    ///
    /// Maps from one iteration of `_p_reduceq` (process.c:2126).
    pub fn step(&mut self, rctx: &mut ReductionContext) -> Option<RunState> {
        let ctx_id = self.active.pop_front()?;

        let new_state = p_step(rctx, &mut self.contexts[ctx_id]);

        // Handle pending unblock from COMPLETE before routing this context.
        // Maps from process.c:831-857 — when COMPLETE finds a wakeup
        // reference, the blocked process is restarted with the completion
        // value injected at the CONVERSE code path.
        if let Some(unblock_req) = self.contexts[ctx_id].pending_unblock.take() {
            let target_id = unblock_req.target_process_id;
            if let Some(pos) = self.blocked.iter().position(|&id| id == target_id) {
                self.blocked.remove(pos);
                // Find the CONVERSE node in the target's run tree and replace
                // it with the completion value.
                if let Some(code_point) = path::get_by_path(
                    rctx.tree,
                    self.contexts[target_id].run_tree,
                    &unblock_req.code_path,
                ) {
                    unwind_to_point(rctx.tree, code_point, unblock_req.with_value);
                    self.contexts[target_id].node_pointer = unblock_req.with_value;
                    self.contexts[target_id].parent = rctx.tree.parent(unblock_req.with_value);
                }
                self.contexts[target_id].state = RunState::Eval;
                self.active.push_front(target_id);
            }
        }

        match new_state {
            RunState::Done => {
                self.contexts[ctx_id].elapsed = self.contexts[ctx_id].start_time.elapsed();
                self.contexts[ctx_id].state = RunState::Done;
                self.completed.push(ctx_id);
            }
            RunState::Block => {
                self.contexts[ctx_id].state = RunState::Block;
                self.blocked.push(ctx_id);
            }
            RunState::Pushed => {
                // Create a new child context for the pushed run tree.
                // C (process.c:1819): *contextP = __p_make_context(run_tree, context, ...)
                let run_tree_id = self.contexts[ctx_id].pending_run_tree.take()
                    .expect("Pushed state requires pending_run_tree");
                let child_id = self.next_id;
                self.next_id += 1;
                let mut child_ctx = RunContext::new(child_id, rctx.tree, run_tree_id);
                // Establish caller/callee chain.
                // C (process.c:1357): context->caller = caller
                child_ctx.caller = Some(ctx_id);
                // Propagate conversation stack from parent.
                // C (process.c:1360): context->conversation = caller->conversation
                child_ctx.conversation_stack = self.contexts[ctx_id].conversation_stack.clone();
                // Propagate incoming signal from parent.
                child_ctx.incoming_signal = self.contexts[ctx_id].incoming_signal;

                // Store the child context
                if child_id >= self.contexts.len() {
                    self.contexts.resize_with(child_id + 1, || RunContext {
                        id: 0,
                        state: RunState::Done,
                        run_tree: NodeId::sentinel(),
                        node_pointer: NodeId::sentinel(),
                        parent: None,
                        idx: 0,
                        caller: None,
                        conversation_stack: Vec::new(),
                        incoming_signal: None,
                        err: ReductionError::None,
                        process_state: HashMap::new(),
                        pending_unblock: None,
                        pending_run_tree: None,
                        start_time: Instant::now(),
                        elapsed: Duration::ZERO,
                    });
                }
                self.contexts[child_id] = child_ctx;

                // Parent is parked (not in active queue) — it will be
                // resumed when the child context reaches Pop.
                // Child goes to front of active queue for immediate execution.
                // C: parent stays in queue but *contextP switches to child.
                // Rust: parent is removed from active, child added to front.
                self.contexts[ctx_id].state = RunState::Pushed;
                self.active.push_front(child_id);
            }
            RunState::Pop => {
                // Handle error handler result transfer.
                // C (process.c:1590-1597): if error handler ran, move its
                // result (child 3) to child 1 and clear the error.
                {
                    let ctx = &mut self.contexts[ctx_id];
                    if ctx.err != ReductionError::None {
                        let rt = ctx.run_tree;
                        if rctx.tree.children(rt) >= 3 {
                            let err_code = rctx.tree.detach(rt, 3);
                            let old = rctx.tree.replace(rt, 1, err_code);
                            rctx.tree.free(old);
                            ctx.err = ReductionError::None;
                        }
                    }
                }

                // Pop: check if this context has a caller to return to.
                // C (process.c:1609-1628): pop the context, return result to caller.
                if let Some(caller_id) = self.contexts[ctx_id].caller {
                    let child_err = self.contexts[ctx_id].err.clone();

                    if child_err == ReductionError::None {
                        // Extract the result from the child's run tree (child 1).
                        // C (process.c:1616): np = _t_detach_by_idx(ctx->run_tree, 1)
                        let child_run_tree = self.contexts[ctx_id].run_tree;
                        let result = rctx.tree.detach(child_run_tree, 1);

                        // Replace the process call node in parent's tree with the result.
                        // C (process.c:1617): _t_replace(context->parent, context->idx, np)
                        let parent_parent = self.contexts[caller_id].parent;
                        let parent_idx = self.contexts[caller_id].idx;
                        if let Some(pp) = parent_parent {
                            rctx.tree.replace(pp, parent_idx, result);
                        }

                        // Update parent's node pointer to the result.
                        // C (process.c:1619): context->node_pointer = np
                        self.contexts[caller_id].node_pointer = result;
                        self.contexts[caller_id].state = RunState::Eval;
                    } else {
                        // Propagate error to parent.
                        // C (process.c:1622): context->state = ctx->err
                        self.contexts[caller_id].err = child_err;
                        self.contexts[caller_id].state = RunState::Done;
                    }

                    // Clean up child context — free its run tree.
                    // C (process.c:1624): _t_free(ctx->run_tree)
                    let child_run_tree = self.contexts[ctx_id].run_tree;
                    rctx.tree.free(child_run_tree);

                    // Re-add parent to active queue for immediate resumption.
                    // Parent was parked (not in active queue) during Pushed state.
                    self.active.push_front(caller_id);

                    // Child context is done — record elapsed time and move to completed.
                    self.contexts[ctx_id].elapsed = self.contexts[ctx_id].start_time.elapsed();
                    self.contexts[ctx_id].state = RunState::Done;
                    self.completed.push(ctx_id);
                } else {
                    // Top-level context — completely done.
                    self.contexts[ctx_id].elapsed = self.contexts[ctx_id].start_time.elapsed();
                    self.contexts[ctx_id].state = RunState::Done;
                    self.completed.push(ctx_id);
                }
            }
            _ => {
                self.contexts[ctx_id].state = new_state;
                self.active.push_back(ctx_id);
            }
        }

        Some(new_state)
    }

    /// Run all active contexts to completion (or until all are blocked).
    ///
    /// Returns the first error encountered if any context ended with an
    /// error. If multiple contexts errored, use [`errors`](Self::errors)
    /// after this returns to inspect all of them.
    ///
    /// Maps from process.c:2195 (error aggregation improvement over C).
    pub fn reduce_all(&mut self, rctx: &mut ReductionContext) -> Result<(), ReductionError> {
        while !self.active.is_empty() {
            self.step(rctx);
        }
        // Check all contexts for errors (not just active ones)
        for ctx in &self.contexts {
            if ctx.err != ReductionError::None {
                return Err(ctx.err.clone());
            }
        }
        Ok(())
    }

    /// Collect all errors from completed contexts.
    ///
    /// Returns a vec of `(context_index, error)` pairs for every context
    /// that ended with a non-None error. Call after [`reduce_all`] to
    /// inspect per-context failures.
    ///
    /// Maps from C process.c:2195 @todo ("figure out what error we
    /// should be sending back here").
    pub fn errors(&self) -> Vec<(usize, ReductionError)> {
        self.contexts.iter().enumerate()
            .filter(|(_, ctx)| ctx.err != ReductionError::None)
            .map(|(i, ctx)| (i, ctx.err.clone()))
            .collect()
    }

    /// Check if a context is in the blocked list.
    ///
    /// Maps from `__p_find_context` (process.c:1410).
    pub fn is_blocked(&self, ctx_id: usize) -> bool {
        self.blocked.contains(&ctx_id)
    }

    /// Move a blocked context back to the active queue without modifying
    /// its tree state.  The caller is responsible for any tree updates
    /// (e.g. unwinding) before calling this.
    ///
    /// Maps from `__p_unblock` (process.c:1416).
    pub fn unblock(&mut self, ctx_id: usize) {
        if let Some(pos) = self.blocked.iter().position(|&id| id == ctx_id) {
            self.blocked.remove(pos);
            self.contexts[ctx_id].state = RunState::Eval;
            self.active.push_front(ctx_id);
        }
    }

    pub fn wakeup(&mut self, ctx_id: usize, rctx: &mut ReductionContext, result_sym: SemanticID, result_surface: Surface) {
        if let Some(pos) = self.blocked.iter().position(|&id| id == ctx_id) {
            self.blocked.remove(pos);
            let ctx = &mut self.contexts[ctx_id];
            // Replace the node_pointer with the result
            rctx.tree.morph(ctx.node_pointer, result_sym, result_surface);
            ctx.state = RunState::Eval;
            self.active.push_back(ctx_id);
        }
    }
}
