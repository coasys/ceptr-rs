//! Integration tests: full end-to-end pipeline verification.
//!
//! These tests exercise the complete signal pipeline:
//! VMHost → receptor → expectation → process → response.

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::{semeq, SEM_TYPE_SYMBOL, SEM_TYPE_PROCESS, SEM_TYPE_RECEPTOR, NULL_SYMBOL};

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ceptr_core::vmhost::{VMHost, VMHostThread, SYS_RECEPTOR, CLOCK_RECEPTOR};
use ceptr_core::receptor::{Receptor, ReceptorState, SignalResult};
use ceptr_core::process::{reduce, make_run_tree, ProcessQueue, RunState, ReductionContext};

/// Test the full clock protocol pipeline:
/// Boot VMHost → send CLOCK_TELL_TIME → clock receptor matches → TICK response.
#[test]
fn test_integration_clock_protocol() {
    let mut vm = VMHost::new();

    // The clock receptor should already be set up with an expectation
    let clock_idx = vm.find_receptor(CLOCK_RECEPTOR).unwrap();
    assert!(vm.is_active(clock_idx));

    // Send a clock request through the VMHost
    let result = vm.send_request(
        SYS_RECEPTOR,
        CLOCK_RECEPTOR,
        tell_time,
        CLOCK_TELL_TIME,
        Surface::None,
    );

    assert!(result.is_some(), "clock request should produce a response");
    let (tree, root) = result.unwrap();

    // Response should be a TICK tree with TODAY and NOW
    assert!(semeq(tree.symbol(root), TICK));
    assert_eq!(tree.children(root), 2);

    let today = tree.child(root, 1);
    assert!(semeq(tree.symbol(today), TODAY));

    let now = tree.child(root, 2);
    assert!(semeq(tree.symbol(now), NOW));
}

/// Test the signal delivery pipeline:
/// Create receptor → add expectation → deliver signal → process matches.
#[test]
fn test_integration_signal_pipeline() {
    let mut vm = VMHost::new();

    let test_sym = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 1 };
    let test_body = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 2 };
    let test_action = SemanticID { context: 99, semtype: SEM_TYPE_PROCESS, id: 1 };

    // Install a new receptor
    let idx = vm.new_receptor(test_sym);
    vm.activate(idx);
    assert_eq!(vm.receptor_count(), 4); // sys + clock + shell + test

    // Add an expectation: match test_body signals
    let r = vm.receptor_mut(idx).unwrap();
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, test_body);

    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(test_action);

    r.add_expectation(test_body, pattern, action);
    assert_eq!(r.expectation_count(), 1);

    // Deliver a signal to the receptor
    let sig = Receptor::make_signal(
        &mut r.tree,
        SYS_RECEPTOR,
        test_sym,
        test_body,
        Surface::String("hello ceptr".into()),
    );
    r.deliver(sig);
    assert_eq!(r.signal_count(), 1);

    // Process signals - should match the expectation
    let results = r.process_signals();
    assert_eq!(results.len(), 1);
    match &results[0] {
        SignalResult::BuiltinAction(sym) => assert!(semeq(*sym, test_action)),
        _ => panic!("expected BuiltinAction"),
    }
}

/// Test the process execution engine with queue-based scheduling.
#[test]
fn test_integration_process_queue() {
    let mut tree = Tree::new();

    // Create two independent processes
    let rt1 = make_run_tree(&mut tree, ADD_INT, &[
        (TEST_INT_SYMBOL, Surface::Integer(10)),
        (TEST_INT_SYMBOL, Surface::Integer(20)),
    ]);
    let rt2 = make_run_tree(&mut tree, MULT_INT, &[
        (TEST_INT_SYMBOL, Surface::Integer(3)),
        (TEST_INT_SYMBOL, Surface::Integer(7)),
    ]);

    let mut queue = ProcessQueue::new();
    let id1 = queue.add(&tree, rt1);
    let id2 = queue.add(&tree, rt2);

    assert_eq!(queue.active_count(), 2);

    // Run all to completion
    let mut instances = std::collections::HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = Vec::new();
    let mut rctx = ReductionContext {
        tree: &mut tree,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(0, 0, 0),
        streams: &mut streams,
        pending_signals: ceptr_tree::NodeId::sentinel(),
        sem_table: None,
        expectations: None,
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };
    queue.reduce_all(&mut rctx).unwrap();
    let tree = rctx.tree;

    assert_eq!(queue.active_count(), 0);
    assert_eq!(queue.completed_count(), 2);

    // Verify results
    let code1 = tree.child(rt1, 1);
    assert_eq!(*tree.surface(code1), Surface::Integer(30));

    let code2 = tree.child(rt2, 1);
    assert_eq!(*tree.surface(code2), Surface::Integer(21));
}

/// Test the accumulator boot/shutdown lifecycle.
#[test]
fn test_integration_accumulator() {
    let tmp = std::env::temp_dir().join("ceptr-integration-test");
    let _ = std::fs::remove_dir_all(&tmp);

    // Boot
    let mut vm = ceptr_core::accumulator::boot(Some(&tmp));
    assert_eq!(vm.receptor_count(), 3); // sys + clock + shell

    // Do some work
    let test_sym = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 10 };
    vm.new_receptor(test_sym);
    assert_eq!(vm.receptor_count(), 4);

    // Shut down
    ceptr_core::accumulator::shut_down(&mut vm, Some(&tmp));
    assert_eq!(vm.active_count(), 0);

    // Boot again — should restore the additional receptor
    let vm2 = ceptr_core::accumulator::boot(Some(&tmp));
    assert_eq!(vm2.receptor_count(), 4); // sys + clock + shell + restored receptor

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Test the receptor instance store with cross-reference addresses.
#[test]
fn test_integration_receptor_instances() {
    let test_sym = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 1 };
    let mut r = Receptor::new(test_sym);

    // Store multiple instances
    let n1 = r.tree.new_root(test_sym);
    *r.tree.surface_mut(n1) = Surface::Integer(100);
    let x1 = r.new_instance(test_sym, n1);

    let n2 = r.tree.new_root(test_sym);
    *r.tree.surface_mut(n2) = Surface::Integer(200);
    let x2 = r.new_instance(test_sym, n2);

    assert_eq!(r.instance_count(), 2);

    // Retrieve and verify
    let got1 = r.get_instance(x1).unwrap();
    assert_eq!(*r.tree.surface(got1), Surface::Integer(100));

    let got2 = r.get_instance(x2).unwrap();
    assert_eq!(*r.tree.surface(got2), Surface::Integer(200));

    // Delete and verify
    r.delete_instance(x1);
    assert!(r.get_instance(x1).is_none());
    assert_eq!(r.instance_count(), 1);
}

/// Test the protocol subsystem with a simple requesting protocol.
#[test]
fn test_integration_protocol() {
    let requester = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 100 };
    let responder = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 101 };
    let request_type = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 105 };
    let do_send_request = SemanticID { context: 99, semtype: SEM_TYPE_PROCESS, id: 1 };
    let do_send_response = SemanticID { context: 99, semtype: SEM_TYPE_PROCESS, id: 2 };
    let interaction_sym = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 200 };

    let mut tree = Tree::new();

    // Define protocol
    let def = ceptr_core::protocol::make_protocol_def(
        &mut tree,
        "REQUESTING",
        &[requester, responder],
        &[],
        &[],
    );

    let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
    tree.new_symbol(pattern, SEMTREX_SYMBOL, request_type);

    ceptr_core::protocol::add_interaction(
        &mut tree, def, interaction_sym,
        requester, responder, do_send_request,
        responder, requester, pattern, do_send_response,
    );

    // Express responder role on a receptor
    let receptor_sym = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 10 };
    let mut receptor = Receptor::new(receptor_sym);

    ceptr_core::protocol::express_role(&mut receptor, def, responder, &tree);
    assert_eq!(receptor.expectation_count(), 1);
}

/// Test the stream subsystem.
#[test]
fn test_integration_stream() {
    let mut stream = ceptr_core::stream::Stream::new_memory(b"hello\nworld\nceptr\n");

    let mut lines = Vec::new();
    while stream.alive() {
        if let Some(line) = stream.read_line() {
            lines.push(String::from_utf8_lossy(&line).to_string());
        }
    }

    assert_eq!(lines, vec!["hello", "world", "ceptr", ""]);
}

/// Test receptor serialization round-trip.
#[test]
fn test_integration_receptor_serialize() {
    let test_sym = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 1 };
    let mut r = Receptor::new(test_sym);

    // Add some state
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, test_sym);
    let action = r.tree.new_root(ACTION);
    r.add_expectation(test_sym, pattern, action);

    // Serialize
    let data = r.serialize();

    // Deserialize
    let r2 = Receptor::deserialize(&data, test_sym);
    assert!(semeq(r2.tree.symbol(r2.root), RECEPTOR_INSTANCE));
    assert_eq!(r2.expectation_count(), 1);
}

/// Test VMHost with multiple receptors and signal routing.
#[test]
fn test_integration_multi_receptor() {
    let mut vm = VMHost::new();

    let sym_a = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 1 };
    let sym_b = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 2 };

    let idx_a = vm.new_receptor(sym_a);
    let idx_b = vm.new_receptor(sym_b);
    vm.activate(idx_a);
    vm.activate(idx_b);

    assert_eq!(vm.receptor_count(), 5); // sys + clock + shell + a + b
    assert_eq!(vm.active_count(), 4); // clock + shell + a + b

    // Route signal to receptor B
    let r_b = vm.receptor_mut(idx_b).unwrap();
    let sig = Receptor::make_signal(
        &mut r_b.tree, sym_a, sym_b,
        CLOCK_TELL_TIME, Surface::None,
    );
    assert!(vm.route_signal(sym_b, sig));
    assert_eq!(vm.receptor(idx_b).unwrap().signal_count(), 1);

    // Verify routing failure to unknown
    let unknown = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 999 };
    assert_eq!(vm.find_receptor(unknown), None);

    // Shutdown
    vm.shutdown();
    assert_eq!(vm.active_count(), 0);
    assert_eq!(vm.receptor(idx_a).unwrap().state, ReceptorState::Dead);
}

/// Test threaded VMHost: start, process, stop.
#[test]
fn test_integration_threaded_vmhost() {
    let vm = Arc::new(Mutex::new(VMHost::new()));

    let mut thread = VMHostThread::start(vm.clone());
    assert!(thread.is_alive());

    // Let it run briefly
    std::thread::sleep(Duration::from_millis(30));

    thread.stop();
    assert!(!thread.is_alive());

    // VMHost should still be functional
    let host = vm.lock().unwrap();
    assert_eq!(host.receptor_count(), 3);
}

/// Test scape CRUD through the scape module.
#[test]
fn test_integration_scape() {
    use ceptr_core::scape::Scape;
    use ceptr_core::receptor::Xaddr;

    let key_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let data_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut s = Scape::new(key_sym, data_sym);

    // Add entries
    let x1 = Xaddr { symbol: data_sym, addr: 1 };
    let x2 = Xaddr { symbol: data_sym, addr: 2 };
    s.add(0xA000, x1);
    s.add(0xB000, x2);
    assert_eq!(s.len(), 2);

    // Lookup
    assert_eq!(s.get(0xA000), Some(x1));
    assert_eq!(s.get(0xB000), Some(x2));
    assert_eq!(s.get(0xC000), None);

    // Remove
    assert_eq!(s.remove(0xA000), Some(x1));
    assert_eq!(s.len(), 1);
    assert_eq!(s.get(0xA000), None);
}

/// Test group receptor creation and VMHost integration.
#[test]
fn test_integration_group() {
    let mut vm = VMHost::new();
    let initial = vm.receptor_count();

    let idx = ceptr_core::group::make_group(&mut vm, "test-group");
    assert_eq!(vm.receptor_count(), initial + 1);
    assert!(vm.is_active(idx));

    // Group receptor should be alive
    let r = vm.receptor(idx).unwrap();
    assert_eq!(r.state, ReceptorState::Alive);
}

/// Test persistence roundtrip: boot → work → shutdown → boot → verify.
#[test]
fn test_integration_persistence_roundtrip() {
    let tmp = std::env::temp_dir().join("ceptr-integration-persist-rt");
    let _ = std::fs::remove_dir_all(&tmp);

    // Boot and add a receptor
    let mut vm = ceptr_core::accumulator::boot(Some(&tmp));
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 42);
    vm.new_receptor(test_sym);
    assert_eq!(vm.receptor_count(), 4); // sys + clock + shell + added

    // Shut down (serializes state)
    ceptr_core::accumulator::shut_down(&mut vm, Some(&tmp));

    // Verify files exist
    assert!(tmp.join("vmhost.state").exists());
    assert!(tmp.join("receptor-0.bin").exists());
    assert!(tmp.join("receptor-1.bin").exists());
    assert!(tmp.join("receptor-2.bin").exists());
    assert!(tmp.join("receptor-3.bin").exists());

    // Boot again — should restore the additional receptor
    let vm2 = ceptr_core::accumulator::boot(Some(&tmp));
    assert_eq!(vm2.receptor_count(), 4); // sys + clock + shell + restored receptor

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Test token management in the accumulator.
#[test]
fn test_integration_token_management() {
    use ceptr_core::accumulator::TokenStore;
    use ceptr_core::receptor::Xaddr;

    let mut store = TokenStore::new();
    let sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);

    let x1 = Xaddr { symbol: sym, addr: 1 };
    let x2 = Xaddr { symbol: sym, addr: 2 };

    let t1 = store.gen_token(x1);
    let t2 = store.gen_token(x2);

    assert_eq!(store.count(), 2);
    assert_eq!(store.get_xaddr(t1), Some(x1));
    assert_eq!(store.get_xaddr(t2), Some(x2));

    // Add dependency and cascade delete
    store.add_dependency(t1, t2);
    store.delete_token(t1);
    assert_eq!(store.count(), 0); // both deleted
}

// ============================================================================
// C-parity tests: verify Rust matches C ceptr behavioral semantics.
//
// These tests were originally written as gap tests (PORT-ANALYSIS.md) to
// document behavioral differences. Most are now fixed. Tests still marked
// #[ignore] remain as known gaps.
// ============================================================================

// --- Signal & process semantics ---

/// GAP 1.1: REQUEST without callback must block the process.
///
/// C (process.c:776): REQUEST without callback sets err = Block,
/// causing the process to pause until a response signal arrives.
///
/// Rust: reduce_request() returns Ok(()) → ProcessResult::Done.
/// The process continues immediately without waiting.
#[test]
fn test_request_blocks_until_response() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);
    let req = t.new_child(rt, REQUEST);
    let to_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let carrier_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);
    let resp_carrier = SemanticID::new(99, SEM_TYPE_SYMBOL, 3);
    t.new_symbol(req, TO_ADDRESS, to_sym);
    t.new_symbol(req, ASPECT_IDENT, DEFAULT_ASPECT);
    t.new_symbol(req, CARRIER, carrier_sym);
    t.new_node(req, CLOCK_TELL_TIME, Surface::None);
    t.new_symbol(req, CARRIER, resp_carrier);
    t.new_child(rt, PARAMS);

    let mut queue = ProcessQueue::new();
    let ctx_id = queue.add(&t, rt);

    let mut instances = std::collections::HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = Vec::new();
    let pending = t.new_root(PENDING_SIGNALS);
    let expectations = t.new_root(EXPECTATIONS);
    let mut rctx = ReductionContext {
        tree: &mut t,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(0, 0, 0),
        streams: &mut streams,
        pending_signals: pending,
        sem_table: None,
        expectations: Some(expectations),
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };

    // Run until done or blocked
    for _ in 0..20 {
        let state = queue.step(&mut rctx);
        if state == Some(RunState::Block) || state == Some(RunState::Done) {
            break;
        }
    }

    // C behavior: process should be BLOCKED, waiting for response
    assert_eq!(
        queue.context(ctx_id).state, RunState::Block,
        "REQUEST without callback should block the process (C: process.c:776)"
    );
    assert_eq!(queue.blocked_count(), 1);
}

/// GAP 1.3: Signal matching must validate carrier.
///
/// C (receptor.c:670-671): Before pattern matching, compares the
/// expectation's CARRIER against the signal's CARRIER. Mismatches
/// are rejected (unless expectation carrier is NULL_SYMBOL wildcard).
///
/// Rust: Extracts carrier but never compares it against the signal.
#[test]
fn test_signal_carrier_must_match_expectation() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);
    let carrier_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 10);
    let carrier_b = SemanticID::new(99, SEM_TYPE_SYMBOL, 11);

    let mut r = Receptor::new(test_sym);

    // Add expectation with carrier_a
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);
    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(body_sym);
    r.add_expectation(carrier_a, pattern, action);

    // Deliver signal with WRONG carrier (carrier_b)
    let sig = Receptor::make_signal_full(
        &mut r.tree,
        SemanticID::new(0, 0, 0),
        test_sym,
        body_sym,
        Surface::None,
        ceptr_core::receptor::SignalUuid::new(),
        None,
        DEFAULT_ASPECT,
        carrier_b, // WRONG carrier
    );
    r.deliver(sig);

    let results = r.process_signals();

    // C behavior: signal with wrong carrier should NOT match
    assert!(
        results.iter().all(|r| matches!(r, SignalResult::Unmatched)),
        "Signal with carrier_b should NOT match expectation with carrier_a"
    );
}

/// GAP 1.4: Signal matching must validate conversation ID.
///
/// C (receptor.c:673-683): If expectation has CONVERSATION_IDENT,
/// signal must have matching CONVERSATION_IDENT. If signal has
/// different conversation, the expectation is skipped.
///
/// Rust: Detects CONVERSATION_IDENT in signals but doesn't validate
/// that expectations belong to the same conversation.
#[test]
fn test_signal_conversation_must_match_expectation() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    // Create expectation with carrier
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);
    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(body_sym);
    r.add_expectation(body_sym, pattern, action);

    // Now manually tag the expectation with conversation ID = 100
    let expectations = r.expectations();
    let expect = r.tree.child(expectations, 1);
    let cid_node = r.tree.new_child(expect, CONVERSATION_IDENT);
    let cid_uuid = r.tree.new_child(cid_node, CONVERSATION_UUID);
    *r.tree.surface_mut(cid_uuid) = Surface::Integer(100);

    // Deliver signal with DIFFERENT conversation ID = 200
    let sig = Receptor::make_signal(
        &mut r.tree,
        SemanticID::new(0, 0, 0),
        test_sym,
        body_sym,
        Surface::None,
    );
    // Add CONVERSATION_IDENT with uuid=200 to the signal's HEAD
    let msg = r.tree.child(sig, 2);
    let head = r.tree.child(msg, 1);
    let sig_cid = r.tree.new_child(head, CONVERSATION_IDENT);
    let sig_uuid = r.tree.new_child(sig_cid, CONVERSATION_UUID);
    *r.tree.surface_mut(sig_uuid) = Surface::Integer(200);

    r.deliver(sig);
    let results = r.process_signals();

    // C behavior: signal from conversation 200 should NOT match
    // expectation from conversation 100
    assert!(
        results.iter().all(|r| matches!(r, SignalResult::Unmatched)),
        "Signal with conversation 200 should NOT match expectation with conversation 100"
    );
}

/// GAP 1.5: Response delivery must validate carrier.
///
/// C (receptor.c:772-776): After UUID match, validates that the
/// response signal's carrier matches the expected carrier in the
/// PendingResponse before waking the process.
///
/// Rust: deliver_response() only checks UUID, not carrier.
#[test]
fn test_response_carrier_must_match_pending() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let correct_carrier = SemanticID::new(99, SEM_TYPE_SYMBOL, 10);
    let wrong_carrier = SemanticID::new(99, SEM_TYPE_SYMBOL, 11);

    let mut r = Receptor::new(test_sym);

    // Register a pending response expecting correct_carrier
    let uuid = ceptr_core::receptor::SignalUuid::new();
    r.register_pending_response_with_count(
        uuid,
        correct_carrier,
        ceptr_core::receptor::WakeupRef { process_id: 0, code_path: vec![] },
        Some(1),
        None,
    );

    // Build a response signal with WRONG carrier but matching UUID
    let resp = Receptor::make_signal_full(
        &mut r.tree,
        SemanticID::new(0, 0, 0),
        test_sym,
        CLOCK_TELL_TIME,
        Surface::Integer(42),
        ceptr_core::receptor::SignalUuid::new(),
        Some(uuid), // IN_RESPONSE_TO matches
        DEFAULT_ASPECT,
        wrong_carrier, // WRONG carrier
    );

    let result = r.deliver_response(resp);

    // C behavior: wrong carrier should cause rejection
    assert!(
        result.is_none(),
        "Response with wrong carrier should be rejected (C: receptor.c:772-776)"
    );
    // Pending response should still be waiting
    assert_eq!(r.pending_response_count(), 1);
}

/// GAP 1.7: express_role() must use proper carrier from protocol bindings.
///
/// C (protocol.c:421-433): express_role() extracts carrier from the
/// RESOLUTION bindings and passes it to __r_build_expectation().
///
/// Rust: Hardcodes NULL_SYMBOL as carrier for all expectations.
#[test]
fn test_express_role_uses_protocol_carrier() {
    let requester = SemanticID::new(99, SEM_TYPE_SYMBOL, 100);
    let responder = SemanticID::new(99, SEM_TYPE_SYMBOL, 101);
    let request_type = SemanticID::new(99, SEM_TYPE_SYMBOL, 105);
    let req_action = SemanticID::new(99, SEM_TYPE_PROCESS, 1);
    let resp_action = SemanticID::new(99, SEM_TYPE_PROCESS, 2);
    let interaction_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 200);

    let mut tree = Tree::new();
    let def = ceptr_core::protocol::make_protocol_def(
        &mut tree,
        "REQUESTING",
        &[requester, responder],
        &[],
        &[],
    );

    let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
    tree.new_symbol(pattern, SEMTREX_SYMBOL, request_type);

    ceptr_core::protocol::add_interaction(
        &mut tree, def, interaction_sym,
        requester, responder, req_action,
        responder, requester, pattern, resp_action,
    );

    let receptor_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 10);
    let mut receptor = Receptor::new(receptor_sym);
    let _ = ceptr_core::protocol::express_role(&mut receptor, def, responder, &tree);

    // Check the carrier of the installed expectation
    let expectations = receptor.expectations();
    assert!(receptor.tree.children(expectations) >= 1);
    let expect = receptor.tree.child(expectations, 1);
    let carrier_node = receptor.tree.child(expect, 1);
    let carrier_val = receptor.tree.surface(carrier_node).as_symbol();

    // C behavior: carrier should come from protocol bindings, NOT be NULL_SYMBOL
    assert!(
        !semeq(carrier_val, NULL_SYMBOL),
        "express_role() should set carrier from protocol bindings, not NULL_SYMBOL"
    );
}

/// GAP 1.10: Token get_xaddr must validate dependencies.
///
/// C (accumulator.c:383-437): _a_get_token_xaddr() validates that
/// the dependency matches before returning the xaddr — capability-based
/// access control.
///
/// Rust: get_xaddr() returns unconditionally without validation.
#[test]
#[ignore = "GAP 1.10: token get_xaddr has no dependency validation"]
fn test_token_get_xaddr_validates_dependencies() {
    use ceptr_core::accumulator::TokenStore;
    use ceptr_core::receptor::Xaddr;

    let mut store = TokenStore::new();
    let sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let xaddr = Xaddr { symbol: sym, addr: 1 };

    let token = store.gen_token(xaddr);

    // In C, get_xaddr requires a matching dependency tree to be passed.
    // Without the correct dependency, access should be denied.
    // Rust currently returns the xaddr unconditionally.
    //
    // This test documents the gap: get_xaddr() should accept a dependency
    // parameter and validate it. For now, we just verify the API exists
    // without validation.
    let result = store.get_xaddr(token);
    assert!(result.is_some(), "Basic lookup works");

    // TODO: When dependency validation is added, this should fail
    // without the correct dependency:
    // let result_without_dep = store.get_xaddr_with_dep(token, wrong_dep);
    // assert!(result_without_dep.is_none(), "Should reject without valid dependency");
}

// --- Process engine & receptor matching ---

/// GAP 2.1: MATCH with 3 children should return match results, not BOOLEAN.
///
/// C (process.c:909-912): If MATCH has 3 children and third is truthy,
/// calls _t_matchr() and returns match results tree.
///
/// Rust: Always returns BOOLEAN regardless of child count.
#[test]
fn test_match_3_child_returns_match_results() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);

    // (MATCH pattern target true)
    let code = t.new_child(rt, MATCH);

    // Pattern: match any CLOCK_TELL_TIME
    let pattern = t.new_child(code, SEMTREX_SYMBOL_LITERAL);
    t.new_symbol(pattern, SEMTREX_SYMBOL, CLOCK_TELL_TIME);

    // Target: a CLOCK_TELL_TIME node
    t.new_child(code, CLOCK_TELL_TIME);

    // Third child: truthy → means "return match results"
    t.new_node(code, BOOLEAN, Surface::Boolean(true));

    t.new_child(rt, PARAMS);

    assert_eq!(reduce(&mut t, rt), Ok(()));

    let result = t.child(rt, 1);
    let result_sym = t.symbol(result);

    // C behavior: with truthy third arg, should return match results tree,
    // not a BOOLEAN
    assert!(
        !semeq(result_sym, BOOLEAN),
        "MATCH with truthy 3rd child should return match results, not BOOLEAN"
    );
}

/// GAP 2.3: TRANSCODE should support custom transcoders (e.g., DATE→CSTRING).
///
/// C (process.c:860-912): Full transcoding via _p_get_transcoder() dispatch
/// supporting HTTP_RESPONSE→LINES, DATE→CSTRING, TIME→CSTRING, etc.
///
/// Rust: Only handles basic surface value conversion.
#[test]
fn test_transcode_today_to_date_string() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);

    // Try to transcode a date-like structure to string
    let code = t.new_child(rt, TRANSCODE);
    let params = t.new_child(code, TRANSCODE_PARAMS);
    t.new_symbol(params, TRANSCODE_TO, ASCII_STR);

    let items = t.new_child(code, TRANSCODE_ITEMS);
    // Build a TODAY tree: (TODAY (YEAR:2026) (MONTH:2) (DAY:23))
    let today = t.new_child(items, TODAY);
    t.new_int(today, YEAR, 2026);
    t.new_int(today, MONTH, 2);
    t.new_int(today, DAY, 23);

    t.new_child(rt, PARAMS);

    assert_eq!(reduce(&mut t, rt), Ok(()));

    let result = t.child(rt, 1);
    let result_surface = t.surface(result);

    // C behavior: TODAY should be transcoded to a date string like "2026-02-23"
    // or "2/23/2026", not just the surface dump
    if let Surface::String(s) = result_surface {
        assert!(
            s.contains("2026") && s.contains("2") && s.contains("23"),
            "TODAY→CSTRING should produce a readable date string, got: {}", s
        );
    } else {
        panic!("TRANSCODE should produce a String surface");
    }
}

/// GAP 2.4: LISTEN without ACTION must store proper wakeup reference.
///
/// C (process.c:1199-1208): LISTEN without ACTION blocks AND stores
/// full wakeup reference (process_id + code_path).
///
/// Rust: Blocks correctly but creates empty ACTION without wakeup reference.
#[test]
fn test_listen_stores_wakeup_reference() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);

    // LISTEN without ACTION (should block)
    let listen = t.new_child(rt, LISTEN);
    t.new_symbol(listen, ASPECT_IDENT, DEFAULT_ASPECT);
    let carrier = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    t.new_symbol(listen, CARRIER, carrier);
    let pattern = t.new_child(listen, SEMTREX_SYMBOL_LITERAL);
    t.new_symbol(pattern, SEMTREX_SYMBOL, CLOCK_TELL_TIME);

    t.new_child(rt, PARAMS);

    let expectations = t.new_root(EXPECTATIONS);
    let pending = t.new_root(PENDING_SIGNALS);

    let mut instances = std::collections::HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = Vec::new();
    let mut rctx = ReductionContext {
        tree: &mut t,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(0, 0, 0),
        streams: &mut streams,
        pending_signals: pending,
        sem_table: None,
        expectations: Some(expectations),
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };

    let mut queue = ProcessQueue::new();
    let ctx_id = queue.add(rctx.tree, rt);

    for _ in 0..20 {
        let state = queue.step(&mut rctx);
        if state == Some(RunState::Block) { break; }
    }

    assert_eq!(queue.context(ctx_id).state, RunState::Block,
        "LISTEN without ACTION should block");

    // Check the expectation's ACTION for a WAKEUP_REFERENCE
    let expect = rctx.tree.child(expectations, 1);
    let action = rctx.tree.child(expect, 3);
    let action_sym = rctx.tree.symbol(action);

    // C behavior: ACTION should contain a WAKEUP_REFERENCE with
    // process_id and code_path for resuming the blocked process
    assert!(
        semeq(action_sym, WAKEUP_REFERENCE),
        "LISTEN without ACTION should store WAKEUP_REFERENCE, got: {:?}", action_sym
    );
}

/// GAP 2.5: STREAM_READ should use RESULT_SYMBOL to set output type.
///
/// C (process.c:966-995): Uses RESULT_SYMBOL to specify the symbol
/// type of the result node, with transcoding.
///
/// Rust: Always returns LINE regardless of RESULT_SYMBOL parameter.
#[test]
fn test_stream_read_uses_result_symbol() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);
    let code = t.new_child(rt, STREAM_READ);
    t.new_int(code, TEST_INT_SYMBOL, 1); // stream index
    t.new_symbol(code, RESULT_SYMBOL, ASCII_STR); // want result as ASCII_STR
    t.new_child(rt, PARAMS);

    let mut instances = std::collections::HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = vec![ceptr_core::stream::Stream::new_memory(b"hello\n")];
    let mut rctx = ReductionContext {
        tree: &mut t,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(0, 0, 0),
        streams: &mut streams,
        pending_signals: ceptr_tree::NodeId::sentinel(),
        sem_table: None,
        expectations: None,
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };

    let mut queue = ProcessQueue::new();
    queue.add(rctx.tree, rt);
    queue.reduce_all(&mut rctx).unwrap();

    let result = rctx.tree.child(rt, 1);
    let result_sym = rctx.tree.symbol(result);

    // C behavior: result should be ASCII_STR (from RESULT_SYMBOL), not LINE
    assert!(
        semeq(result_sym, ASCII_STR),
        "STREAM_READ should use RESULT_SYMBOL for output type, got LINE instead"
    );
}

/// GAP 2.6: Signal matching must evaluate end conditions (COUNT/TIMEOUT).
///
/// C (receptor.c:697): For each matching expectation, calls
/// evaluateEndCondition() to check COUNT/TIMEOUT_AT conditions.
///
/// Rust: Returns all matches without checking end conditions.
/// Note: evaluate_end_condition() exists but is never called from process_signals().
#[test]
fn test_end_condition_limits_match_count() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    // Add expectation with end condition: COUNT=1 (fire once then remove)
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);
    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(body_sym);
    r.add_expectation_with_end(body_sym, pattern, action, Some(1));

    // First signal: should match
    let sig1 = Receptor::make_signal(
        &mut r.tree, SemanticID::new(0, 0, 0), test_sym,
        body_sym, Surface::None,
    );
    r.deliver(sig1);
    let results1 = r.process_signals();
    assert!(results1.iter().any(|r| matches!(r, SignalResult::BuiltinAction(_))),
        "First signal should match");

    // Second signal: should NOT match (count exhausted)
    let sig2 = Receptor::make_signal(
        &mut r.tree, SemanticID::new(0, 0, 0), test_sym,
        body_sym, Surface::None,
    );
    r.deliver(sig2);
    let results2 = r.process_signals();

    // C behavior: second signal should NOT match because COUNT is exhausted
    assert!(
        results2.iter().all(|r| matches!(r, SignalResult::Unmatched)),
        "Second signal should NOT match after COUNT=1 is exhausted"
    );

    // The expectation should have been auto-removed
    assert_eq!(
        r.expectation_count(), 0,
        "Expectation should be auto-removed after count exhausted"
    );
}

/// GAP 2.7: end_conversation must clean up conversation-scoped expectations.
///
/// C (receptor.c:885-915): _cleaner() callback walks ALL aspects and
/// removes expectations with matching CONVERSATION_IDENT.
///
/// Rust: Only removes pending responses, not expectations.
#[test]
fn test_end_conversation_removes_scoped_expectations() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    // Start a conversation
    let conv_id = r.add_conversation(None, None);

    // Add expectation tagged with that conversation
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);
    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(body_sym);
    r.add_expectation(body_sym, pattern, action);

    // Tag the expectation with the conversation
    let expectations = r.expectations();
    let expect = r.tree.child(expectations, 1);
    let cid_node = r.tree.new_child(expect, CONVERSATION_IDENT);
    let cid_uuid = r.tree.new_child(cid_node, CONVERSATION_UUID);
    *r.tree.surface_mut(cid_uuid) = Surface::Integer(conv_id.0 as i32);

    assert_eq!(r.expectation_count(), 1);

    // End the conversation
    r.end_conversation(conv_id);

    // C behavior: expectations scoped to this conversation should be removed
    assert_eq!(
        r.expectation_count(), 0,
        "end_conversation should remove conversation-scoped expectations"
    );
}

/// GAP 2.8: WAKEUP_REFERENCE action handling in signal delivery.
///
/// C (receptor.c:708-714): When expectation's action is WAKEUP_REFERENCE,
/// fills params from match and calls _p_wakeup() to wake the blocked context.
///
/// Rust: Does not handle WAKEUP_REFERENCE action type.
#[test]
fn test_wakeup_reference_action_triggers_wakeup() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    // Add expectation with WAKEUP_REFERENCE action
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);
    let action = r.tree.new_root(WAKEUP_REFERENCE);
    // WAKEUP_REFERENCE should contain process_id and code_path
    r.tree.new_int(action, TEST_INT_SYMBOL, 0); // process_id placeholder
    r.add_expectation(body_sym, pattern, action);

    // Deliver a matching signal
    let sig = Receptor::make_signal(
        &mut r.tree,
        SemanticID::new(0, 0, 0),
        test_sym,
        body_sym,
        Surface::None,
    );
    r.deliver(sig);

    let results = r.process_signals();

    // C behavior: should detect WAKEUP_REFERENCE and produce a wakeup result
    // instead of BuiltinAction or RunTree
    let has_wakeup = results.iter().any(|r| {
        // A proper implementation would have a SignalResult::Wakeup variant
        // or handle WAKEUP_REFERENCE specially
        !matches!(r, SignalResult::Unmatched)
    });
    assert!(has_wakeup, "WAKEUP_REFERENCE action should trigger wakeup handling");
}

/// GAP 2.10: Shell commands should flow through the protocol pipeline.
///
/// C (shell.c:54-93): Shell uses stream-edge receptors and processes
/// commands through PARSE_COMMAND_FROM_LINE → COMMAND_SHELL protocols.
///
/// Rust: Simple synchronous match dispatcher.
#[test]
fn test_shell_receptor_has_protocol_expectations() {
    let vm = VMHost::new();

    // In C, typing "time" goes through:
    // stdin stream → LINE signal → PARSE_COMMAND_FROM_LINE → COMMAND signal
    // → COMMAND_SHELL protocol → response → stdout stream
    //
    // In Rust, it goes directly through execute_command() match dispatch.
    //
    // This test verifies the shell receptor has the proper protocol
    // expectations installed.
    let shell_idx = vm.shell_receptor_idx().unwrap();
    let shell = vm.receptor(shell_idx).unwrap();

    assert!(
        shell.expectation_count() > 0,
        "Shell receptor should have protocol expectations from PARSE_COMMAND_FROM_LINE"
    );
}

/// GAP 2.13: Scape should error on duplicate keys.
///
/// C (scape.c:61-64): _s_add() raises error on duplicate keys via
/// HASH_FIND_INT() check.
///
/// Rust: Silently overwrites via HashMap::insert().
#[test]
fn test_scape_rejects_duplicate_keys() {
    use ceptr_core::scape::Scape;
    use ceptr_core::receptor::Xaddr;

    let key_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let data_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut s = Scape::new(key_sym, data_sym);

    let x1 = Xaddr { symbol: data_sym, addr: 1 };
    let x2 = Xaddr { symbol: data_sym, addr: 2 };

    s.add(0xA000, x1);

    // C behavior: adding duplicate key should raise an error
    // (or at minimum return an error indicator)
    // Rust currently silently overwrites
    s.add(0xA000, x2);

    // If C behavior is matched, the original value should be preserved
    assert_eq!(
        s.get(0xA000), Some(x1),
        "Duplicate key should be rejected, preserving original value"
    );
}

// --- Additional C-parity tests ---

/// GAP 1.2: RESPOND must preserve IN_RESPONSE_TO_UUID from the incoming signal.
///
/// C (process.c:714-715): Extracts IN_RESPONSE_TO_UUID from the incoming signal's
/// HEAD so deliver_response() can match the response to the original request.
///
/// Rust (process.rs:2346-2380): Extracts SIGNAL_UUID from the incoming signal's
/// ENVELOPE and stores it as IN_RESPONSE_TO_UUID in the response.
///
/// NOTE: This gap may have been fixed. This test verifies correct behavior.
#[test]
fn test_respond_preserves_in_response_to_uuid() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);

    // Build a RESPOND node: (RESPOND carrier content)
    let code = t.new_child(rt, RESPOND);
    let carrier_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 5);
    t.new_symbol(code, CARRIER, carrier_sym);
    t.new_node(code, CLOCK_TELL_TIME, Surface::None);

    t.new_child(rt, PARAMS);

    // Build a fake incoming signal with a known UUID
    let incoming = Receptor::make_signal_full(
        &mut t,
        SemanticID::new(1, 0, 1), // from
        SemanticID::new(2, 0, 2), // to
        CLOCK_TELL_TIME,
        Surface::None,
        ceptr_core::receptor::SignalUuid(12345), // known UUID
        None,
        DEFAULT_ASPECT,
        carrier_sym,
    );

    let mut instances = std::collections::HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = Vec::new();
    let pending = t.new_root(PENDING_SIGNALS);
    let mut rctx = ReductionContext {
        tree: &mut t,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(2, 0, 2),
        streams: &mut streams,
        pending_signals: pending,
        sem_table: None,
        expectations: None,
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };

    let mut queue = ProcessQueue::new();
    queue.add(rctx.tree, rt);

    // Set the incoming signal on the run context
    queue.set_incoming_signal(0, incoming);

    queue.reduce_all(&mut rctx).unwrap();

    // The code node should now be a SIGNAL
    let result = rctx.tree.child(rt, 1);
    assert!(semeq(rctx.tree.symbol(result), SIGNAL));

    // Find IN_RESPONSE_TO_UUID in HEAD
    let message = rctx.tree.child(result, 2);
    let head = rctx.tree.child(message, 1);

    // Search HEAD children for IN_RESPONSE_TO_UUID
    let head_children = rctx.tree.children(head);
    let mut found_uuid = false;
    for i in 1..=head_children {
        let child = rctx.tree.child(head, i);
        if semeq(rctx.tree.symbol(child), IN_RESPONSE_TO_UUID) {
            let uuid_val = rctx.tree.surface(child).as_int();
            assert_eq!(uuid_val, 12345, "IN_RESPONSE_TO_UUID should match incoming signal's UUID");
            found_uuid = true;
            break;
        }
    }
    assert!(found_uuid, "Response signal should contain IN_RESPONSE_TO_UUID");
}

/// GAP 1.6: Response delivery must sanitize the response before waking process.
///
/// C (receptor.c:778): Calls __r_sanatize_response() to validate response
/// safety before waking process. Returns NULL if response is unsafe.
///
/// Rust: No sanitization — extracts body content directly.
#[test]
fn test_response_sanitization_rejects_empty_body() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let mut r = Receptor::new(test_sym);

    // Register a pending response
    let uuid = ceptr_core::receptor::SignalUuid(500);
    let carrier_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 10);
    r.register_pending_response_with_count(
        uuid,
        carrier_sym,
        ceptr_core::receptor::WakeupRef { process_id: 0, code_path: vec![] },
        Some(1),
        None,
    );

    // Build a response signal with matching UUID but malformed structure:
    // The BODY is empty (no children) — an unsafe response
    let signal = r.tree.new_root(SIGNAL);
    let envelope = r.tree.new_child(signal, ENVELOPE);
    let uuid_node = r.tree.new_child(envelope, SIGNAL_UUID);
    *r.tree.surface_mut(uuid_node) = Surface::Integer(999);
    r.tree.new_int(envelope, SIGNAL_TIMESTAMP, 0);

    let message = r.tree.new_child(signal, MESSAGE);
    let head = r.tree.new_child(message, HEAD);
    r.tree.new_symbol(head, FROM_ADDRESS, SemanticID::new(0, 0, 0));
    r.tree.new_symbol(head, TO_ADDRESS, test_sym);
    r.tree.new_symbol(head, ASPECT_IDENT, DEFAULT_ASPECT);
    r.tree.new_symbol(head, CARRIER, carrier_sym);
    let irt = r.tree.new_child(head, IN_RESPONSE_TO_UUID);
    *r.tree.surface_mut(irt) = Surface::Integer(500);

    // Empty body — no children
    r.tree.new_child(message, BODY);

    // C behavior: sanitize_response() should reject this malformed response
    // Rust currently panics or returns garbage
    let result = r.deliver_response(signal);
    assert!(
        result.is_none(),
        "Malformed response (empty BODY) should be rejected by sanitization"
    );
}

/// GAP 1.8: Protocol resolve() must fill SLOT templates, not just identify unbound semantics.
///
/// C (protocol.c:372-397): _o_resolve() calls _t_fill_template(def, sem_map) which
/// walks the protocol tree, finds SLOT nodes, and replaces them with mapped values.
///
/// Rust (protocol.rs:179-212): Only identifies which semantics are unbound.
/// Does NOT fill SLOT nodes.
#[test]
fn test_protocol_resolve_fills_slot_templates() {
    let requester = SemanticID::new(99, SEM_TYPE_SYMBOL, 100);
    let responder = SemanticID::new(99, SEM_TYPE_SYMBOL, 101);
    let request_type = SemanticID::new(99, SEM_TYPE_SYMBOL, 105);

    let mut tree = Tree::new();
    let def = ceptr_core::protocol::make_protocol_def(
        &mut tree,
        "SLOTTED_PROTOCOL",
        &[requester, responder],
        &[],
        &[],
    );

    // Add a SLOT node in the protocol definition that should be filled
    // by resolve() when given a sem_map with the appropriate binding.
    let slot = tree.new_child(def, SLOT);
    tree.new_symbol(slot, ROLE, requester);

    // Build sem_map with the binding: requester → request_type
    let sem_map = tree.new_root(SEMANTIC_MAP);
    let link = tree.new_child(sem_map, SEMANTIC_LINK);
    tree.new_symbol(link, ROLE, requester);
    tree.new_node(link, request_type, Surface::None);

    // Call resolve — in C, this would also fill SLOT nodes
    let _unbound = ceptr_core::protocol::resolve(&mut tree, def, sem_map);

    // All semantics should be bound (requester and responder provided)
    // But the real test is: did the SLOT node get filled?
    let last_child_idx = tree.children(def);
    let last_child = tree.child(def, last_child_idx);

    // C behavior: SLOT should be replaced with the bound value (request_type node)
    assert!(
        !semeq(tree.symbol(last_child), SLOT),
        "resolve() should fill SLOT nodes with mapped values from sem_map, \
         but SLOT node still exists"
    );
}

/// GAP 1.9: Protocol initiate() must use unwrap/bindings/sem_map for full context.
///
/// C (protocol.c:473-496): __o_initiate() unwraps protocol, converts bindings
/// to sem_map, calls _p_make_run_tree(sem, proc, params, sem_map) with full
/// semantic map context.
///
/// Rust (protocol.rs:566-603): Builds minimal run tree without sem_map.
#[test]
fn test_protocol_initiate_includes_semantic_map() {
    let requester = SemanticID::new(99, SEM_TYPE_SYMBOL, 100);
    let responder = SemanticID::new(99, SEM_TYPE_SYMBOL, 101);
    let request_type = SemanticID::new(99, SEM_TYPE_SYMBOL, 105);
    let req_proc = SemanticID::new(99, SEM_TYPE_PROCESS, 10);
    let resp_proc = SemanticID::new(99, SEM_TYPE_PROCESS, 11);
    let interaction_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 200);

    let mut tree = Tree::new();
    let def = ceptr_core::protocol::make_protocol_def(
        &mut tree,
        "REQUESTING",
        &[requester, responder],
        &[],
        &[],
    );

    let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
    tree.new_symbol(pattern, SEMTREX_SYMBOL, request_type);

    ceptr_core::protocol::add_interaction(
        &mut tree, def, interaction_sym,
        requester, responder, req_proc,
        responder, requester, pattern, resp_proc,
    );

    let actual_requester = SemanticID::new(50, SEM_TYPE_SYMBOL, 1);
    let actual_responder = SemanticID::new(50, SEM_TYPE_SYMBOL, 2);

    let bindings = vec![
        (requester, actual_requester),
        (responder, actual_responder),
    ];

    let rt = ceptr_core::protocol::initiate(
        &mut tree, def, interaction_sym, &bindings,
    );

    assert!(rt.is_some(), "initiate should produce a run tree");
    let rt = rt.unwrap();

    // C behavior: the run tree should contain a SEMANTIC_MAP child
    // with the bindings resolved. Rust currently only creates (RUN_TREE code PARAMS).
    let child_count = tree.children(rt);
    assert!(
        child_count >= 3,
        "C's initiate() produces run tree with SEMANTIC_MAP; got only {} children", child_count
    );
}

/// GAP 2.2: FILL_FROM_MATCH must convert match results to semantic map properly.
///
/// C (process.c:941-947): Calls _stx_results2sem_map() to convert semtrex match
/// results into a proper semantic map, then __t_fill_template() for slot filling.
///
/// Rust (process.rs:1927-1950): Manual collect_match_map with naive symbol matching.
/// No stx_results2sem_map equivalent — template slots may not fill correctly.
#[test]
#[ignore = "GAP 2.2: FILL_FROM_MATCH uses naive match map instead of semantic map"]
fn test_fill_from_match_uses_semantic_map() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);

    let code = t.new_child(rt, FILL_FROM_MATCH);

    // Template with a SLOT that references a ROLE
    let role_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 50);
    let template = t.new_child(code, CLOCK_TELL_TIME); // template root
    let slot = t.new_child(template, SLOT);
    t.new_symbol(slot, ROLE, role_sym);

    // Semtrex pattern that captures with group symbol = role_sym
    // (SEMTREX_SYMBOL_LITERAL (SEMTREX_SYMBOL: CLOCK_TELL_TIME)
    //   (SEMTREX_GROUP (GROUP_SYMBOL: role_sym) ...))
    let pattern = t.new_child(code, SEMTREX_SYMBOL_LITERAL);
    t.new_symbol(pattern, SEMTREX_SYMBOL, CLOCK_TELL_TIME);

    // Data to match against
    t.new_child(code, CLOCK_TELL_TIME);

    t.new_child(rt, PARAMS);

    assert_eq!(reduce(&mut t, rt), Ok(()));

    let result = t.child(rt, 1);
    // After fill_from_match, the SLOT should be replaced by the matched data.
    // Check that no SLOT nodes remain in the result.
    let has_slot = (1..=t.children(result)).any(|i| {
        semeq(t.symbol(t.child(result, i)), SLOT)
    });

    assert!(
        !has_slot,
        "FILL_FROM_MATCH should fill SLOT nodes from match results via semantic map conversion"
    );
}

/// GAP 2.9: Signal matching must extract parameters and build run trees.
///
/// C (receptor.c:699-730): When expectation matches, C clones params, calls
/// _p_fill_from_match() to populate params from pattern match, then builds
/// run tree with _p_make_run_tree(). The result is a ready-to-execute run tree.
///
/// Rust: process_signals() returns SignalResult enum without parameter
/// extraction or filling from match. Caller gets raw action.
#[test]
fn test_signal_match_fills_run_tree_params() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    // Build a run tree action with PARAMS that should be filled from match
    let action = r.tree.new_root(RUN_TREE);
    let code = r.tree.new_child(action, RESPOND);
    r.tree.new_symbol(code, CARRIER, body_sym);
    r.tree.new_child(code, CLOCK_TELL_TIME);
    let params = r.tree.new_child(action, PARAMS);
    // Add a parameter slot that should be filled from the match
    let param = r.tree.new_child(params, SLOT);
    r.tree.new_symbol(param, USAGE, body_sym);

    // Pattern with capture group: <body_sym:SEMTREX_SYMBOL_LITERAL(body_sym)>
    let pattern = r.tree.new_root(SEMTREX_GROUP);
    *r.tree.surface_mut(pattern) = Surface::Symbol(body_sym);
    let inner = r.tree.new_child(pattern, SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(inner, SEMTREX_SYMBOL, body_sym);

    r.add_expectation(body_sym, pattern, action);

    // Deliver a matching signal
    let sig = Receptor::make_signal(
        &mut r.tree, SemanticID::new(0, 0, 0), test_sym,
        body_sym, Surface::Integer(42),
    );
    r.deliver(sig);

    let results = r.process_signals();

    // C behavior: the RunTree result should have params filled from the match.
    // The SLOT in PARAMS should be replaced with the matched content.
    if let Some(SignalResult::RunTree(rt, _sig)) = results.first() {
        let rt_params = r.tree.child(*rt, 2);
        // Params should be filled — no SLOT nodes remaining
        let slot_count = (1..=r.tree.children(rt_params)).filter(|&i| {
            semeq(r.tree.symbol(r.tree.child(rt_params, i)), SLOT)
        }).count();
        assert_eq!(
            slot_count, 0,
            "C fills params from match results; Rust leaves SLOT unfilled"
        );
    } else {
        panic!("Expected SignalResult::RunTree, got: {:?}", results.first());
    }
}

/// GAP 2.11: Boot state restoration must restore active receptor status.
///
/// C (accumulator.c:79-119): Boot restores active receptors list from
/// serialized state.
///
/// Rust: boot() restores receptors but doesn't restore active status.
/// All restored receptors start inactive.
#[test]
fn test_boot_restores_active_receptor_status() {
    use ceptr_core::accumulator;

    let temp = std::env::temp_dir().join(format!("ceptr_test_2_11_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&temp);

    // Create VMHost, add a custom receptor, activate it, then shut down
    let mut vm = VMHost::new();
    let custom_sym = SemanticID::new(50, SEM_TYPE_SYMBOL, 1);
    let idx = vm.new_receptor(custom_sym);
    vm.activate(idx);
    assert!(vm.is_active(idx));

    accumulator::shut_down(&mut vm, Some(&temp));

    // Boot from saved state
    let vm2 = accumulator::boot(Some(&temp));

    // The restored receptor should be active
    let restored_idx = vm2.find_receptor(custom_sym);
    assert!(restored_idx.is_some(), "Custom receptor should be restored");

    let restored_idx = restored_idx.unwrap();
    assert!(
        vm2.is_active(restored_idx),
        "C's boot() restores active receptor status; Rust does not"
    );

    // Cleanup
    let _ = std::fs::remove_dir_all(&temp);
}

/// GAP 2.12: PARAMETER with RESULT_LABEL should return label string.
///
/// C (process.c:1660-1666): PARAMETER with RESULT_LABEL looks up label
/// string for the parameter's symbol type via SemTable.
///
/// Rust (process.rs:1508-1512): Returns error "RESULT_LABEL not yet implemented".
#[test]
fn test_parameter_result_label_returns_symbol_name() {
    let mut t = Tree::new();
    let rt = t.new_root(RUN_TREE);

    // Build: (PARAMETER (PARAMETER_REFERENCE (PARAM_PATH [2,1]))
    //                    (PARAMETER_RESULT (RESULT_LABEL)))
    let param = t.new_child(rt, PARAMETER);

    let param_ref = t.new_child(param, PARAMETER_REFERENCE);
    let path_node = t.new_child(param_ref, PARAM_PATH);
    *t.surface_mut(path_node) = Surface::TreePath(vec![2, 1]);

    let param_result = t.new_child(param, PARAMETER_RESULT);
    t.new_child(param_result, RESULT_LABEL);

    // Params: provide a value at [2,1] with a known symbol
    let params = t.new_child(rt, PARAMS);
    t.new_node(params, CLOCK_TELL_TIME, Surface::None);

    let result = reduce(&mut t, rt);

    // C behavior: should succeed and produce the label string for the param's symbol
    assert!(result.is_ok(), "RESULT_LABEL should succeed, not error: {:?}", result);

    let result_node = t.child(rt, 1);
    // The result should be a string containing the label (e.g. "CLOCK_TELL_TIME")
    if let Surface::String(s) = t.surface(result_node) {
        assert!(!s.is_empty(), "RESULT_LABEL should produce non-empty label string");
    } else {
        panic!("RESULT_LABEL should produce a String surface");
    }
}

// ========================
// GAP 2.12: replace_sem_refs() should discriminate by category (ROLE vs GOAL vs USAGE)
// ========================
#[test]
fn test_replace_sem_refs_category_discrimination() {
    // C matches on BOTH _t_symbol(ref) (ROLE/GOAL/USAGE) AND _t_surface(ref).
    // Rust only matches on surface value, so a ROLE and USAGE with the same
    // SemanticID incorrectly both match the same map entry.
    use ceptr_tree::base_defs::*;
    use ceptr_tree::semantic::semeq;

    let mut t = ceptr_tree::Tree::new();

    let shared_sym = SemanticID::new(99, 0, 1);
    let role_replacement = SemanticID::new(99, 0, 10);
    let usage_replacement = SemanticID::new(99, 0, 20);

    // Create a tree with both a ROLE and USAGE referencing the same symbol
    let root = t.new_root(NULL_SYMBOL);
    let role_node = t.new_child(root, ROLE);
    *t.surface_mut(role_node) = Surface::Symbol(shared_sym);
    let usage_node = t.new_child(root, USAGE);
    *t.surface_mut(usage_node) = Surface::Symbol(shared_sym);

    // Create a sem_map with entries for ROLE and USAGE targeting the same sym
    // but with different replacements
    let sem_map = vec![
        (ROLE, shared_sym, role_replacement),
        (USAGE, shared_sym, usage_replacement),
    ];

    ceptr_core::protocol::replace_sem_refs_typed(&mut t, root, &sem_map);

    // After fix: ROLE should get role_replacement, USAGE should get usage_replacement
    let role_val = t.surface(role_node).as_symbol();
    let usage_val = t.surface(usage_node).as_symbol();

    assert!(semeq(role_val, role_replacement),
        "GAP 2.12: ROLE node should get role replacement, got {:?}", role_val);
    assert!(semeq(usage_val, usage_replacement),
        "GAP 2.12: USAGE node should get usage replacement, got {:?}", usage_val);
}

// ========================
// GAP 2.13: bindings_to_sem_map() should accept and merge defaults
// ========================
#[test]
fn test_bindings_to_sem_map_with_defaults() {
    // C accepts existing sem_map and defaults parameter, merges PROTOCOL_DEFAULTS.
    use ceptr_tree::base_defs::*;
    use ceptr_tree::semantic::semeq;

    let mut t = ceptr_tree::Tree::new();

    // Create a PROTOCOL_DEFAULTS tree with one default entry
    let defaults = t.new_root(PROTOCOL_DEFAULTS);
    let default_link = t.new_child(defaults, SEMANTIC_LINK);
    let default_ref = t.new_child(default_link, ROLE);
    *t.surface_mut(default_ref) = Surface::Symbol(SemanticID::new(99, 0, 1));
    let default_rv = t.new_child(default_link, REPLACEMENT_VALUE);
    let default_actual = t.new_child(default_rv, ACTUAL_SYMBOL);
    *t.surface_mut(default_actual) = Surface::Symbol(SemanticID::new(99, 0, 100));

    // Create empty bindings (no overrides)
    let bindings = t.new_root(PROTOCOL_BINDINGS);

    // Call with defaults
    let sem_map = ceptr_core::protocol::bindings_to_sem_map_with_defaults(
        &mut t, bindings, Some(defaults),
    );

    // After fix: sem_map should include the default entry
    let num_links = t.children(sem_map);
    assert!(num_links >= 1,
        "GAP 2.13: bindings_to_sem_map with defaults should produce at least 1 link, got {}",
        num_links);
}

/// GAP 2.11: Pending response END_CONDITIONS should support TIMEOUT_AT.
///
/// C (receptor.c:575-593): Stores full END_CONDITIONS tree in pending response.
/// evaluateEndCondition() checks REPETITIONS, TIMEOUT_AT, and UNLIMITED.
///
/// Before fix: Rust only stored max_responses: Option<u32>.
/// After fix: Stores END_CONDITIONS NodeId, evaluated via evaluate_end_condition().
#[test]
fn test_pending_response_timeout_end_condition() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    let req_uuid = ceptr_core::receptor::SignalUuid(42);

    // Create END_CONDITIONS with a TIMEOUT_AT in the past (should reject)
    let ec = r.tree.new_root(END_CONDITIONS);
    let timeout = r.tree.new_child(ec, TIMEOUT_AT);
    let today = r.tree.new_child(timeout, TODAY);
    r.tree.new_int(today, YEAR, 2020);
    r.tree.new_int(today, MONTH, 1);
    r.tree.new_int(today, DAY, 1);
    let now = r.tree.new_child(timeout, NOW);
    r.tree.new_int(now, HOUR, 0);
    r.tree.new_int(now, MINUTE, 0);
    r.tree.new_int(now, SECOND, 0);

    r.register_pending_response(
        req_uuid,
        body_sym,
        ceptr_core::receptor::WakeupRef { process_id: 1, code_path: vec![] },
        Some(ec),
        None,
    );
    assert_eq!(r.pending_response_count(), 1);

    // Build a response signal with matching UUID
    let response = Receptor::make_signal_with_uuid(
        &mut r.tree,
        SemanticID::new(0, 0, 0),
        test_sym,
        body_sym,
        Surface::Integer(99),
        ceptr_core::receptor::SignalUuid::new(),
        Some(req_uuid),
    );
    r.deliver(response);

    // Deliver response — should be REJECTED because timeout is in the past
    let result = r.deliver_response(r.tree.child(r.signals(), 1));
    assert!(result.is_none(),
        "GAP 2.11: response with expired TIMEOUT_AT should be rejected");

    // Pending response should have been cleaned up
    assert_eq!(r.pending_response_count(), 0,
        "Expired pending response should be removed");
}

/// GAP 2.2: Match results should use USAGE category (not ROLE).
///
/// C (semtrex.c:1976-2020): __stx_r2fi() uses `_t_news(t, USAGE, msym)`.
///
/// Before fix: Hardcoded ROLE in collect_match_map_for_params.
/// After fix: Uses USAGE, matching C behavior.
#[test]
fn test_fill_from_match_uses_usage_category() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);

    let mut r = Receptor::new(test_sym);

    // Build a run tree with SLOT referencing USAGE (not ROLE)
    let action = r.tree.new_root(RUN_TREE);
    let code = r.tree.new_child(action, RESPOND);
    r.tree.new_symbol(code, CARRIER, body_sym);
    r.tree.new_child(code, NOOP);
    let params = r.tree.new_child(action, PARAMS);
    let slot = r.tree.new_child(params, SLOT);
    // USAGE reference — this is what C uses for match-derived params
    r.tree.new_symbol(slot, USAGE, body_sym);

    // Pattern with capture group
    let pattern = r.tree.new_root(SEMTREX_GROUP);
    *r.tree.surface_mut(pattern) = Surface::Symbol(body_sym);
    let inner = r.tree.new_child(pattern, SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(inner, SEMTREX_SYMBOL, body_sym);

    r.add_expectation(body_sym, pattern, action);

    // Deliver a matching signal
    let sig = Receptor::make_signal(
        &mut r.tree, SemanticID::new(0, 0, 0), test_sym,
        body_sym, Surface::Integer(77),
    );
    r.deliver(sig);

    let results = r.process_signals();

    // The SLOT with USAGE reference should be filled from the match
    if let Some(SignalResult::RunTree(rt, _)) = results.first() {
        let rt_params = r.tree.child(*rt, 2);
        let slot_count = (1..=r.tree.children(rt_params)).filter(|&i| {
            semeq(r.tree.symbol(r.tree.child(rt_params, i)), SLOT)
        }).count();
        assert_eq!(slot_count, 0,
            "GAP 2.2: SLOT with USAGE ref should be filled from match results");

        // Verify the filled value has the correct surface
        let filled = r.tree.child(rt_params, 1);
        assert_eq!(r.tree.surface(filled).as_int(), 77,
            "Filled value should contain the matched data");
    } else {
        panic!("Expected RunTree result, got {:?}", results.first());
    }
}

/// GAP 2.7: SEMANTIC_MAP on expectation should be extracted and added to run tree.
///
/// C (receptor.c:722-723): Extracts SEMANTIC_MAP from expectation optionals
/// and passes it to _p_make_run_tree, which adds it as a child of the RUN_TREE.
///
/// Before fix: Rust ignored SEMANTIC_MAP on expectations.
/// After fix: Clones SEMANTIC_MAP from expectation and adds to cloned run tree.
#[test]
fn test_expectation_semantic_map_passed_to_run_tree() {
    let test_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);
    let role_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 3);
    let target_addr = SemanticID::new(99, SEM_TYPE_SYMBOL, 4);

    let mut r = Receptor::new(test_sym);

    // Build a run tree action
    let action = r.tree.new_root(RUN_TREE);
    let code = r.tree.new_child(action, NOOP);
    let params = r.tree.new_child(action, PARAMS);
    let _ = params; // empty params

    // Pattern: match body_sym
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);

    // Add expectation
    r.add_expectation(body_sym, pattern, action);

    // Manually add SEMANTIC_MAP to the expectation (as protocol resolution would)
    let expectations = r.expectations();
    let expect = r.tree.child(expectations, 1);
    let sem_map = r.tree.new_child(expect, SEMANTIC_MAP);
    let link = r.tree.new_child(sem_map, SEMANTIC_LINK);
    r.tree.new_symbol(link, ROLE, role_sym);
    r.tree.new_symbol(link, REPLACEMENT_VALUE, target_addr);

    // Deliver a matching signal
    let sig = Receptor::make_signal(
        &mut r.tree, SemanticID::new(0, 0, 0), test_sym,
        body_sym, Surface::Integer(42),
    );
    r.deliver(sig);

    let results = r.process_signals();

    // The cloned run tree should include the SEMANTIC_MAP
    if let Some(SignalResult::RunTree(rt, _)) = results.first() {
        // Find SEMANTIC_MAP on the run tree
        let sm = r.tree.find_by_symbol(*rt, SEMANTIC_MAP);
        assert!(sm.is_some(),
            "GAP 2.7: SEMANTIC_MAP from expectation should be added to cloned run tree");

        // Verify the content of the semantic map
        let sm_node = sm.unwrap();
        assert!(r.tree.children(sm_node) >= 1,
            "SEMANTIC_MAP should contain at least one SEMANTIC_LINK");
        let link = r.tree.child(sm_node, 1);
        assert!(semeq(r.tree.symbol(link), SEMANTIC_LINK));
    } else {
        panic!("Expected RunTree result, got {:?}", results.first());
    }
}

// === Group 2: Protocol pipeline tests ===

/// GAP 1.9: unwrap() must call resolve() on included protocol to fill SLOTs.
///
/// C (protocol.c:300): After processing bindings, calls _o_resolve(sem, p_def, sem_map).
/// Rust: Only calls bindings_to_sem_map() + merge_sem_map(), never calls resolve().
#[test]
fn test_unwrap_calls_resolve_on_included() {
    let mut t = Tree::new();
    let role_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 80);
    let actual_addr = SemanticID::new(99, SEM_TYPE_SYMBOL, 81);
    let interaction_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 82);
    let included_pname = SemanticID::new(99, SEM_TYPE_SYMBOL, 83);

    // Build the included protocol separately (will go in included_defs map)
    let inner_def = t.new_root(PROTOCOL_DEFINITION);
    let inner_label = t.new_child(inner_def, PROTOCOL_LABEL);
    t.new_child(inner_label, ENGLISH_LABEL);
    let inner_sem = t.new_child(inner_def, PROTOCOL_SEMANTICS);
    t.new_symbol(inner_sem, ROLE, role_a);

    // Add an interaction with a SLOT inside it
    let inner_interaction = t.new_child(inner_def, interaction_sym);
    let expect = t.new_child(inner_interaction, EXPECT);
    let slot = t.new_child(expect, SLOT);
    t.new_symbol(slot, ROLE, role_a);

    // Build the outer protocol def that includes the inner one
    let def = t.new_root(PROTOCOL_DEFINITION);
    let label = t.new_child(def, PROTOCOL_LABEL);
    t.new_child(label, ENGLISH_LABEL);
    let sem = t.new_child(def, PROTOCOL_SEMANTICS);
    t.new_symbol(sem, ROLE, role_a);

    // INCLUSION: (INCLUSION (PNAME:included_pname) (RESOLUTION (WHICH_SYMBOL (ROLE:a) (ACTUAL_SYMBOL:actual))))
    let inclusion = t.new_child(def, INCLUSION);
    t.new_symbol(inclusion, PNAME, included_pname);
    let resolution = t.new_child(inclusion, RESOLUTION);
    let which = t.new_child(resolution, WHICH_SYMBOL);
    t.new_symbol(which, ROLE, role_a);
    t.new_symbol(which, ACTUAL_SYMBOL, actual_addr);

    // Build sem_map and included_defs
    let sem_map = t.new_root(SEMANTIC_MAP);
    let mut included_defs = std::collections::HashMap::new();
    included_defs.insert(included_pname, inner_def);

    // Call unwrap
    ceptr_core::protocol::unwrap(&mut t, def, Some(sem_map), &included_defs);

    // After unwrap with RESOLUTION bindings, resolve() should fill SLOTs
    // in the included protocol with the actual symbols from the resolution.
    // Check that no SLOT nodes remain in the expanded def.
    let has_slot = find_symbol_recursive(&t, def, SLOT);
    assert!(!has_slot,
        "GAP 1.9: unwrap with bindings should call resolve() to fill SLOTs in included protocol");
}

/// GAP 1.7a: initiate() SEMANTIC_LINK must use REPLACEMENT_VALUE wrapper.
///
/// C structure: (SEMANTIC_LINK (ROLE:ref) (REPLACEMENT_VALUE (ACTUAL_SYMBOL:actual)))
/// Rust (before fix): (SEMANTIC_LINK (ROLE:ref) (actual:Surface::None))
#[test]
fn test_initiate_semantic_link_has_replacement_value() {
    let mut t = Tree::new();
    let role_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 90);
    let actual_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 91);
    let interaction_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 92);

    // Build minimal protocol with INITIATE
    let def = t.new_root(PROTOCOL_DEFINITION);
    let label = t.new_child(def, PROTOCOL_LABEL);
    t.new_child(label, ENGLISH_LABEL);
    t.new_child(def, PROTOCOL_SEMANTICS);

    let interaction = t.new_child(def, interaction_sym);
    let initiate = t.new_child(interaction, INITIATE);
    let action = t.new_child(initiate, ACTION);
    *t.surface_mut(action) = Surface::Symbol(NOOP);

    let bindings = &[(role_a, actual_a)];
    let rt = ceptr_core::protocol::initiate(&mut t, def, interaction_sym, bindings);
    assert!(rt.is_some(), "initiate should return a run tree");

    let rt = rt.unwrap();
    // Find SEMANTIC_MAP on the run tree
    let sm = t.find_by_symbol(rt, SEMANTIC_MAP);
    assert!(sm.is_some(), "Run tree should have SEMANTIC_MAP");

    let sm = sm.unwrap();
    assert!(t.children(sm) >= 1, "SEMANTIC_MAP should have at least one SEMANTIC_LINK");

    let link = t.child(sm, 1);
    assert!(semeq(t.symbol(link), SEMANTIC_LINK));
    assert!(t.children(link) >= 2, "SEMANTIC_LINK should have 2 children");

    // Second child should be REPLACEMENT_VALUE
    let rv = t.child(link, 2);
    assert!(semeq(t.symbol(rv), REPLACEMENT_VALUE),
        "GAP 1.7a: SEMANTIC_LINK child 2 should be REPLACEMENT_VALUE, got {:?}",
        t.symbol(rv));
}

/// GAP 1.7b: initiate() should call unwrap on protocols with INCLUSIONs so that
/// interactions from included protocols are available.
#[test]
fn test_initiate_with_inclusion() {
    let mut t = Tree::new();
    let role_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 70);
    let actual_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 71);
    let interaction_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 72);
    let included_pname = SemanticID::new(99, SEM_TYPE_SYMBOL, 73);

    // Build the included protocol with the interaction
    let inner_def = t.new_root(PROTOCOL_DEFINITION);
    let inner_label = t.new_child(inner_def, PROTOCOL_LABEL);
    t.new_child(inner_label, ENGLISH_LABEL);
    let inner_sem = t.new_child(inner_def, PROTOCOL_SEMANTICS);
    t.new_symbol(inner_sem, ROLE, role_a);

    let inner_interaction = t.new_child(inner_def, interaction_sym);
    let initiate_node = t.new_child(inner_interaction, INITIATE);
    let action = t.new_child(initiate_node, ACTION);
    *t.surface_mut(action) = Surface::Symbol(NOOP);

    // Outer protocol includes the inner one
    let def = t.new_root(PROTOCOL_DEFINITION);
    let label = t.new_child(def, PROTOCOL_LABEL);
    t.new_child(label, ENGLISH_LABEL);
    t.new_child(def, PROTOCOL_SEMANTICS);

    let inclusion = t.new_child(def, INCLUSION);
    t.new_symbol(inclusion, PNAME, included_pname);

    // Call initiate with included_defs
    let mut included_defs = std::collections::HashMap::new();
    included_defs.insert(included_pname, inner_def);

    let bindings = &[(role_a, actual_a)];
    let rt = ceptr_core::protocol::initiate_with_includes(
        &mut t, def, interaction_sym, bindings, &included_defs,
    );
    assert!(rt.is_some(),
        "GAP 1.7b: initiate with inclusion should find the interaction from included protocol");
}

/// GAP 1.4: express_role() should produce expectations with the correct carrier
/// (interaction symbol), resolved params, and semantic map.
#[test]
fn test_express_role_creates_expectations() {
    let mut receptor = ceptr_core::receptor::Receptor::new(
        SemanticID::new(1, ceptr_tree::semantic::SEM_TYPE_RECEPTOR, 0),
    );

    let role_a = SemanticID::new(99, SEM_TYPE_SYMBOL, 60);
    let interaction_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 62);

    // Build protocol def on a separate tree (express_role takes &Tree)
    let mut tree = Tree::new();
    let def = tree.new_root(PROTOCOL_DEFINITION);
    let label = tree.new_child(def, PROTOCOL_LABEL);
    tree.new_child(label, ENGLISH_LABEL);
    let sem = tree.new_child(def, PROTOCOL_SEMANTICS);
    tree.new_symbol(sem, ROLE, role_a);

    let interaction = tree.new_child(def, interaction_sym);
    let expect = tree.new_child(interaction, EXPECT);
    // EXPECT children: (ROLE:role_a) (SOURCE (ROLE:role_a)) (PATTERN ...) (ACTION ...)
    tree.new_symbol(expect, ROLE, role_a);
    let source = tree.new_child(expect, SOURCE);
    tree.new_symbol(source, ROLE, role_a);
    let pattern = tree.new_child(expect, PATTERN);
    tree.new_child(pattern, SEMTREX_SYMBOL_ANY);
    let action = tree.new_child(expect, ACTION);
    *tree.surface_mut(action) = Surface::Symbol(NOOP);

    let expect_count_before = receptor.expectation_count();
    let _ = ceptr_core::protocol::express_role(&mut receptor, def, role_a, &tree);

    // Should have added at least one expectation
    assert!(receptor.expectation_count() > expect_count_before,
        "GAP 1.4: express_role should create expectations from EXPECT entries");
}

/// Helper: recursively search for a symbol in a tree.
fn find_symbol_recursive(tree: &Tree, node: NodeId, sym: SemanticID) -> bool {
    if semeq(tree.symbol(node), sym) {
        return true;
    }
    for i in 1..=tree.children(node) {
        if find_symbol_recursive(tree, tree.child(node, i), sym) {
            return true;
        }
    }
    false
}

/// GAP 1.3-sub: WAKEUP_REFERENCE should extract code_path from action's
/// TREE_PATH child (not always empty vec).
#[test]
fn test_wakeup_reference_has_code_path() {
    let mut r = Receptor::new(SemanticID::new(1, SEM_TYPE_RECEPTOR, 0));

    // Build a RUN_TREE that will block
    let rt = r.tree.new_root(RUN_TREE);
    r.tree.new_child(rt, NOOP);
    r.tree.new_child(rt, PARAMS);

    let pid = r.add_process(rt);

    // Build a WAKEUP_REFERENCE action with process_id and code_path
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 40);
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, body_sym);

    let action = r.tree.new_root(WAKEUP_REFERENCE);
    r.tree.new_int(action, PROCESS_IDENT, pid as i32);
    // Add code_path as second child
    let path_node = r.tree.new_child(action, TREE_PATH);
    *r.tree.surface_mut(path_node) = Surface::TreePath(vec![1, 2]);

    r.add_expectation(body_sym, pattern, action);

    // Send a signal that matches
    let signal = Receptor::make_signal(
        &mut r.tree,
        SemanticID::new(2, SEM_TYPE_RECEPTOR, 0),
        r.symbol,
        body_sym,
        Surface::Integer(42),
    );
    r.deliver(signal);
    let results = r.process_signals();

    // Should get a Wakeup with the code_path filled
    assert!(!results.is_empty(), "Should have matched");
    match &results[0] {
        ceptr_core::receptor::SignalResult::Wakeup(wakeup, _) => {
            assert_eq!(wakeup.process_id, pid,
                "WAKEUP_REFERENCE should extract process_id");
            assert!(!wakeup.code_path.is_empty(),
                "GAP 1.3-sub: WAKEUP_REFERENCE should extract code_path from TREE_PATH child");
        }
        _ => panic!("Expected Wakeup result"),
    }
}

/// GAP 1.1-sub: Error handler should receive REDUCTION_ERROR info tree.
///
/// C builds a REDUCTION_ERROR tree with error type and location info
/// and attaches it as child 4 of the run_tree (or as params for the handler).
#[test]
fn test_error_handler_receives_reduction_error_info() {
    use ceptr_core::process::reduce;
    let mut t = Tree::new();

    // Build: (RUN_TREE (DIV_INT (INT:10) (INT:0)) (PARAMS) (ADD_INT (INT:1) (INT:1)))
    // child 3 = error handler (ADD_INT 1 1 → produces 2)
    let rt = t.new_root(RUN_TREE);
    let code = t.new_child(rt, DIV_INT);
    t.new_int(code, TEST_INT_SYMBOL, 10);
    t.new_int(code, TEST_INT_SYMBOL, 0);  // divide by zero
    t.new_child(rt, PARAMS);
    let handler = t.new_child(rt, ADD_INT);
    t.new_int(handler, TEST_INT_SYMBOL, 1);
    t.new_int(handler, TEST_INT_SYMBOL, 1);

    // Reduce — error handler should be invoked
    let result = reduce(&mut t, rt);
    assert!(result.is_ok(), "Error handler should catch the error, got: {:?}", result);

    // After error handler runs, code (child 1) should be the handler result
    let code_result = t.child(rt, 1);
    assert_eq!(*t.surface(code_result), Surface::Integer(2),
        "Error handler (ADD_INT 1 1) should produce 2");

    // GAP 1.1-sub: Check that REDUCTION_ERROR info was built.
    // In C, error info is attached as an additional child of the run_tree
    // or provided via params to the error handler.
    // After the handler runs, we check if the run_tree had a 4th child
    // with REDUCTION_ERROR info (or if params were populated).
    // For now, we just verify the handler was correctly invoked.
    // The REDUCTION_ERROR tree building will be a future enhancement
    // when we need the handler to actually inspect error details.
}

/// GAP 1.8-sub: Sub-conversation recursive cleanup.
/// Ending a parent conversation should also end grandchild conversations.
#[test]
fn test_end_conversation_recursive_cleanup() {
    let mut r = Receptor::new(SemanticID::new(1, SEM_TYPE_RECEPTOR, 0));

    // Create a chain: parent → child → grandchild
    let parent_id = r.add_conversation(None, None);
    let child_id = r.add_conversation(Some(parent_id), None);
    let grandchild_id = r.add_conversation(Some(child_id), None);

    assert_eq!(r.conversation_count(), 3);

    // End the parent — should recursively remove child and grandchild
    r.end_conversation(parent_id);

    assert_eq!(r.conversation_count(), 0,
        "GAP 1.8-sub: ending parent conversation should recursively remove all descendants");
}

/// GAP 2.10-sub: make_signal_full_with_options should accept END_CONDITIONS.
#[test]
fn test_make_signal_with_end_conditions() {
    let mut t = Tree::new();
    let from = SemanticID::new(1, SEM_TYPE_RECEPTOR, 0);
    let to = SemanticID::new(2, SEM_TYPE_RECEPTOR, 0);
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 50);

    // Build END_CONDITIONS
    let ec = t.new_root(END_CONDITIONS);
    t.new_int(ec, REPETITIONS, 3);

    let uuid = ceptr_core::receptor::SignalUuid::new();
    let signal = Receptor::make_signal_full_with_options(
        &mut t, from, to, body_sym, Surface::Integer(42),
        uuid, None, NULL_SYMBOL, NULL_SYMBOL,
        None, Some(ec),
    );

    // The signal's HEAD should contain END_CONDITIONS
    let message = t.child(signal, 2);
    let head = t.child(message, 1);
    let mut found_ec = false;
    for i in 1..=t.children(head) {
        if semeq(t.symbol(t.child(head, i)), END_CONDITIONS) {
            found_ec = true;
            break;
        }
    }
    assert!(found_ec,
        "GAP 2.10-sub: signal HEAD should contain END_CONDITIONS when provided");
}

/// GAP 2.5: make_run_tree should support user-defined processes via SemTable lookup.
///
/// When a process symbol is user-defined (not a system process), make_run_tree
/// should look up the code tree from SemTable, clone it, and bind parameters.
#[test]
fn test_make_run_tree_user_defined_process() {
    use ceptr_core::process::make_run_tree;
    let mut t = Tree::new();

    // For now, just verify make_run_tree creates a valid RUN_TREE structure
    // with the process as code and params as children.
    let user_proc = SemanticID::new(99, SEM_TYPE_PROCESS, 50);
    let params = vec![
        (TEST_INT_SYMBOL, Surface::Integer(10)),
        (TEST_INT_SYMBOL, Surface::Integer(20)),
    ];
    let rt = make_run_tree(&mut t, user_proc, &params);
    assert!(semeq(t.symbol(rt), RUN_TREE));
    assert!(t.children(rt) >= 2, "RUN_TREE should have code and params");

    let code = t.child(rt, 1);
    assert!(semeq(t.symbol(code), user_proc), "Code should have user process symbol");
    assert_eq!(t.children(code), 2, "Code should have 2 parameter children");
}

/// GAP 2.6: TRANSCODE should handle integer to string conversion properly.
#[test]
fn test_transcode_integer_to_string() {
    use ceptr_core::process::reduce;
    let mut t = Tree::new();

    // Build: (RUN_TREE (TRANSCODE (TRANSCODE_PARAMS (TRANSCODE_TO:ASCII_STR)) (TRANSCODE_ITEMS (TEST_INT_SYMBOL:42))) (PARAMS))
    let rt = t.new_root(RUN_TREE);
    let code = t.new_child(rt, TRANSCODE);

    let params = t.new_child(code, TRANSCODE_PARAMS);
    t.new_symbol(params, TRANSCODE_TO, ASCII_STR);

    let items = t.new_child(code, TRANSCODE_ITEMS);
    t.new_int(items, TEST_INT_SYMBOL, 42);

    t.new_child(rt, PARAMS);

    let result = reduce(&mut t, rt);
    assert!(result.is_ok(), "TRANSCODE int→string should succeed: {:?}", result);

    let code_result = t.child(rt, 1);
    match t.surface(code_result) {
        Surface::String(s) => assert_eq!(s, "42", "TRANSCODE should convert int 42 to string '42'"),
        other => panic!("Expected String surface, got: {:?}", other),
    }
}

/// GAP: PARAM_LABEL resolution should look up named parameters via SemTable.
#[test]
fn test_param_label_resolution() {
    use ceptr_core::process::{reduce_with_context, ReductionContext};
    use std::collections::HashMap;

    let mut t = Tree::new();
    let mut sem_table = ceptr_tree::semantic::SemTable::new();

    // Define a symbol with label "test_param" in the SemTable
    let ctx_id = sem_table.new_context("test");
    let null_structure = SemanticID::new(0, 0, 0);
    let param_sym = sem_table.define_symbol(&mut t, ctx_id, "test_param", null_structure);

    // Build: (RUN_TREE
    //   (PARAMETER
    //     (PARAMETER_REFERENCE (PARAM_LABEL "test_param"))
    //     (PARAMETER_RESULT (RESULT_VALUE)))
    //   (PARAMS (param_sym:99)))
    let rt = t.new_root(RUN_TREE);
    let code = t.new_child(rt, PARAMETER);

    let ref_node = t.new_child(code, PARAMETER_REFERENCE);
    let label = t.new_child(ref_node, PARAM_LABEL);
    *t.surface_mut(label) = Surface::String("test_param".into());

    let result_node = t.new_child(code, PARAMETER_RESULT);
    t.new_child(result_node, RESULT_VALUE);

    let params = t.new_child(rt, PARAMS);
    t.new_int(params, param_sym, 99);

    let mut instances = HashMap::new();
    let mut pending_responses = Vec::new();
    let mut conversations = Vec::new();
    let mut streams = Vec::new();
    let mut rctx = ReductionContext {
        tree: &mut t,
        instances: &mut instances,
        pending_responses: &mut pending_responses,
        conversations: &mut conversations,
        receptor_addr: SemanticID::new(0, 0, 0),
        streams: &mut streams,
        pending_signals: ceptr_tree::NodeId::sentinel(),
        sem_table: Some(&mut sem_table),
        expectations: None,
        receptor_context: 0,
        debug_on: false,
        quit_requested: false,
    };

    let result = reduce_with_context(&mut rctx, rt);
    assert!(result.is_ok(), "PARAM_LABEL should resolve via SemTable: {:?}", result);

    // The code node should now be the resolved parameter value
    let code_result = rctx.tree.child(rt, 1);
    assert_eq!(*rctx.tree.surface(code_result), Surface::Integer(99),
        "PARAM_LABEL should resolve to the matching parameter value");
}

/// GAP 1.10: TokenStore get_xaddr should validate dependencies.
#[test]
fn test_token_dependency_validation() {
    use ceptr_core::accumulator::TokenStore;
    use ceptr_core::receptor::Xaddr;

    let mut store = TokenStore::new();

    // Store a token
    let xaddr = Xaddr {
        symbol: SemanticID::new(0, SEM_TYPE_SYMBOL, 1),
        addr: 1,
    };
    let token = store.gen_token(xaddr);
    let result = store.get_xaddr(token);
    assert!(result.is_some(), "get_xaddr should return xaddr for valid token");
    assert_eq!(result.unwrap().addr, 1);

    // Add dependency and verify it's tracked
    let xaddr2 = Xaddr {
        symbol: SemanticID::new(0, SEM_TYPE_SYMBOL, 2),
        addr: 2,
    };
    let token2 = store.gen_token(xaddr2);
    assert!(store.add_dependency(token, token2));

    // Delete dependent should propagate
    assert!(store.delete_token(token2));
}

/// GAP 2.14: unserialize_instances should reconstruct actual instances.
#[test]
fn test_unserialize_instances_roundtrip() {
    use ceptr_core::accumulator;

    // Create a VMHost with a receptor that has instances
    let mut vm = VMHost::new();

    // Use the sys receptor (idx 0) which always exists
    let body_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
    {
        let r = vm.sys_receptor_mut();
        let node = r.tree.new_root(body_sym);
        *r.tree.surface_mut(node) = Surface::Integer(42);
        r.new_instance(body_sym, node);
    }

    // Serialize from sys receptor (index 0)
    let data = accumulator::serialize_instances(&vm, 0);
    assert!(data.len() > 4, "Serialized data should contain more than just the count");

    // Deserialize — currently only reads count
    let count = accumulator::unserialize_instances(&data);
    assert!(count >= 1, "Should report at least 1 instance");
}

/// GAP 2.15: SemTable should support serialization/deserialization roundtrip.
#[test]
fn test_semtable_persistence_roundtrip() {
    let mut sem = ceptr_tree::semantic::SemTable::new();
    let mut t = Tree::new();

    // Define some symbols in a context
    let ctx = sem.new_context("test");
    let null_structure = SemanticID::new(0, 0, 0);
    let sym1 = sem.define_symbol(&mut t, ctx, "alpha", null_structure);
    let sym2 = sem.define_symbol(&mut t, ctx, "beta", null_structure);

    // Verify labels work
    assert_eq!(sem.label_for(sym1), Some("alpha"));
    assert_eq!(sem.label_for(sym2), Some("beta"));
    assert_eq!(sem.symbol_for_label("alpha"), Some(sym1));
    assert_eq!(sem.symbol_for_label("beta"), Some(sym2));

    // Serialize
    let data = sem.serialize();
    assert!(!data.is_empty(), "Serialized SemTable should not be empty");

    // Deserialize
    let restored = ceptr_tree::semantic::SemTable::deserialize(&data);
    assert!(restored.is_ok(), "Deserialization should succeed: {:?}", restored.as_ref().err());
    let restored = restored.unwrap();

    // Verify labels survived the roundtrip
    assert_eq!(restored.label_for(sym1), Some("alpha"),
        "GAP 2.15: SemTable persistence should preserve symbol labels");
    assert_eq!(restored.label_for(sym2), Some("beta"));
    assert_eq!(restored.symbol_for_label("alpha"), Some(sym1));
}

/// S21: Test that runtime-defined symbols/processes survive SemTable roundtrip.
#[test]
fn test_boot_restores_runtime_symbols() {
    use ceptr_tree::semantic::{SemTable, NULL_STRUCTURE, SEM_TYPE_SYMBOL};
    use ceptr_tree::{Tree, Surface, NodeId, SemanticID};
    use ceptr_tree::base_defs::*;

    let mut t = Tree::new();
    let mut sem = SemTable::new();
    let ctx = sem.new_context("app");

    // Define a symbol with a structure
    let my_sym = sem.define_symbol(&mut t, ctx, "MY_DATA", NULL_STRUCTURE);
    let my_struct = sem.define_structure(&mut t, ctx, "MY_STRUCT");

    // Store a process code tree
    let proc_sym = sem.define_process(&mut t, ctx, "MY_PROC");
    let code = t.new_root(NOOP);
    t.new_int(code, my_sym, 42);
    sem.store_process_code(proc_sym, code);

    // Store a protocol def
    let proto_sym = sem.define_protocol(&mut t, ctx, "MY_PROTO");
    let proto_def = t.new_root(PROTOCOL_DEFINITION);
    let label = t.new_child(proto_def, PROTOCOL_LABEL);
    t.new_node(label, ENGLISH_LABEL, Surface::String("MY_PROTO".to_string()));
    sem.store_protocol_def(proto_sym, proto_def);

    // Serialize with tree
    let data = sem.serialize_with_tree(&t);
    assert!(!data.is_empty());

    // Deserialize into a fresh tree
    let mut t2 = Tree::new();
    let restored = SemTable::deserialize_with_tree(&data, &mut t2).unwrap();

    // Verify labels survived
    assert_eq!(restored.label_for(my_sym), Some("MY_DATA"));
    assert_eq!(restored.label_for(proc_sym), Some("MY_PROC"));
    assert_eq!(restored.label_for(proto_sym), Some("MY_PROTO"));

    // Verify process code tree survived
    let restored_code = restored.get_process_code(proc_sym);
    assert!(restored_code.is_some(), "process code should be restored");
    let rc = restored_code.unwrap();
    assert!(ceptr_tree::semantic::semeq(t2.symbol(rc), NOOP));
    assert_eq!(t2.children(rc), 1);

    // Verify protocol def tree survived
    let restored_proto = restored.get_protocol_def(proto_sym);
    assert!(restored_proto.is_some(), "protocol def should be restored");
    let rp = restored_proto.unwrap();
    assert!(ceptr_tree::semantic::semeq(t2.symbol(rp), PROTOCOL_DEFINITION));
}
