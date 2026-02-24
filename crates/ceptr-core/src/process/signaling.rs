//! Signaling process reductions: SAY, RESPOND, REQUEST, LISTEN, CONVERSE,
//! THIS_SCOPE, COMPLETE.

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::{semeq, NULL_SYMBOL};

use super::{
    ReductionContext, ReductionError, ProcessResult, NodeProcessState,
};
use super::queue::{RunContext, PendingUnblock};
use crate::receptor::SignalUuid;

/// SAY: send a one-way signal (fire-and-forget).
///
/// Maps from process.c:750.
pub(super) fn reduce_say(rctx: &mut ReductionContext, run_ctx: &mut RunContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 4 {
        return Err(ReductionError::TooFewParams);
    }

    let to = rctx.tree.surface(rctx.tree.child(code, 1)).as_symbol();
    let aspect = rctx.tree.surface(rctx.tree.child(code, 2)).as_symbol();
    let content = rctx.tree.child(code, 4);
    let content_sym = rctx.tree.symbol(content);
    let content_surface = rctx.tree.surface(content).clone();

    // Get conversation ID from context stack (GAP 2.17)
    let cid = run_ctx.conversation_stack.last().copied();

    build_signal_in_place(rctx.tree, code, rctx.receptor_addr, to, content_sym, content_surface, None, aspect);

    // Add CONVERSATION_IDENT to HEAD if in a conversation
    // C: passes cid to __r_make_signal which adds it to HEAD.
    if let Some(conv_id) = cid {
        let message = rctx.tree.child(code, 2); // MESSAGE
        let head = rctx.tree.child(message, 1);  // HEAD
        let cid_node = rctx.tree.new_child(head, CONVERSATION_IDENT);
        *rctx.tree.surface_mut(cid_node) = Surface::Integer(conv_id.0 as i32);
    }

    // Queue the signal for delivery by adding a clone to pending_signals
    if rctx.pending_signals != NodeId::sentinel() {
        let signal_clone = rctx.tree.clone_subtree(code);
        rctx.tree.reparent(signal_clone, rctx.pending_signals);
    }
    Ok(())
}

/// RESPOND: create a response signal to the current request.
///
/// Maps from process.c:699.
pub(super) fn reduce_respond(rctx: &mut ReductionContext, run_ctx: &RunContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }

    // Clone the content subtree before we destroy code's children
    let content = rctx.tree.child(code, 2);
    let content_clone = rctx.tree.clone_subtree(content);
    let _carrier_sym = rctx.tree.symbol(rctx.tree.child(code, 1));
    let carrier_val = rctx.tree.surface(rctx.tree.child(code, 1)).as_symbol();

    // Extract addressing from incoming signal if available
    let (to, in_response_to) = if let Some(signal) = run_ctx.incoming_signal {
        let envelope = rctx.tree.child(signal, 1);
        let uuid_node = rctx.tree.child(envelope, 1);
        let uuid = SignalUuid(rctx.tree.surface(uuid_node).as_int() as u64);

        let message = rctx.tree.child(signal, 2);
        let head = rctx.tree.child(message, 1);
        let from_node = rctx.tree.child(head, 1); // FROM_ADDRESS
        let from_addr = rctx.tree.surface(from_node).as_symbol();

        (from_addr, uuid)
    } else {
        // C (process.c:707): notInSignalContextReductionError
        return Err(ReductionError::TreeError(
            "RESPOND: not in signal context (no incoming signal)".into(),
        ));
    };

    // Build signal structure in-place
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    rctx.tree.morph(code, SIGNAL, Surface::None);

    let envelope = rctx.tree.new_child(code, ENVELOPE);
    let signal_uuid = SignalUuid::new();
    let uuid_node = rctx.tree.new_child(envelope, SIGNAL_UUID);
    *rctx.tree.surface_mut(uuid_node) = Surface::Integer(signal_uuid.0 as i32);

    let message = rctx.tree.new_child(code, MESSAGE);
    let head = rctx.tree.new_child(message, HEAD);
    rctx.tree.new_symbol(head, FROM_ADDRESS, rctx.receptor_addr);
    rctx.tree.new_symbol(head, TO_ADDRESS, to);
    rctx.tree.new_symbol(head, ASPECT_IDENT, DEFAULT_ASPECT);
    rctx.tree.new_symbol(head, CARRIER, carrier_val);

    let resp_node = rctx.tree.new_child(head, IN_RESPONSE_TO_UUID);
    *rctx.tree.surface_mut(resp_node) = Surface::Integer(in_response_to.0 as i32);

    let body = rctx.tree.new_child(message, BODY);
    rctx.tree.reparent(content_clone, body);

    // Queue the response signal for delivery
    if rctx.pending_signals != NodeId::sentinel() {
        let signal_clone = rctx.tree.clone_subtree(code);
        rctx.tree.reparent(signal_clone, rctx.pending_signals);
    }
    Ok(())
}

/// REQUEST: send a request signal and register a pending response.
///
/// Maps from process.c:754.
pub(super) fn reduce_request(rctx: &mut ReductionContext, run_ctx: &RunContext, code: NodeId) -> ProcessResult {
    if rctx.tree.children(code) < 5 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    let to = rctx.tree.surface(rctx.tree.child(code, 1)).as_symbol();
    let aspect = rctx.tree.surface(rctx.tree.child(code, 2)).as_symbol();
    let response_carrier = rctx.tree.surface(rctx.tree.child(code, 5)).as_symbol();
    let content = rctx.tree.child(code, 4);
    let content_sym = rctx.tree.symbol(content);
    let content_surface = rctx.tree.surface(content).clone();

    build_signal_in_place(rctx.tree, code, rctx.receptor_addr, to, content_sym, content_surface, None, aspect);

    // Extract the UUID of the signal we just built
    let envelope = rctx.tree.child(code, 1);
    let uuid_node = rctx.tree.child(envelope, 1);
    let uuid = crate::receptor::SignalUuid(rctx.tree.surface(uuid_node).as_int() as u64);

    // Extract optional END_CONDITIONS from child 6 (C: process.c:768-774).
    // If not provided, default to REPETITIONS=1 with TIMEOUT_AT=30s.
    let end_conditions = {
        let child_count = rctx.tree.children(code);
        if child_count >= 6 {
            // Use caller-provided END_CONDITIONS
            let ec_clone = rctx.tree.clone_subtree(rctx.tree.child(code, 6));
            Some(ec_clone)
        } else {
            // Default: REPETITIONS=1, TIMEOUT_AT=now+30s (C: defaultRequestUntil, process.c:56-62)
            let ec = rctx.tree.new_root(ceptr_tree::base_defs::END_CONDITIONS);
            rctx.tree.new_int(ec, ceptr_tree::base_defs::REPETITIONS, 1);
            let timeout = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i32 + 30;
            rctx.tree.new_int(ec, ceptr_tree::base_defs::TIMEOUT_AT, timeout);
            Some(ec)
        }
    };

    // Register pending response with wakeup info from current process context
    rctx.pending_responses.push(crate::receptor::PendingResponse {
        uuid,
        carrier: response_carrier,
        wakeup: crate::receptor::WakeupRef {
            process_id: run_ctx.id,
            code_path: vec![],
        },
        end_conditions,
        conversation_id: None,
    });

    // Queue the signal for delivery
    if rctx.pending_signals != NodeId::sentinel() {
        let signal_clone = rctx.tree.clone_subtree(code);
        rctx.tree.reparent(signal_clone, rctx.pending_signals);
    }

    // Block waiting for response (C: process.c:776)
    ProcessResult::Block
}

/// LISTEN: register an expectation for incoming signals.
///
/// Maps from process.c:1153 (LISTEN_ID case).
pub(super) fn reduce_listen(rctx: &mut ReductionContext, run_ctx: &RunContext, code: NodeId) -> ProcessResult {
    if rctx.tree.children(code) < 3 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    // Detach ASPECT_IDENT (child 1)
    let aspect_node = rctx.tree.detach(code, 1);
    let _aspect = rctx.tree.surface(aspect_node).as_symbol();
    rctx.tree.free(aspect_node);

    // Detach carrier (child 1, was child 2)
    let carrier_node = rctx.tree.detach(code, 1);
    let carrier = rctx.tree.surface(carrier_node).as_symbol();
    rctx.tree.free(carrier_node);

    // Detach pattern (child 1, was child 3)
    let pattern = rctx.tree.detach(code, 1);

    // Remaining children: optional ACTION, PARAMS, END_CONDITIONS
    let mut action = None;
    let mut params = None;
    let mut end_conditions = None;
    while rctx.tree.children(code) > 0 {
        let child = rctx.tree.detach(code, 1);
        let sym = rctx.tree.symbol(child);
        if semeq(sym, ACTION) {
            action = Some(child);
        } else if semeq(sym, PARAMS) {
            params = Some(child);
        } else if semeq(sym, END_CONDITIONS) {
            end_conditions = Some(child);
        } else {
            rctx.tree.free(child);
        }
    }

    // Default PARAMS if not provided
    let params = params.unwrap_or_else(|| {
        let p = rctx.tree.new_root(PARAMS);
        let slot = rctx.tree.new_child(p, SLOT);
        rctx.tree.new_symbol(slot, USAGE, NULL_SYMBOL);
        p
    });

    // Get conversation ID if in a conversation
    let cid = run_ctx.conversation_stack.last().copied();

    if let Some(expectations) = rctx.expectations {
        if let Some(act) = action {
            // With ACTION: register expectation, return immediately
            let expect = rctx.tree.new_child(expectations, EXPECTATION);
            rctx.tree.new_symbol(expect, CARRIER, carrier);
            rctx.tree.reparent(pattern, expect);
            rctx.tree.reparent(act, expect);
            rctx.tree.reparent(params, expect);
            let end = end_conditions.unwrap_or_else(|| rctx.tree.new_root(END_CONDITIONS));
            rctx.tree.reparent(end, expect);
            if let Some(conv_id) = cid {
                let cid_node = rctx.tree.new_child(expect, CONVERSATION_IDENT);
                *rctx.tree.surface_mut(cid_node) = Surface::Integer(conv_id.0 as i32);
            }

            rctx.tree.morph(code, REDUCTION_ERROR_SYMBOL, Surface::Symbol(NULL_SYMBOL));
            ProcessResult::Done
        } else {
            // Without ACTION: block waiting for matching signal.
            let wakeup_act = rctx.tree.new_root(WAKEUP_REFERENCE);
            rctx.tree.new_int(wakeup_act, PROCESS_IDENT, run_ctx.id as i32);

            let expect = rctx.tree.new_child(expectations, EXPECTATION);
            rctx.tree.new_symbol(expect, CARRIER, carrier);
            rctx.tree.reparent(pattern, expect);
            rctx.tree.reparent(wakeup_act, expect);
            rctx.tree.reparent(params, expect);
            let end = end_conditions.unwrap_or_else(|| {
                let e = rctx.tree.new_root(END_CONDITIONS);
                rctx.tree.new_int(e, COUNT, 1);
                e
            });
            rctx.tree.reparent(end, expect);
            if let Some(conv_id) = cid {
                let cid_node = rctx.tree.new_child(expect, CONVERSATION_IDENT);
                *rctx.tree.surface_mut(cid_node) = Surface::Integer(conv_id.0 as i32);
            }

            rctx.tree.morph(code, REDUCTION_ERROR_SYMBOL, Surface::Symbol(NULL_SYMBOL));
            ProcessResult::Block
        }
    } else {
        // No expectations available (tree-only context)
        rctx.tree.free(pattern);
        if let Some(act) = action { rctx.tree.free(act); }
        rctx.tree.free(params);
        if let Some(end) = end_conditions { rctx.tree.free(end); }
        rctx.tree.morph(code, REDUCTION_ERROR_SYMBOL, Surface::Symbol(NULL_SYMBOL));
        ProcessResult::Done
    }
}

/// CONVERSE: execute a conversation scope.
///
/// Maps from process.c:486-508 (CONVERSE_ID case).
pub(super) fn reduce_converse(rctx: &mut ReductionContext, run_ctx: &mut RunContext, code: NodeId) -> ProcessResult {
    if rctx.tree.children(code) < 1 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    // Check trailing BOOLEAN children (siblings of SCOPE in CONVERSE node).
    let mut should_block = false;
    for i in 2..=rctx.tree.children(code) {
        let trailing = rctx.tree.child(code, i);
        if semeq(rctx.tree.symbol(trailing), BOOLEAN) {
            if let Surface::Integer(v) = rctx.tree.surface(trailing) {
                if *v != 0 { should_block = true; }
            }
        }
    }

    // The scope has been reduced — return its last child
    let scope_node = rctx.tree.child(code, 1);
    let n = rctx.tree.children(scope_node);
    if n == 0 {
        rctx.tree.morph(code, NULL_SYMBOL, Surface::None);
        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    } else {
        // Get the last expression from the scope
        let last = rctx.tree.child(scope_node, n);
        let last_sym = rctx.tree.symbol(last);
        let last_surface = rctx.tree.surface(last).clone();
        let last_children: Vec<NodeId> = (1..=rctx.tree.children(last))
            .map(|i| rctx.tree.clone_subtree(rctx.tree.child(last, i)))
            .collect();

        rctx.tree.morph(code, last_sym, last_surface);
        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
        for child in last_children { rctx.tree.reparent(child, code); }
    }

    // Pop conversation and end it (was pushed in p_step on first visit).
    run_ctx.conversation_stack.pop();
    if !should_block {
        if let Some(NodeProcessState::Converse(conv_id)) = run_ctx.process_state.remove(&code) {
            if let Some(pos) = rctx.conversations.iter().position(|c| c.id == conv_id) {
                rctx.conversations.remove(pos);
            }
        }
    }

    if should_block { ProcessResult::Block } else { ProcessResult::Done }
}

/// THIS_SCOPE: get the current conversation ID.
///
/// Maps from process.c:790.
pub(super) fn reduce_this_scope(tree: &mut Tree, run_ctx: &RunContext, code: NodeId) -> Result<(), ReductionError> {
    let conv_id = run_ctx.conversation_stack.last()
        .map(|uuid| uuid.0 as i32)
        .ok_or(ReductionError::NoConversation)?;
    tree.morph(code, CONVERSATION_IDENT, Surface::Integer(conv_id));
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
    Ok(())
}

/// COMPLETE: end a conversation, returning a value and waking blocked processes.
///
/// Maps from process.c:808-857 (COMPLETE_ID case).
pub(super) fn reduce_complete(rctx: &mut ReductionContext, run_ctx: &mut RunContext, code: NodeId) -> ProcessResult {
    if rctx.tree.children(code) < 1 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    // Clone the "with" value (first child)
    let with_clone = rctx.tree.clone_subtree(rctx.tree.child(code, 1));

    // Also capture symbol/surface/children for morphing this node
    let with_sym = rctx.tree.symbol(rctx.tree.child(code, 1));
    let with_surface = rctx.tree.surface(rctx.tree.child(code, 1)).clone();
    let with_children: Vec<NodeId> = {
        let with_node = rctx.tree.child(code, 1);
        (1..=rctx.tree.children(with_node))
            .map(|i| rctx.tree.clone_subtree(rctx.tree.child(with_node, i)))
            .collect()
    };

    // Get the conversation ID — either explicit (child 2) or from conversation stack.
    // C (process.c:808-820): uses explicit CID child if present, otherwise
    // the current conversation from the run context.
    let conv_id = if rctx.tree.children(code) >= 2 {
        let cid_node = rctx.tree.child(code, 2);
        match rctx.tree.surface(cid_node) {
            Surface::Integer(n) => Some(crate::receptor::SignalUuid(*n as u64)),
            _ => None,
        }
    } else {
        // S10: implicit CID from current conversation stack
        run_ctx.conversation_stack.last().copied()
    };

    // Clean up the conversation and extract wakeup reference
    if let Some(cid) = conv_id {
        let wakeup = rctx.conversations.iter()
            .find(|c| c.id == cid)
            .and_then(|c| c.wakeup.clone());

        // Remove the conversation
        if let Some(pos) = rctx.conversations.iter().position(|c| c.id == cid) {
            rctx.conversations.remove(pos);
        }

        // Clean stale pending responses
        rctx.pending_responses.retain(|pr| pr.conversation_id != Some(cid));

        // If there's a wakeup reference, set pending_unblock
        if let Some(w) = wakeup {
            let code_path: Vec<i32> = w.code_path.iter().map(|&x| x as i32).collect();
            run_ctx.pending_unblock = Some(PendingUnblock {
                target_process_id: w.process_id,
                code_path,
                with_value: with_clone,
            });
        }
    }

    // Replace code with the completion value
    rctx.tree.morph(code, with_sym, with_surface);
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    for child in with_children { rctx.tree.reparent(child, code); }

    ProcessResult::Done
}

/// Build a SIGNAL structure in-place on the given code node.
///
/// Used by SAY, RESPOND, and REQUEST process reductions.
pub(super) fn build_signal_in_place(
    tree: &mut Tree,
    code: NodeId,
    from: SemanticID,
    to: SemanticID,
    content_sym: SemanticID,
    content_surface: Surface,
    in_response_to: Option<SignalUuid>,
    aspect: SemanticID,
) {
    // Clear existing children
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }

    // Morph code into SIGNAL
    tree.morph(code, SIGNAL, Surface::None);

    // Build ENVELOPE
    let envelope = tree.new_child(code, ENVELOPE);
    let uuid = SignalUuid::new();
    let uuid_node = tree.new_child(envelope, SIGNAL_UUID);
    *tree.surface_mut(uuid_node) = Surface::Integer(uuid.0 as i32);

    // Build MESSAGE with C-compatible HEAD layout
    let message = tree.new_child(code, MESSAGE);
    let head = tree.new_child(message, HEAD);
    tree.new_symbol(head, FROM_ADDRESS, from);       // child 1
    tree.new_symbol(head, TO_ADDRESS, to);            // child 2
    tree.new_symbol(head, ASPECT_IDENT, aspect);      // child 3
    tree.new_symbol(head, CARRIER, content_sym);      // child 4

    if let Some(resp_uuid) = in_response_to {
        let resp_node = tree.new_child(head, IN_RESPONSE_TO_UUID);
        *tree.surface_mut(resp_node) = Surface::Integer(resp_uuid.0 as i32);
    }

    let body = tree.new_child(message, BODY);
    let content = tree.new_child(body, content_sym);
    *tree.surface_mut(content) = content_surface;
}
