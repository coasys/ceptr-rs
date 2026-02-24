//! Process execution engine — tree reduction and system processes.
//!
//! The process engine reduces "run trees": trees where nodes represent
//! process invocations that get replaced by their computed results.
//!
//! ## Architecture
//!
//! The engine uses a state-machine queue — [`ProcessQueue`] manages multiple
//! [`RunContext`]s with round-robin scheduling, blocking, and wakeup.
//! Each call to [`ProcessQueue::step`] advances one context by one
//! state transition. The convenience function [`reduce`] wraps this in a
//! single-shot ProcessQueue for synchronous reductions.
//!
//! A run tree has structure:
//! ```text
//! (RUN_TREE
//!   (PROCESS_SYM param1 param2 ...)   ← code: reduced in-place
//!   (PARAMS original_param1 ...))     ← original parameters for PARAM_REF
//! ```
//!
//! ## System Processes
//!
//! | Process | Description |
//! |---------|-------------|
//! | `IF` | Conditional: `(IF cond true_branch false_branch)` |
//! | `DO` | Scope: `(DO (SCOPE expr1 expr2 ...))` → last expr |
//! | `ADD_INT`, `SUB_INT`, `MULT_INT`, `DIV_INT`, `MOD_INT` | Integer arithmetic |
//! | `EQ_INT`, `LT_INT`, `GT_INT`, `LTE_INT`, `GTE_INT` | Integer comparisons → `BOOLEAN` |
//! | `EQ_SYM` | Symbol equality → `BOOLEAN` |
//! | `CONCAT_STR` | String concatenation |
//! | `PARAM_REF` | Dereference a parameter by path |
//! | `NOOP` | Identity: returns first child unchanged |
//!
//! Maps from C: `process.c` (`_p_step`, `_p_reduceq`, `__p_reduce_sys_proc`).

mod queue;
mod control_flow;
mod arithmetic;
mod pattern;
mod instances;
mod defs;
mod signaling;
mod streams;
mod misc;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;
use ceptr_tree::path;
use tracing::{debug, trace};

use crate::receptor::{Conversation, PendingResponse, SignalUuid, WakeupRef};
use crate::stream::Stream;

use crate::{fmt_sym, dump};

// Re-export public API
pub use queue::{ProcessQueue, RunContext, PendingUnblock};
pub(crate) use pattern::fill_slots;

/// Errors that can occur during process reduction.
///
/// Maps from C: `enum ReductionError` (process.h). The C version uses
/// integer error codes; this enum provides type-safe equivalents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReductionError {
    /// No error (sentinel value).
    None,
    /// Division by zero in `DIV_INT` or `MOD_INT`.
    DivideByZero,
    /// Process received fewer parameters than its signature requires.
    TooFewParams,
    /// Process received more parameters than its signature allows.
    TooManyParams,
    /// Parameter type does not match the process signature.
    SignatureMismatch,
    /// Node's symbol is not a defined process.
    NotAProcess,
    /// Operand types are incompatible with the operation.
    IncompatibleType,
    /// Explicit raise from a RAISE process node.
    Raise,
    /// Continue: restart reduction at a different tree location.
    Continue,
    /// Process symbol has no known implementation.
    UnknownProcess(SemanticID),
    /// An error originating from tree operations.
    TreeError(String),
    /// THIS_SCOPE used outside of an active CONVERSE scope.
    NoConversation,
    /// TEMPLATE_SIGNATURE requires a semantic map but none was provided.
    /// Maps from C: `missingSemanticMapReductionErr`.
    MissingSemanticMap,
    /// TEMPLATE_SIGNATURE semantic map is missing a required slot.
    /// Maps from C: `mismatchSemanticMapReductionErr`.
    MismatchSemanticMap,
    /// Read from a dead (closed) stream.
    /// Maps from C: `deadStreamReadReductionErr`.
    DeadStreamRead,
    /// Structure of parameter doesn't match signature.
    /// Maps from C: `structureMismatchReductionErr`.
    StructureMismatch,
}

/// Build an error tree from a `ReductionError` and the code node where it occurred.
///
/// Creates a tree with the error symbol as root and an `ERROR_LOCATION` child
/// containing the path to the failing node.
///
/// Maps from `__p_buildErr` (process.c:1525).
pub(crate) fn build_error_tree(tree: &Tree, code: NodeId, err: &ReductionError) -> (SemanticID, Vec<i32>) {
    let err_sym = match err {
        ReductionError::TooFewParams => TOO_FEW_PARAMS_ERR,
        ReductionError::TooManyParams => TOO_MANY_PARAMS_ERR,
        ReductionError::DivideByZero => ZERO_DIVIDE_ERR,
        ReductionError::SignatureMismatch => SIGNATURE_MISMATCH_ERR,
        ReductionError::NotAProcess => NOT_A_PROCESS_ERR,
        ReductionError::IncompatibleType => INCOMPATIBLE_TYPE_ERR,
        ReductionError::TreeError(_) => UNIX_ERRNO_ERR,
        ReductionError::NoConversation => NOT_IN_SIGNAL_CONTEXT_ERR,
        ReductionError::MissingSemanticMap => MISSING_SEMANTIC_MAP_ERR,
        ReductionError::MismatchSemanticMap => MISMATCH_SEMANTIC_MAP_ERR,
        ReductionError::DeadStreamRead => DEAD_STREAM_READ_ERR,
        ReductionError::StructureMismatch => STRUCTURE_MISMATCH_ERR,
        _ => REDUCTION_ERROR_SYMBOL,
    };
    let path = path::get_path(tree, code);
    (err_sym, path)
}

/// Construct a full error tree node from a `ReductionError` and the code node.
///
/// Returns a new tree root `(ERR_SYM (ERROR_LOCATION path) [extra...])`.
///
/// Maps from `__p_buildErr` (process.c:1525).
pub(crate) fn build_error_tree_node(tree: &mut Tree, code: NodeId, err: &ReductionError) -> NodeId {
    let (err_sym, err_path) = build_error_tree(tree, code, err);
    let err_root = tree.new_root(err_sym);
    tree.new_child(err_root, ERROR_LOCATION);
    let loc = tree.child(err_root, 1);
    *tree.surface_mut(loc) = Surface::TreePath(err_path);

    // For TreeError, attach the message as a second child
    if let ReductionError::TreeError(msg) = err {
        tree.new_str(err_root, TEST_STR_SYMBOL, msg);
    }

    err_root
}

/// Result of a process reduction step.
///
/// Maps from C: the return value of `__p_reduce_sys_proc` which can be
/// `noErr` (Done), `Eval` (re-evaluate this node), `Block` (waiting for
/// external event), or an error code.
enum ProcessResult {
    /// Process reduced successfully; node is now a value. Ascend.
    Done,
    /// Process modified the tree and needs re-evaluation at the current node.
    /// Used by IF, COND, ITERATE after replacing code with a new subtree.
    ReEval,
    /// Process is waiting for an external event (signal response, stream data).
    Block,
    /// Process encountered an error.
    Error(ReductionError),
    /// User-defined process invocation: a new run tree has been built and
    /// needs to be executed as a child context. The NodeId is the new run tree.
    ///
    /// Maps from C: `context->state = Pushed` (process.c:1815).
    Pushed(NodeId),
}

/// State for multi-phase COND evaluation.
/// Maps from C: `CondState` (process.c:515).
#[derive(Debug, Clone)]
enum CondPhase {
    /// Evaluating condition expressions.
    EvalConditions,
    /// Evaluating the chosen body.
    EvalResult,
}

#[derive(Debug, Clone)]
struct CondState {
    phase: CondPhase,
    /// Clone of original conditions subtree (consumed as we iterate).
    conditions: NodeId,
}

/// Iteration type (determined on first evaluation).
/// Maps from C: `IterateType` enum.
#[derive(Debug, Clone, Copy, PartialEq)]
enum IterateType {
    Unknown,
    Count,
    Cond,
    OnSymbol,
}

/// State for multi-phase ITERATE evaluation.
/// Maps from C: `IterationState` (process.c:1057).
#[derive(Debug, Clone)]
struct IterateState {
    phase: IteratePhase,
    iter_type: IterateType,
    count: i32,
    /// Clone of the original code (condition + body) for re-cloning each iteration.
    code_clone: NodeId,
    /// For OnSymbol iteration: NodeIds of instances to iterate over.
    instances_list: Vec<NodeId>,
    /// Current index into instances_list.
    instance_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum IteratePhase {
    EvalCondition,
    EvalBody,
}

/// Per-node process state for multi-phase processes (COND, ITERATE).
enum NodeProcessState {
    Cond(CondState),
    Iterate(IterateState),
    /// Tracks the conversation UUID registered by a CONVERSE node on first
    /// visit (before children are reduced).
    Converse(SignalUuid),
}

/// Execution context providing mutable access to all receptor subsystems
/// needed during process reduction.
///
/// Created by [`Receptor::reduction_context`](crate::receptor::Receptor::reduction_context)
/// via split-borrowing, or by constructing one manually for tree-only
/// reductions (backward compatibility with existing tests).
///
/// Maps from C: the combination of `Q *q` → `q->r` (Receptor pointer)
/// that is threaded through `_p_step` and `__p_reduce_sys_proc`.
pub struct ReductionContext<'a> {
    /// Mutable access to the semantic tree.
    pub tree: &'a mut Tree,
    /// Instance store: symbol → list of instance NodeIds.
    pub instances: &'a mut HashMap<SemanticID, Vec<Option<NodeId>>>,
    /// Pending responses: outstanding requests awaiting replies.
    pub pending_responses: &'a mut Vec<PendingResponse>,
    /// Active conversation scopes.
    pub conversations: &'a mut Vec<Conversation>,
    /// This receptor's address (used by SELF_ADDR, signal FROM_ADDRESS).
    pub receptor_addr: SemanticID,
    /// Stream table for STREAM_* process operations.
    pub streams: &'a mut Vec<Stream>,
    /// Cached pending_signals NodeId in the tree.
    pub pending_signals: NodeId,
    /// Semantic table for runtime definitions (DEF_SYMBOL, DEF_STRUCTURE, etc.).
    /// `None` for tree-only test contexts.
    pub sem_table: Option<&'a mut ceptr_tree::semantic::SemTable>,
    /// Expectations subtree NodeId for LISTEN to register expectations.
    /// `None` for tree-only test contexts.
    pub expectations: Option<NodeId>,
    /// The receptor's context number for new definitions.
    pub receptor_context: u32,
    /// Debug flag — toggled by MAGIC_DEBUG.
    /// Maps from C: `debugging(D_SIGNALS)` / `debug_enable`/`debug_disable`.
    pub debug_on: bool,
    /// Quit flag — set by MAGIC_QUIT.
    /// Maps from C: `__r_kill(G_vm->r)` (process.c:1288).
    pub quit_requested: bool,
}


// === State-machine execution framework ===
// Maps from C: R struct (ceptr_types.h:168), Q struct (ceptr_types.h:205),
// _p_step (process.c:1350), _p_reduceq (process.c:2126).

/// State of a running process context.
///
/// Maps from the state values in C's `R.state` field. Negative values
/// are control-flow states; zero is completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// Evaluate the node at `node_pointer`.
    Eval,
    /// Move down to the next unevaluated child.
    Descend,
    /// Move up to the parent after children are done.
    Ascend,
    /// Return from a called sub-process.
    Pop,
    /// Process completed successfully.
    Done,
    /// Process is waiting for an external event.
    Block,
    /// A user-defined process or RUN_TREE was pushed — the queue handler
    /// creates a new child context. The `RunContext.pending_run_tree` field
    /// holds the run tree NodeId.
    ///
    /// Maps from C: `Pushed` state (process.h), handled by the queue not
    /// by `_p_step` (process.c:1815).
    Pushed,
}

/// Execute one state-machine step for a run context.
///
/// Maps from `_p_step` (process.c:1350).
fn p_step(rctx: &mut ReductionContext, ctx: &mut RunContext) -> RunState {
    match ctx.state {
        RunState::Eval => {
            let sym = rctx.tree.symbol(ctx.node_pointer);

            // Handle PARAM_REF / SIGNAL_REF inline (doesn't need child reduction)
            if semeq(sym, PARAM_REF) {
                let _ = misc::reduce_param_ref(rctx.tree, ctx.run_tree, ctx.node_pointer);
                return RunState::Ascend;
            }
            if semeq(sym, SIGNAL_REF) {
                let _ = misc::reduce_signal_ref(rctx.tree, ctx, ctx.node_pointer);
                return RunState::Ascend;
            }

            // PARAMETER: resolve parameter reference and replace this node.
            if semeq(sym, PARAMETER) {
                match misc::reduce_parameter(rctx, ctx, ctx.node_pointer) {
                    Ok(()) => return RunState::Ascend,
                    Err(e) => { ctx.err = e; return RunState::Done; }
                }
            }

            if is_process(sym) {
                // QUOTE: skip child evaluation — pass child through unchanged
                if semeq(sym, QUOTE) {
                    let code = ctx.node_pointer;
                    trace!(target: "ceptr::step", "reducing {}", fmt_sym(sym));
                    match control_flow::reduce_quote(rctx.tree, code) {
                        Ok(()) => {
                            trace!(target: "ceptr::step", "  => {}", fmt_sym(rctx.tree.symbol(code)));
                            return RunState::Ascend;
                        }
                        Err(e) => { ctx.err = e; return RunState::Done; }
                    }
                }

                // CONVERSE: register conversation on first visit (before
                // children are reduced) so THIS_SCOPE can find it.
                if semeq(sym, CONVERSE) && !ctx.process_state.contains_key(&ctx.node_pointer) {
                    let parent_id = ctx.conversation_stack.last().copied();
                    let conv_id = crate::receptor::SignalUuid::new();
                    let code_path = path::get_path(rctx.tree, ctx.node_pointer);
                    let wakeup = WakeupRef {
                        process_id: ctx.id,
                        code_path: code_path.iter().map(|&x| x as usize).collect(),
                    };
                    // S11: Extract END_CONDITIONS from CONVERSE child 2 if present.
                    // C (process.c:1770): until = _t_child(np, 2)
                    let end_conditions = {
                        let np = ctx.node_pointer;
                        let nc = rctx.tree.children(np);
                        let mut ec = None;
                        for i in 2..=nc {
                            let child = rctx.tree.child(np, i);
                            if semeq(rctx.tree.symbol(child), END_CONDITIONS) {
                                ec = Some(rctx.tree.clone_subtree(child));
                                break;
                            }
                        }
                        ec
                    };
                    rctx.conversations.push(Conversation {
                        id: conv_id,
                        parent_id,
                        active: true,
                        wakeup: Some(wakeup),
                        end_conditions,
                    });
                    ctx.conversation_stack.push(conv_id);
                    ctx.process_state.insert(ctx.node_pointer, NodeProcessState::Converse(conv_id));
                }

                // Check if all children have been evaluated.
                let child_count = rctx.tree.children(ctx.node_pointer);
                for i in 1..=child_count {
                    let child = rctx.tree.child(ctx.node_pointer, i);
                    if contains_process(rctx.tree, child) {
                        ctx.idx = i;
                        trace!(target: "ceptr::step", "descend into child {} of {}", i, fmt_sym(sym));
                        return RunState::Descend;
                    }
                }
                // All children are values — reduce this process.
                let code = ctx.node_pointer;

                // Check if this is a user-defined process (no native Rust implementation).
                // C (process.c:1804): if (!is_sys_process(s)) { ... }
                if sym.is_process() && !has_native_impl(sym) {
                    // User-defined process: build a run tree and push a new context.
                    if let Some(ref sem) = rctx.sem_table {
                        // Validate signature first.
                        // C (process.c:1809): __p_check_signature(sem, s, np, context->sem_map)
                        if let Err(e) = check_signature_full(rctx.tree, code, sem, None) {
                            ctx.err = e;
                            return RunState::Done;
                        }
                        match make_run_tree_from_def(rctx.tree, sem, sym, code, None) {
                            Ok(run_tree_id) => {
                                debug!(target: "ceptr::step", "Pushed: user-defined process {}",
                                    fmt_sym(sym));
                                return handle_pushed(rctx, ctx, run_tree_id);
                            }
                            Err(e) => {
                                ctx.err = e;
                                return RunState::Done;
                            }
                        }
                    } else {
                        // No SemTable — can't look up user process code
                        ctx.err = ReductionError::UnknownProcess(sym);
                        return RunState::Done;
                    }
                }

                // System process — reduce inline.
                trace!(target: "ceptr::step", "reducing {}",
                    dump(rctx.tree, code));
                match reduce_sys_proc(rctx, ctx, code) {
                    ProcessResult::Done => {
                        trace!(target: "ceptr::step", "  => {}",
                            dump(rctx.tree, code));
                        RunState::Ascend
                    }
                    ProcessResult::ReEval => {
                        trace!(target: "ceptr::step", "  re-eval {}", fmt_sym(rctx.tree.symbol(code)));
                        RunState::Eval
                    }
                    ProcessResult::Block => {
                        trace!(target: "ceptr::step", "  blocked on {}", fmt_sym(rctx.tree.symbol(code)));
                        RunState::Block
                    }
                    ProcessResult::Pushed(run_tree_id) => {
                        // System process returned a RUN_TREE (e.g., INITIATE_PROTOCOL).
                        // Treat as a function call with a new context.
                        // C (process.c:1838-1855): redoReduction with RUN_TREE.
                        handle_pushed(rctx, ctx, run_tree_id)
                    }
                    ProcessResult::Error(ReductionError::Continue) => {
                        // CONTINUE: unwind to a target code point
                        let code = ctx.node_pointer;
                        if rctx.tree.children(code) >= 2 {
                            let at_node = rctx.tree.child(code, 1);
                            if let Surface::TreePath(ref p) = rctx.tree.surface(at_node) {
                                let path_vec = p.clone();
                                if let Some(target) = path::get_by_path(rctx.tree, ctx.run_tree, &path_vec) {
                                    let with = rctx.tree.detach(code, 2);
                                    let parent = rctx.tree.parent(target);
                                    unwind_to_point(rctx.tree, target, with);
                                    ctx.node_pointer = with;
                                    ctx.parent = parent;
                                    return RunState::Eval;
                                }
                            }
                        }
                        ctx.err = ReductionError::Continue;
                        RunState::Done
                    }
                    ProcessResult::Error(e) => {
                        // Check if run tree has error handler (3rd child).
                        // C (process.c:1893-1923): If run_tree has 3+ children,
                        // invoke child 3 as error handler instead of terminating.
                        if rctx.tree.children(ctx.run_tree) >= 3 {
                            // Build structured error info and add as PARAMS (child 4).
                            // C (process.c:1909-1914): adds PARAMS with error tree.
                            let err_tree = build_error_tree_node(rctx.tree, code, &e);
                            let err_params = rctx.tree.new_child(ctx.run_tree, PARAMS);
                            rctx.tree.reparent(err_tree, err_params);

                            // Switch to error handler code (child 3).
                            // C (process.c:1917-1919).
                            ctx.err = e;
                            let error_handler = rctx.tree.child(ctx.run_tree, 3);
                            ctx.node_pointer = error_handler;
                            ctx.parent = Some(ctx.run_tree);
                            ctx.idx = 3;
                            RunState::Eval
                        } else {
                            ctx.err = e.clone();
                            RunState::Done
                        }
                    }
                }
            } else {
                // Data node — check if any child subtree contains processes.
                let child_count = rctx.tree.children(ctx.node_pointer);
                for i in 1..=child_count {
                    let child = rctx.tree.child(ctx.node_pointer, i);
                    if contains_process(rctx.tree, child) {
                        ctx.idx = i;
                        return RunState::Descend;
                    }
                }
                RunState::Ascend
            }
        }
        RunState::Descend => {
            // Move node_pointer down to the child at ctx.idx
            let child = rctx.tree.child(ctx.node_pointer, ctx.idx);
            ctx.parent = Some(ctx.node_pointer);
            ctx.node_pointer = child;
            RunState::Eval
        }
        RunState::Ascend => {
            // Move back up to parent
            if let Some(parent) = ctx.parent {
                ctx.node_pointer = parent;
                ctx.parent = rctx.tree.parent(parent);
                ctx.idx = rctx.tree.node_index(parent);
                // Check if we've reached the run_tree root
                if parent == ctx.run_tree {
                    return RunState::Pop;
                }
                RunState::Eval
            } else {
                RunState::Pop
            }
        }
        RunState::Pop => {
            // At the run tree root.
            // C (process.c:1587-1628): Pop handling.
            //
            // Error handler result transfer and caller return are both
            // handled in ProcessQueue::step() since they need access to
            // the caller context or other queue state.
            //
            // Return Pop to let the queue handle everything.
            RunState::Pop
        }
        RunState::Pushed => {
            // Pushed is handled by the queue, not by p_step.
            // This state should not be stepped again.
            RunState::Pushed
        }
        RunState::Done | RunState::Block => {
            // Terminal states — no transition
            ctx.state
        }
    }
}

/// Set up a Pushed state for a user-defined process or RUN_TREE execution.
///
/// Stores the run tree on the context for the queue handler to pick up,
/// and returns `RunState::Pushed`.
///
/// Maps from C: `context->state = Pushed; *contextP = __p_make_context(...)`
/// (process.c:1815-1819).
fn handle_pushed(
    _rctx: &mut ReductionContext,
    ctx: &mut RunContext,
    run_tree_id: NodeId,
) -> RunState {
    ctx.pending_run_tree = Some(run_tree_id);
    RunState::Pushed
}

/// Unwind to a code point and replace it with a new subtree.
/// Maps from `__p_unwind_to_point` (process.c:382).
fn unwind_to_point(tree: &mut Tree, code_point: NodeId, with: NodeId) {
    if let Some(parent) = tree.parent(code_point) {
        let idx = tree.node_index(code_point);
        tree.replace(parent, idx, with);
    }
}

/// Reduce a run tree to completion using the state-machine process queue.
/// Maps from _p_reduce / _p_reduceq (process.c:1506, 2126).
///
/// This creates a single-shot ProcessQueue, adds the run tree, and
/// runs it to completion. For reductions with full receptor context,
/// use [`reduce_with_context`] instead.
pub fn reduce(tree: &mut Tree, run_tree: NodeId) -> Result<(), ReductionError> {
    let mut instances = HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = Vec::new();
    let mut rctx = ReductionContext {
        tree,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(0, 0, 0),
        streams: &mut streams,
        pending_signals: NodeId::sentinel(),
        sem_table: None,
        expectations: None,
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };
    reduce_with_context(&mut rctx, run_tree)
}

/// Reduce a run tree with full receptor context via a single-shot ProcessQueue.
pub fn reduce_with_context(rctx: &mut ReductionContext, run_tree: NodeId) -> Result<(), ReductionError> {
    debug!(target: "ceptr::step", "reduce: {}", dump(rctx.tree, run_tree));
    let mut queue = ProcessQueue::new();
    let id = queue.add(rctx.tree, run_tree);
    queue.reduce_all(rctx)?;
    // Check if the context ended with an error
    let ctx = queue.context(id);
    if ctx.err != ReductionError::None {
        return Err(ctx.err.clone());
    }
    Ok(())
}

/// Check if a symbol represents a process (needs reduction).
pub fn is_process(sym: SemanticID) -> bool {
    // System processes from base_defs
    semeq(sym, IF) || semeq(sym, ADD_INT) || semeq(sym, SUB_INT)
        || semeq(sym, MULT_INT) || semeq(sym, DIV_INT) || semeq(sym, MOD_INT)
        || semeq(sym, EQ_INT) || semeq(sym, LT_INT) || semeq(sym, GT_INT)
        || semeq(sym, LTE_INT) || semeq(sym, GTE_INT)
        || semeq(sym, CONCAT_STR)
        || semeq(sym, DO)
        || semeq(sym, NOOP)
        || semeq(sym, EQ_SYM)
        || semeq(sym, PARAM_REF)
        || semeq(sym, SIGNAL_REF)
        // Phase B1: pure processes
        || semeq(sym, COND)
        || semeq(sym, QUOTE)
        || semeq(sym, DISSOLVE)
        || semeq(sym, RAISE)
        || semeq(sym, POP_PATH)
        || semeq(sym, CONTRACT_STR)
        || semeq(sym, EXPAND_STR)
        || semeq(sym, CONTINUE)
        // Phase B2: stateful processes
        || semeq(sym, ITERATE)
        // Phase B5: pattern matching processes
        || semeq(sym, MATCH)
        || semeq(sym, FILL)
        // Phase B4: definition processes
        || semeq(sym, SELF_ADDR)
        || semeq(sym, GET_LABEL)
        // Phase B4: definition processes (runtime)
        || semeq(sym, DEF_SYMBOL)
        || semeq(sym, DEF_STRUCTURE)
        || semeq(sym, DEF_PROCESS)
        || semeq(sym, DEF_RECEPTOR)
        || semeq(sym, DEF_PROTOCOL)
        // Phase B6: signaling processes
        || semeq(sym, SAY)
        || semeq(sym, RESPOND)
        || semeq(sym, REQUEST)
        || semeq(sym, LISTEN)
        || semeq(sym, CONVERSE)
        || semeq(sym, THIS_SCOPE)
        // Phase B7: stream processes
        || semeq(sym, STREAM_READ)
        || semeq(sym, STREAM_WRITE)
        || semeq(sym, STREAM_ALIVE)
        || semeq(sym, STREAM_CLOSE)
        // Instance store processes
        || semeq(sym, NEW)
        || semeq(sym, GET)
        || semeq(sym, DEL)
        // Additional pattern matching
        || semeq(sym, FILL_FROM_MATCH)
        // Conversation / protocol
        || semeq(sym, COMPLETE)
        || semeq(sym, TRANSCODE)
        || semeq(sym, INITIATE_PROTOCOL)
        // Meta
        || semeq(sym, MAGIC)
        // Clock
        || semeq(sym, make_timestamp)
        // User-defined processes: any symbol with semtype == SEM_TYPE_PROCESS
        // that isn't already listed above. Maps from C: is_process() checks
        // s.semtype == SEM_TYPE_PROCESS.
        || sym.is_process()
}

/// Check if a process symbol has a built-in Rust implementation in `reduce_sys_proc`.
///
/// This is the explicit list of processes with native implementations.
/// User-defined processes (those with `semtype == SEM_TYPE_PROCESS` but
/// NOT in this list) are handled by looking up their code in SemTable.
fn has_native_impl(sym: SemanticID) -> bool {
    semeq(sym, IF) || semeq(sym, ADD_INT) || semeq(sym, SUB_INT)
        || semeq(sym, MULT_INT) || semeq(sym, DIV_INT) || semeq(sym, MOD_INT)
        || semeq(sym, EQ_INT) || semeq(sym, LT_INT) || semeq(sym, GT_INT)
        || semeq(sym, LTE_INT) || semeq(sym, GTE_INT)
        || semeq(sym, CONCAT_STR)
        || semeq(sym, DO)
        || semeq(sym, NOOP)
        || semeq(sym, EQ_SYM)
        || semeq(sym, PARAM_REF)
        || semeq(sym, SIGNAL_REF)
        || semeq(sym, COND)
        || semeq(sym, QUOTE)
        || semeq(sym, DISSOLVE)
        || semeq(sym, RAISE)
        || semeq(sym, POP_PATH)
        || semeq(sym, CONTRACT_STR)
        || semeq(sym, EXPAND_STR)
        || semeq(sym, CONTINUE)
        || semeq(sym, ITERATE)
        || semeq(sym, MATCH)
        || semeq(sym, FILL)
        || semeq(sym, SELF_ADDR)
        || semeq(sym, GET_LABEL)
        || semeq(sym, DEF_SYMBOL)
        || semeq(sym, DEF_STRUCTURE)
        || semeq(sym, DEF_PROCESS)
        || semeq(sym, DEF_RECEPTOR)
        || semeq(sym, DEF_PROTOCOL)
        || semeq(sym, SAY)
        || semeq(sym, RESPOND)
        || semeq(sym, REQUEST)
        || semeq(sym, LISTEN)
        || semeq(sym, CONVERSE)
        || semeq(sym, THIS_SCOPE)
        || semeq(sym, STREAM_READ)
        || semeq(sym, STREAM_WRITE)
        || semeq(sym, STREAM_ALIVE)
        || semeq(sym, STREAM_CLOSE)
        || semeq(sym, NEW)
        || semeq(sym, GET)
        || semeq(sym, DEL)
        || semeq(sym, FILL_FROM_MATCH)
        || semeq(sym, COMPLETE)
        || semeq(sym, TRANSCODE)
        || semeq(sym, INITIATE_PROTOCOL)
        || semeq(sym, MAGIC)
        || semeq(sym, make_timestamp)
}

/// Check if a symbol is a system process (context == SYS_CONTEXT).
///
/// Maps from C: `is_sys_process(s)` macro (sys_defs.h:18).
fn is_sys_process(sym: SemanticID) -> bool {
    sym.is_process() && sym.context == 0
}

/// Build a run tree for a user-defined process invocation.
///
/// Clones the process code via `rclone_subtree`, creates:
/// ```text
/// (RUN_TREE
///   <cloned_code>          ← deep clone with RUN_NODE flags
///   (PARAMS p1 p2 ...))   ← params detached from the call site
/// ```
///
/// If `sem_map` is provided, applies `fill_slots` to the run tree.
///
/// Maps from C: `_p_make_run_tree` (process.c:1974).
fn make_run_tree_from_def(
    tree: &mut Tree,
    sem_table: &ceptr_tree::semantic::SemTable,
    process: SemanticID,
    call_node: NodeId,
    _sem_map: Option<NodeId>,
) -> Result<NodeId, ReductionError> {
    // Look up the process code
    let code_src = sem_table.get_process_code(process)
        .ok_or(ReductionError::UnknownProcess(process))?;

    // Create the run tree
    let run_tree = tree.new_root(RUN_TREE);

    // Clone the code using rclone (sets RUN_NODE flags)
    let code_clone = tree.rclone_subtree(code_src);
    tree.add(run_tree, code_clone);

    // Create PARAMS node and move all params from the call site
    let params = tree.new_child(run_tree, PARAMS);
    let num_params = tree.children(call_node);
    for _ in 0..num_params {
        // Always detach child 1 since children shift down
        let param = tree.detach(call_node, 1);
        tree.add(params, param);
    }

    // Apply semantic map if provided.
    // C (process.c:2003): if (sem_map) __t_fill_template(t, sem_map, true);
    if let Some(sem_map_id) = _sem_map {
        // Extract the map entries from the SEMANTIC_MAP tree
        let map = extract_sem_map(tree, sem_map_id);
        pattern::fill_slots(tree, run_tree, &map);
    }

    Ok(run_tree)
}

/// Extract semantic map entries from a SEMANTIC_MAP tree node.
///
/// Returns a vec of `(ref_type_sym, ref_value_sym, value_node)` tuples
/// suitable for [`fill_slots`].
///
/// The SEMANTIC_MAP structure is:
/// ```text
/// (SEMANTIC_MAP
///   (SEMANTIC_LINK (USAGE:ref_sym) (REPLACEMENT_VALUE <value>))
///   ...)
/// ```
///
/// Maps from C: the SEMANTIC_MAP tree structure used by `__t_fill_template`.
fn extract_sem_map(tree: &Tree, sem_map: NodeId) -> Vec<(SemanticID, SemanticID, NodeId)> {
    let mut map = Vec::new();
    for i in 1..=tree.children(sem_map) {
        let link = tree.child(sem_map, i);
        if !semeq(tree.symbol(link), SEMANTIC_LINK) {
            continue;
        }
        if tree.children(link) < 2 {
            continue;
        }
        let ref_node = tree.child(link, 1);
        let ref_type = tree.symbol(ref_node);
        let ref_sym = tree.surface(ref_node).as_symbol();
        let repl_val = tree.child(link, 2);
        // REPLACEMENT_VALUE's first child is the actual value
        if tree.children(repl_val) >= 1 {
            let value = tree.child(repl_val, 1);
            map.push((ref_type, ref_sym, value));
        }
    }
    map
}

/// Check whether a subtree rooted at `id` contains any process nodes.
fn contains_process(tree: &Tree, id: NodeId) -> bool {
    if is_process(tree.symbol(id)) {
        return true;
    }
    for i in 1..=tree.children(id) {
        if contains_process(tree, tree.child(id, i)) {
            return true;
        }
    }
    false
}

/// Returns the expected (min, max) parameter count for a process symbol.
fn process_param_bounds(sym: SemanticID) -> (usize, Option<usize>) {
    if semeq(sym, NOOP) { return (1, None); }

    // Arithmetic: 2 operands
    if semeq(sym, ADD_INT) || semeq(sym, SUB_INT) || semeq(sym, MULT_INT)
        || semeq(sym, DIV_INT) || semeq(sym, MOD_INT)
    { return (2, Some(2)); }

    // Integer comparisons: 2 operands
    if semeq(sym, EQ_INT) || semeq(sym, LT_INT) || semeq(sym, GT_INT)
        || semeq(sym, LTE_INT) || semeq(sym, GTE_INT)
    { return (2, Some(2)); }

    if semeq(sym, EQ_SYM) { return (2, Some(2)); }

    // String ops
    if semeq(sym, CONCAT_STR) { return (1, None); }
    if semeq(sym, EXPAND_STR) { return (1, Some(1)); }
    if semeq(sym, CONTRACT_STR) { return (1, None); }

    // Control flow
    if semeq(sym, IF) { return (3, Some(3)); }
    if semeq(sym, COND) { return (1, None); }
    if semeq(sym, DO) { return (1, None); }
    if semeq(sym, QUOTE) { return (1, Some(1)); }
    if semeq(sym, DISSOLVE) { return (1, Some(1)); }
    if semeq(sym, RAISE) { return (0, None); }
    if semeq(sym, CONTINUE) { return (0, None); }
    if semeq(sym, POP_PATH) { return (2, Some(3)); }
    if semeq(sym, ITERATE) { return (1, None); }

    // Pattern matching
    if semeq(sym, MATCH) { return (2, Some(3)); }
    if semeq(sym, FILL) { return (2, Some(2)); }
    if semeq(sym, FILL_FROM_MATCH) { return (3, Some(3)); }

    // Instance store
    if semeq(sym, NEW) { return (2, Some(2)); }
    if semeq(sym, GET) { return (1, None); }
    if semeq(sym, DEL) { return (1, None); }

    // Definition
    if semeq(sym, SELF_ADDR) { return (1, None); }
    if semeq(sym, GET_LABEL) { return (1, None); }
    if semeq(sym, DEF_SYMBOL) { return (1, Some(1)); }
    if semeq(sym, DEF_STRUCTURE) { return (1, Some(1)); }
    if semeq(sym, DEF_PROCESS) { return (1, Some(1)); }
    if semeq(sym, DEF_RECEPTOR) { return (1, Some(1)); }
    if semeq(sym, DEF_PROTOCOL) { return (1, Some(1)); }

    // Signaling
    if semeq(sym, SAY) { return (4, None); }
    if semeq(sym, RESPOND) { return (2, None); }
    if semeq(sym, REQUEST) { return (5, None); }
    if semeq(sym, LISTEN) { return (3, None); }
    if semeq(sym, CONVERSE) { return (1, None); }
    if semeq(sym, THIS_SCOPE) { return (0, None); }

    // Streams
    if semeq(sym, STREAM_READ) { return (0, None); }
    if semeq(sym, STREAM_WRITE) { return (1, None); }
    if semeq(sym, STREAM_ALIVE) { return (0, None); }
    if semeq(sym, STREAM_CLOSE) { return (0, None); }

    // Conversation / protocol
    if semeq(sym, COMPLETE) { return (1, None); }
    if semeq(sym, TRANSCODE) { return (1, None); }
    if semeq(sym, INITIATE_PROTOCOL) { return (1, None); }

    // Meta
    if semeq(sym, MAGIC) { return (0, None); }

    // Clock
    if semeq(sym, make_timestamp) { return (0, None); }

    // PARAM_REF / SIGNAL_REF
    if semeq(sym, PARAM_REF) { return (0, None); }
    if semeq(sym, SIGNAL_REF) { return (0, None); }

    // Unknown process — don't constrain
    (0, None)
}

/// Validate parameter count for a process node.
fn check_signature(tree: &Tree, code: NodeId) -> Result<(), ReductionError> {
    let sym = tree.symbol(code);
    let count = tree.children(code);
    let (min, max) = process_param_bounds(sym);

    if count < min {
        return Err(ReductionError::TooFewParams);
    }
    if let Some(max_val) = max {
        if count > max_val {
            return Err(ReductionError::TooManyParams);
        }
    }
    Ok(())
}

/// Full signature validation using PROCESS_SIGNATURE from SemTable.
///
/// Validates each parameter against its SIGNATURE_* spec in the process's
/// stored PROCESS_SIGNATURE. The signature structure is:
///
/// ```text
/// (PROCESS_SIGNATURE
///   (OUTPUT_SIGNATURE (SIGNATURE_LABEL ...) type_spec)
///   (INPUT_SIGNATURE (SIGNATURE_LABEL ...) type_spec [SIGNATURE_OPTIONAL])
///   (INPUT_SIGNATURE ...)
///   (TEMPLATE_SIGNATURE (EXPECTED_SLOT ...) ...))
/// ```
///
/// Type specs (child 2 of INPUT_SIGNATURE, per C def.h InputSigSemVariantsIdx=2):
/// - `SIGNATURE_STRUCTURE`: parameter's symbol must have the specified structure
/// - `SIGNATURE_SYMBOL`: parameter must have the exact specified symbol
/// - `SIGNATURE_PROCESS`: parameter must have the exact specified process symbol
/// - `SIGNATURE_ANY`: any parameter accepted
/// - `SIGNATURE_PASSTHRU`: any parameter accepted (pass-through)
///
/// Maps from `__p_check_signature` (process.c:291).
fn check_signature_full(
    tree: &Tree,
    code: NodeId,
    sem_table: &ceptr_tree::semantic::SemTable,
    sem_map: Option<NodeId>,
) -> Result<(), ReductionError> {
    let sym = tree.symbol(code);
    let sig_root = match sem_table.get_process_signature(sym) {
        Some(sig) => sig,
        None => return check_signature(tree, code), // fallback to count-based
    };

    let sig_child_count = tree.children(sig_root);
    let param_count = tree.children(code);

    // Walk signature children, counting INPUT_SIGNATUREs and validating types.
    // C (process.c:299): loop starts at i=2 (skipping OUTPUT_SIGNATURE at child 1).
    let mut input_sigs: usize = 0;
    let mut param_idx: usize = 0;

    for sig_i in 1..=sig_child_count {
        let sig_child = tree.child(sig_root, sig_i);
        let sig_child_sym = tree.symbol(sig_child);

        if semeq(sig_child_sym, OUTPUT_SIGNATURE) {
            continue; // skip output signature
        }

        if semeq(sig_child_sym, TEMPLATE_SIGNATURE) {
            // Validate semantic map completeness.
            // C (process.c:343-371): check that sem_map has all EXPECTED_SLOTs.
            let Some(sem_map_id) = sem_map else {
                return Err(ReductionError::MissingSemanticMap);
            };

            // Build hash set of all semantic references in the sem_map
            let mut map_hashes = std::collections::HashSet::new();
            for k in 1..=tree.children(sem_map_id) {
                let link = tree.child(sem_map_id, k);
                // Each SEMANTIC_LINK has a USAGE child whose surface is the ref symbol
                if tree.children(link) >= 1 {
                    let usage = tree.child(link, 1);
                    let h = ceptr_tree::serialize::tree_hash(tree, usage);
                    map_hashes.insert(h);
                }
            }

            // Check each EXPECTED_SLOT in the TEMPLATE_SIGNATURE
            for j in 1..=tree.children(sig_child) {
                let slot = tree.child(sig_child, j);
                if tree.children(slot) >= 1 {
                    let slot_ref = tree.child(slot, 1);
                    let h = ceptr_tree::serialize::tree_hash(tree, slot_ref);
                    if !map_hashes.contains(&h) {
                        return Err(ReductionError::MismatchSemanticMap);
                    }
                }
            }
            continue;
        }

        if !semeq(sig_child_sym, INPUT_SIGNATURE) {
            continue; // skip unknown signature children
        }

        input_sigs += 1;
        param_idx += 1;

        // C (process.c:309): InputSigOptionalIdx = 3
        let is_optional = tree.children(sig_child) >= 3
            && semeq(tree.symbol(tree.child(sig_child, 3)), SIGNATURE_OPTIONAL);

        // Check if we have a param for this input sig
        if param_idx > param_count {
            if is_optional {
                input_sigs -= 1; // don't count optional params not provided
                continue;
            }
            return Err(ReductionError::TooFewParams);
        }

        let param = tree.child(code, param_idx);
        let param_sym = tree.symbol(param);

        // C (process.c:308): type spec is at InputSigSemVariantsIdx = child 2
        if tree.children(sig_child) < 2 {
            continue; // no type spec → accept anything
        }
        let type_spec = tree.child(sig_child, 2);
        let type_sym = tree.symbol(type_spec);

        if semeq(type_sym, SIGNATURE_ANY) || semeq(type_sym, SIGNATURE_PASSTHRU) {
            continue; // accept anything
        }

        if semeq(type_sym, SIGNATURE_SYMBOL) {
            // C (process.c:323-327): exact symbol match
            let expected = tree.surface(type_spec).as_symbol();
            if !semeq(param_sym, expected) {
                return Err(ReductionError::SignatureMismatch);
            }
        } else if semeq(type_sym, SIGNATURE_STRUCTURE) {
            // C (process.c:318-321): structure match
            let expected_structure = tree.surface(type_spec).as_symbol();
            // Special case: TREE structure accepts anything (process.c:320)
            if !semeq(expected_structure, TREE) {
                if let Some(param_structure) = sem_table.get_symbol_structure(param_sym) {
                    if !semeq(param_structure, expected_structure) {
                        return Err(ReductionError::StructureMismatch);
                    }
                } else {
                    // Can't look up param's structure — mismatch
                    return Err(ReductionError::StructureMismatch);
                }
            }
        } else if semeq(type_sym, SIGNATURE_PROCESS) {
            // C (process.c:331-337): parameter must be the expected process symbol
            let expected = tree.surface(type_spec).as_symbol();
            if !semeq(param_sym, expected) {
                return Err(ReductionError::SignatureMismatch);
            }
        }
        // Other signature types (SIGNATURE_RECEPTOR, SIGNATURE_PROTOCOL): accept
    }

    // Final count check: C (process.c:374-376)
    if param_count > input_sigs {
        return Err(ReductionError::TooManyParams);
    }
    if param_count < input_sigs {
        return Err(ReductionError::TooFewParams);
    }

    Ok(())
}

/// Reduce a system process node in place.
/// Maps from __p_reduce_sys_proc (process.c:395).
fn reduce_sys_proc(
    rctx: &mut ReductionContext,
    run_ctx: &mut RunContext,
    code: NodeId,
) -> ProcessResult {
    let sym = rctx.tree.symbol(code);
    let run_tree = run_ctx.run_tree;

    // Validate parameter counts and types.
    // Use full signature validation when SemTable is available,
    // fall back to count-based checks otherwise.
    if let Some(ref sem) = rctx.sem_table {
        if let Err(e) = check_signature_full(rctx.tree, code, sem, None) {
            return ProcessResult::Error(e);
        }
    } else if let Err(e) = check_signature(rctx.tree, code) {
        return ProcessResult::Error(e);
    }

    // Helper: wrap Result<(), ReductionError> → ProcessResult
    macro_rules! wrap {
        ($e:expr) => {
            match $e {
                Ok(()) => ProcessResult::Done,
                Err(e) => ProcessResult::Error(e),
            }
        };
    }

    if semeq(sym, PARAM_REF) { return wrap!(misc::reduce_param_ref(rctx.tree, run_tree, code)); }
    if semeq(sym, SIGNAL_REF) { return wrap!(misc::reduce_signal_ref(rctx.tree, run_ctx, code)); }
    if semeq(sym, NOOP) { return wrap!(reduce_to_child(rctx.tree, code, 1)); }

    // IF: replace code node with chosen branch, then ReEval if it's a process
    if semeq(sym, IF) { return control_flow::reduce_if_sm(rctx, code); }

    if semeq(sym, DO) { return control_flow::reduce_do(rctx.tree, code); }

    // Arithmetic
    if semeq(sym, ADD_INT) { return wrap!(arithmetic::reduce_int_binop(rctx.tree, code, |a, b| Ok(a + b))); }
    if semeq(sym, SUB_INT) { return wrap!(arithmetic::reduce_int_binop(rctx.tree, code, |a, b| Ok(a - b))); }
    if semeq(sym, MULT_INT) { return wrap!(arithmetic::reduce_int_binop(rctx.tree, code, |a, b| Ok(a * b))); }
    if semeq(sym, DIV_INT) {
        return wrap!(arithmetic::reduce_int_binop(rctx.tree, code, |a, b| {
            if b == 0 { Err(ReductionError::DivideByZero) } else { Ok(a / b) }
        }));
    }
    if semeq(sym, MOD_INT) {
        return wrap!(arithmetic::reduce_int_binop(rctx.tree, code, |a, b| {
            if b == 0 { Err(ReductionError::DivideByZero) } else { Ok(a % b) }
        }));
    }

    // Comparisons
    if semeq(sym, EQ_INT) { return wrap!(arithmetic::reduce_int_cmp(rctx.tree, code, |a, b| a == b)); }
    if semeq(sym, LT_INT) { return wrap!(arithmetic::reduce_int_cmp(rctx.tree, code, |a, b| a < b)); }
    if semeq(sym, GT_INT) { return wrap!(arithmetic::reduce_int_cmp(rctx.tree, code, |a, b| a > b)); }
    if semeq(sym, LTE_INT) { return wrap!(arithmetic::reduce_int_cmp(rctx.tree, code, |a, b| a <= b)); }
    if semeq(sym, GTE_INT) { return wrap!(arithmetic::reduce_int_cmp(rctx.tree, code, |a, b| a >= b)); }

    if semeq(sym, EQ_SYM) { return wrap!(arithmetic::reduce_eq_sym(rctx.tree, code)); }
    if semeq(sym, CONCAT_STR) { return wrap!(arithmetic::reduce_concat_str(rctx.tree, code)); }

    // Control flow
    if semeq(sym, COND) { return control_flow::reduce_cond_sm(rctx, run_ctx, code); }
    if semeq(sym, QUOTE) { return wrap!(control_flow::reduce_quote(rctx.tree, code)); }
    if semeq(sym, DISSOLVE) { return wrap!(control_flow::reduce_dissolve(rctx.tree, code)); }
    if semeq(sym, RAISE) { return ProcessResult::Error(ReductionError::Raise); }
    if semeq(sym, POP_PATH) { return wrap!(control_flow::reduce_pop_path(rctx.tree, code)); }
    if semeq(sym, CONTRACT_STR) { return wrap!(arithmetic::reduce_contract_str(rctx.tree, code)); }
    if semeq(sym, EXPAND_STR) { return wrap!(arithmetic::reduce_expand_str(rctx.tree, code)); }
    if semeq(sym, CONTINUE) { return ProcessResult::Error(ReductionError::Continue); }

    // Stateful processes
    if semeq(sym, ITERATE) { return control_flow::reduce_iterate_sm(rctx, run_ctx, code); }

    // Pattern matching
    if semeq(sym, MATCH) { return wrap!(pattern::reduce_match(rctx.tree, code)); }
    if semeq(sym, FILL) { return wrap!(pattern::reduce_fill(rctx.tree, code)); }
    if semeq(sym, FILL_FROM_MATCH) { return wrap!(pattern::reduce_fill_from_match(rctx.tree, code)); }

    // Instance store
    if semeq(sym, NEW) { return wrap!(instances::reduce_new(rctx, code)); }
    if semeq(sym, GET) { return wrap!(instances::reduce_get(rctx, code)); }
    if semeq(sym, DEL) { return wrap!(instances::reduce_del(rctx, code)); }

    // Definition / introspection
    if semeq(sym, SELF_ADDR) { return wrap!(defs::reduce_self_addr(rctx, code)); }
    if semeq(sym, GET_LABEL) { return wrap!(defs::reduce_get_label(rctx.tree, code)); }
    if semeq(sym, DEF_SYMBOL) { return wrap!(defs::reduce_def_symbol(rctx, code)); }
    if semeq(sym, DEF_STRUCTURE) { return wrap!(defs::reduce_def_structure(rctx, code)); }
    if semeq(sym, DEF_PROCESS) { return wrap!(defs::reduce_def_process(rctx, code)); }
    if semeq(sym, DEF_RECEPTOR) { return wrap!(defs::reduce_def_receptor(rctx, code)); }
    if semeq(sym, DEF_PROTOCOL) { return wrap!(defs::reduce_def_protocol(rctx, code)); }

    // Signaling
    if semeq(sym, SAY) { return wrap!(signaling::reduce_say(rctx, run_ctx, code)); }
    if semeq(sym, RESPOND) { return wrap!(signaling::reduce_respond(rctx, run_ctx, code)); }
    if semeq(sym, REQUEST) { return signaling::reduce_request(rctx, run_ctx, code); }
    if semeq(sym, LISTEN) { return signaling::reduce_listen(rctx, run_ctx, code); }
    if semeq(sym, CONVERSE) { return signaling::reduce_converse(rctx, run_ctx, code); }
    if semeq(sym, THIS_SCOPE) { return wrap!(signaling::reduce_this_scope(rctx.tree, run_ctx, code)); }

    // Streams
    if semeq(sym, STREAM_READ) { return streams::reduce_stream_read(rctx, code); }
    if semeq(sym, STREAM_WRITE) { return wrap!(streams::reduce_stream_write(rctx, code)); }
    if semeq(sym, STREAM_ALIVE) { return wrap!(streams::reduce_stream_alive(rctx, code)); }
    if semeq(sym, STREAM_CLOSE) { return wrap!(streams::reduce_stream_close(rctx, code)); }

    // Conversation / protocol
    if semeq(sym, COMPLETE) { return signaling::reduce_complete(rctx, run_ctx, code); }
    if semeq(sym, TRANSCODE) { return misc::reduce_transcode(rctx, code); }
    if semeq(sym, INITIATE_PROTOCOL) { return misc::reduce_initiate_protocol(rctx, code); }

    // Meta
    if semeq(sym, MAGIC) { return wrap!(misc::reduce_magic(rctx, code)); }

    // Clock
    if semeq(sym, make_timestamp) { return wrap!(misc::reduce_make_timestamp(rctx.tree, code)); }

    ProcessResult::Error(ReductionError::UnknownProcess(sym))
}

// === Helpers ===

/// Extract i32 from a node's surface
fn get_int(tree: &Tree, node: NodeId) -> Result<i32, ReductionError> {
    match tree.surface(node) {
        Surface::Integer(n) => Ok(*n),
        Surface::Boolean(b) => Ok(if *b { 1 } else { 0 }),
        _ => Err(ReductionError::IncompatibleType),
    }
}

/// Replace a node with one of its children (in-place).
fn reduce_to_child(tree: &mut Tree, code: NodeId, child_idx: usize) -> Result<(), ReductionError> {
    if child_idx > tree.children(code) {
        return Err(ReductionError::TooFewParams);
    }

    let child = tree.child(code, child_idx);
    let child_sym = tree.symbol(child);
    let child_surface = tree.surface(child).clone();

    // Clone the child's children before we free everything
    let cloned_grandchildren: Vec<NodeId> = (1..=tree.children(child))
        .map(|i| tree.clone_subtree(tree.child(child, i)))
        .collect();

    // Morph code to match the child
    tree.morph(code, child_sym, child_surface);

    // Free all original children of code
    while tree.children(code) > 0 {
        tree.free(tree.child(code, 1));
    }

    // Attach cloned grandchildren
    for gc in cloned_grandchildren {
        tree.reparent(gc, code);
    }

    Ok(())
}

/// Build a run tree for a system process with given parameters.
/// Maps from _p_make_run_tree (process.c:1379).
///
/// Structure: (RUN_TREE (process params...) (PARAMS original_params...))
pub fn make_run_tree(tree: &mut Tree, process: SemanticID, params: &[(SemanticID, Surface)]) -> NodeId {
    let rt = tree.new_root(RUN_TREE);

    // Code node: the process with its parameters as children
    let code = tree.new_child(rt, process);
    for (sym, surface) in params {
        let child = tree.new_child(code, *sym);
        *tree.surface_mut(child) = surface.clone();
    }

    // Params node: copy of original parameters
    let params_node = tree.new_child(rt, PARAMS);
    for (sym, surface) in params {
        let child = tree.new_child(params_node, *sym);
        *tree.surface_mut(child) = surface.clone();
    }

    rt
}
