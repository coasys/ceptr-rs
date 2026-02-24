//! Control flow process reductions: IF, COND, ITERATE, DO, QUOTE, DISSOLVE.
//!
//! These processes use `ProcessResult::ReEval` and per-node state in
//! `RunContext.process_state` to implement multi-phase evaluation.

use ceptr_tree::{NodeId, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::{semeq, NULL_SYMBOL};

use super::{
    ReductionContext, ReductionError, ProcessResult, NodeProcessState,
    CondPhase, CondState, IteratePhase, IterateState, IterateType,
    is_process, reduce_to_child,
};
use super::queue::RunContext;

/// IF (state machine): pick branch, replace code node, return ReEval if new code is a process.
/// Maps from IF_ID case (process.c:510).
pub(super) fn reduce_if_sm(rctx: &mut ReductionContext, code: NodeId) -> ProcessResult {
    if rctx.tree.children(code) < 3 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    // Condition is already reduced (all children evaluated before reduce_sys_proc)
    let cond_val = match rctx.tree.surface(rctx.tree.child(code, 1)) {
        Surface::Boolean(b) => *b,
        Surface::Integer(n) => *n != 0,
        _ => false,
    };

    let branch_idx = if cond_val { 2 } else { 3 };
    match reduce_to_child(rctx.tree, code, branch_idx) {
        Ok(()) => {
            // If the replacement is itself a process, we need to re-evaluate
            if is_process(rctx.tree.symbol(code)) {
                ProcessResult::ReEval
            } else {
                ProcessResult::Done
            }
        }
        Err(e) => ProcessResult::Error(e),
    }
}

/// COND (state machine): multi-phase conditional evaluation.
/// Maps from COND_ID case (process.c:515).
///
/// Phase 1 (EvalConditions): Check each condition. If true, load body and transition
/// to EvalResult. If false, try next condition.
/// Phase 2 (EvalResult): Body has been evaluated. Clean up and return result.
pub(super) fn reduce_cond_sm(
    rctx: &mut ReductionContext,
    run_ctx: &mut RunContext,
    code: NodeId,
) -> ProcessResult {
    let state = run_ctx.process_state.remove(&code);

    match state {
        None => {
            // First call: initialize state. Clone the conditions subtree.
            if rctx.tree.children(code) == 0 {
                return ProcessResult::Error(ReductionError::TooFewParams);
            }
            let conditions_orig = rctx.tree.child(code, 1);
            let conditions_clone = rctx.tree.clone_subtree(conditions_orig);

            // Try first condition pair
            cond_eval_next(rctx, run_ctx, code, conditions_clone)
        }
        Some(NodeProcessState::Cond(cstate)) => {
            match cstate.phase {
                CondPhase::EvalConditions => {
                    // Child 1 was the condition — check its value
                    let result = rctx.tree.child(code, 1);
                    let cond_val = match rctx.tree.surface(result) {
                        Surface::Boolean(b) => *b,
                        Surface::Integer(n) => *n != 0,
                        _ => false,
                    };
                    // Remove the evaluated condition from code
                    rctx.tree.free(rctx.tree.child(code, 1));

                    if cond_val {
                        // Condition true: load the body from the current pair
                        let pair = rctx.tree.child(cstate.conditions, 1);
                        // Child 2 of the pair is the body (child 1 was the condition)
                        let body = rctx.tree.clone_subtree(rctx.tree.child(pair, 2));
                        rctx.tree.add(code, body);
                        rctx.tree.free(cstate.conditions);
                        run_ctx.process_state.insert(code, NodeProcessState::Cond(CondState {
                            phase: CondPhase::EvalResult,
                            conditions: NodeId::sentinel(),
                        }));
                        ProcessResult::ReEval
                    } else {
                        // Condition false: remove this pair and try next
                        rctx.tree.free(rctx.tree.child(cstate.conditions, 1));
                        cond_eval_next(rctx, run_ctx, code, cstate.conditions)
                    }
                }
                CondPhase::EvalResult => {
                    // Body has been evaluated. The result is in child 1.
                    // Morph code to the result.
                    let result = rctx.tree.child(code, 1);
                    let sym = rctx.tree.symbol(result);
                    let surface = rctx.tree.surface(result).clone();
                    let children: Vec<NodeId> = (1..=rctx.tree.children(result))
                        .map(|i| rctx.tree.clone_subtree(rctx.tree.child(result, i)))
                        .collect();
                    rctx.tree.morph(code, sym, surface);
                    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                    for c in children { rctx.tree.reparent(c, code); }
                    ProcessResult::Done
                }
            }
        }
        _ => ProcessResult::Error(ReductionError::IncompatibleType),
    }
}

/// Helper: try the next condition in a COND evaluation.
fn cond_eval_next(
    rctx: &mut ReductionContext,
    run_ctx: &mut RunContext,
    code: NodeId,
    conditions: NodeId,
) -> ProcessResult {
    if rctx.tree.children(conditions) == 0 {
        // No more conditions — return NULL
        rctx.tree.free(conditions);
        rctx.tree.morph(code, NULL_SYMBOL, Surface::None);
        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
        return ProcessResult::Done;
    }

    let pair = rctx.tree.child(conditions, 1);
    let pair_sym = rctx.tree.symbol(pair);

    if semeq(pair_sym, COND_ELSE) {
        // ELSE clause: load its body directly
        let body = rctx.tree.clone_subtree(rctx.tree.child(pair, 1));
        // Clear code's children and add body
        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
        rctx.tree.add(code, body);
        rctx.tree.free(conditions);
        run_ctx.process_state.insert(code, NodeProcessState::Cond(CondState {
            phase: CondPhase::EvalResult,
            conditions: NodeId::sentinel(),
        }));
        ProcessResult::ReEval
    } else {
        // COND_PAIR: load the condition (child 1) for evaluation
        let cond = rctx.tree.clone_subtree(rctx.tree.child(pair, 1));
        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
        rctx.tree.add(code, cond);
        run_ctx.process_state.insert(code, NodeProcessState::Cond(CondState {
            phase: CondPhase::EvalConditions,
            conditions,
        }));
        ProcessResult::ReEval
    }
}

/// ITERATE (state machine): multi-phase loop evaluation.
/// Maps from ITERATE_ID case (process.c:1057).
///
/// Phase EvalCondition: Evaluate condition/count to determine loop continuation.
/// Phase EvalBody: Evaluate body, then re-check condition.
pub(super) fn reduce_iterate_sm(
    rctx: &mut ReductionContext,
    run_ctx: &mut RunContext,
    code: NodeId,
) -> ProcessResult {
    let state = run_ctx.process_state.remove(&code);

    match state {
        None => {
            // First call: determine iteration type from child 2 (already evaluated)
            if rctx.tree.children(code) < 3 {
                return ProcessResult::Error(ReductionError::TooFewParams);
            }
            // Clone the original code for re-cloning body/condition each iteration
            let code_clone = rctx.tree.clone_subtree(code);
            let cond_node = rctx.tree.child(code, 2);
            let cond_surface = rctx.tree.surface(cond_node).clone();

            match cond_surface {
                Surface::Integer(count) => {
                    if count <= 0 {
                        // Zero iterations: return NULL
                        rctx.tree.free(code_clone);
                        rctx.tree.morph(code, NULL_SYMBOL, Surface::None);
                        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                        return ProcessResult::Done;
                    }
                    let istate = IterateState {
                        phase: IteratePhase::EvalBody,
                        iter_type: IterateType::Count,
                        count: count - 1, // we're about to evaluate body once
                        code_clone,
                        instances_list: Vec::new(),
                        instance_index: 0,
                    };
                    // Load body for evaluation
                    let body = rctx.tree.clone_subtree(rctx.tree.child(code_clone, 3));
                    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                    rctx.tree.add(code, body);
                    run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                    ProcessResult::ReEval
                }
                Surface::Boolean(b) => {
                    if !b {
                        rctx.tree.free(code_clone);
                        rctx.tree.morph(code, NULL_SYMBOL, Surface::None);
                        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                        return ProcessResult::Done;
                    }
                    let istate = IterateState {
                        phase: IteratePhase::EvalBody,
                        iter_type: IterateType::Cond,
                        count: 0,
                        code_clone,
                        instances_list: Vec::new(),
                        instance_index: 0,
                    };
                    let body = rctx.tree.clone_subtree(rctx.tree.child(code_clone, 3));
                    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                    rctx.tree.add(code, body);
                    run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                    ProcessResult::ReEval
                }
                Surface::Symbol(sym) => {
                    // OnSymbol: iterate over all instances of this symbol.
                    // C (process.c:1070-1093): uses _a_get_instances().
                    let instances_list: Vec<NodeId> = rctx.instances
                        .get(&sym)
                        .map(|bucket| bucket.iter().filter_map(|e| *e).collect())
                        .unwrap_or_default();

                    if instances_list.is_empty() {
                        rctx.tree.free(code_clone);
                        rctx.tree.morph(code, NULL_SYMBOL, Surface::None);
                        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                        return ProcessResult::Done;
                    }

                    let istate = IterateState {
                        phase: IteratePhase::EvalBody,
                        iter_type: IterateType::OnSymbol,
                        count: instances_list.len() as i32,
                        code_clone,
                        instances_list,
                        instance_index: 0,
                    };

                    // Load body for first iteration
                    let body = rctx.tree.clone_subtree(rctx.tree.child(code_clone, 3));
                    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                    rctx.tree.add(code, body);
                    run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                    ProcessResult::ReEval
                }
                _ => {
                    rctx.tree.free(code_clone);
                    ProcessResult::Error(ReductionError::IncompatibleType)
                }
            }
        }
        Some(NodeProcessState::Iterate(mut istate)) => {
            match istate.phase {
                IteratePhase::EvalCondition => {
                    // Condition has been evaluated; check it
                    let result = rctx.tree.child(code, 1);
                    let cond_val = match rctx.tree.surface(result) {
                        Surface::Boolean(b) => *b,
                        Surface::Integer(n) => *n != 0,
                        _ => false,
                    };

                    if !cond_val {
                        // Done: condition is false
                        rctx.tree.free(istate.code_clone);
                        rctx.tree.morph(code, NULL_SYMBOL, Surface::None);
                        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                        return ProcessResult::Done;
                    }

                    // Load body for next iteration
                    let body = rctx.tree.clone_subtree(rctx.tree.child(istate.code_clone, 3));
                    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                    rctx.tree.add(code, body);
                    istate.phase = IteratePhase::EvalBody;
                    run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                    ProcessResult::ReEval
                }
                IteratePhase::EvalBody => {
                    // Body evaluated. Result is in child 1.
                    // Save last result in case we're done
                    let result = rctx.tree.child(code, 1);
                    let last_sym = rctx.tree.symbol(result);
                    let last_surface = rctx.tree.surface(result).clone();
                    let last_children: Vec<NodeId> = (1..=rctx.tree.children(result))
                        .map(|i| rctx.tree.clone_subtree(rctx.tree.child(result, i)))
                        .collect();

                    match istate.iter_type {
                        IterateType::Count => {
                            if istate.count <= 0 {
                                // Done: all iterations complete
                                rctx.tree.free(istate.code_clone);
                                rctx.tree.morph(code, last_sym, last_surface);
                                while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                                for c in last_children { rctx.tree.reparent(c, code); }
                                return ProcessResult::Done;
                            }
                            istate.count -= 1;
                            // Load body for next iteration
                            let body = rctx.tree.clone_subtree(rctx.tree.child(istate.code_clone, 3));
                            while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                            for c in last_children { rctx.tree.free(c); }
                            rctx.tree.add(code, body);
                            istate.phase = IteratePhase::EvalBody;
                            run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                            ProcessResult::ReEval
                        }
                        IterateType::Cond => {
                            // Re-evaluate the condition
                            let cond = rctx.tree.clone_subtree(rctx.tree.child(istate.code_clone, 2));
                            while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                            for c in last_children { rctx.tree.free(c); }
                            rctx.tree.add(code, cond);
                            istate.phase = IteratePhase::EvalCondition;
                            run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                            ProcessResult::ReEval
                        }
                        IterateType::OnSymbol => {
                            istate.instance_index += 1;
                            if istate.instance_index >= istate.instances_list.len() {
                                // Done: all instances processed
                                rctx.tree.free(istate.code_clone);
                                rctx.tree.morph(code, last_sym, last_surface);
                                while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                                for c in last_children { rctx.tree.reparent(c, code); }
                                return ProcessResult::Done;
                            }
                            // Load body for next iteration
                            let body = rctx.tree.clone_subtree(rctx.tree.child(istate.code_clone, 3));
                            while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
                            for c in last_children { rctx.tree.free(c); }
                            rctx.tree.add(code, body);
                            istate.phase = IteratePhase::EvalBody;
                            run_ctx.process_state.insert(code, NodeProcessState::Iterate(istate));
                            ProcessResult::ReEval
                        }
                        _ => {
                            rctx.tree.free(istate.code_clone);
                            for c in last_children { rctx.tree.free(c); }
                            ProcessResult::Error(ReductionError::IncompatibleType)
                        }
                    }
                }
            }
        }
        _ => ProcessResult::Error(ReductionError::IncompatibleType),
    }
}

/// DO: `(DO (SCOPE expr1 expr2 ...) [BOOLEAN]*)` — returns last expression.
///
/// After extracting the scope's return value, checks any trailing BOOLEAN
/// children (siblings of SCOPE within the DO node).  If any BOOLEAN has a
/// non-zero (true) surface value the process transitions to [`Block`]
/// state instead of completing normally.
///
/// Maps from process.c:485-508.
pub(super) fn reduce_do(tree: &mut Tree, code: NodeId) -> ProcessResult {
    if tree.children(code) == 0 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    let scope = tree.child(code, 1);
    let scope_children = tree.children(scope);

    // Check trailing BOOLEAN children (siblings of SCOPE in DO node).
    // Maps from process.c:500-507.
    let mut should_block = false;
    for i in 2..=tree.children(code) {
        let trailing = tree.child(code, i);
        if semeq(tree.symbol(trailing), BOOLEAN) {
            if let Surface::Integer(v) = tree.surface(trailing) {
                if *v != 0 { should_block = true; }
            }
        }
    }

    if scope_children == 0 {
        tree.morph(code, NULL_SYMBOL, Surface::None);
        while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
        return if should_block { ProcessResult::Block } else { ProcessResult::Done };
    }

    // Return the last child in the scope
    let last_child = tree.child(scope, scope_children);
    let last_sym = tree.symbol(last_child);
    let last_surface = tree.surface(last_child).clone();

    tree.morph(code, last_sym, last_surface);
    while tree.children(code) > 0 {
        tree.free(tree.child(code, 1));
    }
    if should_block { ProcessResult::Block } else { ProcessResult::Done }
}

/// QUOTE: pass child through without evaluating it.
/// Maps from process.c:721.
pub(super) fn reduce_quote(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) == 0 {
        return Err(ReductionError::TooFewParams);
    }
    reduce_to_child(tree, code, 1)
}

/// DISSOLVE: flatten first child's children into the parent.
///
/// (PARENT ... (DISSOLVE (INNER c1 c2)) ...) → (PARENT ... c1 c2 ...)
/// Maps from process.c:895.
pub(super) fn reduce_dissolve(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) == 0 {
        return Err(ReductionError::TooFewParams);
    }
    let parent = match tree.parent(code) {
        Some(p) => p,
        None => return Err(ReductionError::TreeError("DISSOLVE at root".into())),
    };

    let inner = tree.child(code, 1);
    let inner_child_count = tree.children(inner);

    // Clone the inner's children
    let cloned: Vec<NodeId> = (1..=inner_child_count)
        .map(|i| tree.clone_subtree(tree.child(inner, i)))
        .collect();

    // Find our index in parent
    let my_idx = tree.node_index(code);

    // Remove ourselves from parent
    tree.detach(parent, my_idx);
    tree.free(code);

    // Insert cloned children at our former position
    for (offset, child) in cloned.into_iter().enumerate() {
        tree.insert_at(parent, my_idx + offset, child);
    }

    Ok(())
}

/// POP_PATH: remove trailing segments from a tree path.
///
/// (POP_PATH path RESULT_SYMBOL ?POP_COUNT) → (result_sym truncated_path)
/// Maps from process.c:618.
pub(super) fn reduce_pop_path(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }

    let path_node = tree.child(code, 1);
    let result_sym_node = tree.child(code, 2);

    let path = match tree.surface(path_node) {
        Surface::TreePath(p) => p.clone(),
        _ => return Err(ReductionError::IncompatibleType),
    };
    let result_sym = tree.surface(result_sym_node).as_symbol();

    let pop_count = if tree.children(code) >= 3 {
        tree.surface(tree.child(code, 3)).as_int() as usize
    } else {
        1
    };

    let new_len = if pop_count >= path.len() { 0 } else { path.len() - pop_count };
    let new_path = path[..new_len].to_vec();

    tree.morph(code, result_sym, Surface::TreePath(new_path));
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
    Ok(())
}
