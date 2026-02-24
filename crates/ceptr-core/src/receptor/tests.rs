use super::*;
use ceptr_tree::Surface;
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;

const TEST_RECEPTOR: SemanticID = SemanticID {
    context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 10,
};
const TEST_SYMBOL: SemanticID = SemanticID {
    context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 11,
};

// Maps to testReceptorCreate (receptor_spec.h:17)
#[test]
fn test_receptor_create() {
    let r = Receptor::new(TEST_RECEPTOR);

    // Verify root structure
    assert!(semeq(r.tree.symbol(r.root), RECEPTOR_INSTANCE));

    // Verify flux structure
    let flux = r.flux();
    assert!(semeq(r.tree.symbol(flux), FLUX));
    assert_eq!(r.tree.children(flux), 1); // DEFAULT_ASPECT

    let aspect = r.default_aspect();
    assert!(semeq(r.tree.symbol(aspect), DEFAULT_ASPECT));
    assert_eq!(r.tree.children(aspect), 2); // EXPECTATIONS, SIGNALS

    assert!(semeq(r.tree.symbol(r.expectations()), EXPECTATIONS));
    assert!(semeq(r.tree.symbol(r.signals()), SIGNALS));
    assert_eq!(r.expectation_count(), 0);
    assert_eq!(r.signal_count(), 0);

    assert_eq!(r.state, ReceptorState::Alive);
}

// Maps to testReceptorSignalDeliver (receptor_spec.h:67)
#[test]
fn test_receptor_signal_deliver() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Create and deliver a signal
    let sig = Receptor::make_signal(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::Integer(42),
    );

    r.deliver(sig);
    assert_eq!(r.signal_count(), 1);

    // Deliver another
    let sig2 = Receptor::make_signal(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::String("hello".into()),
    );
    r.deliver(sig2);
    assert_eq!(r.signal_count(), 2);
}

/// Signals include a SIGNAL_TIMESTAMP in the ENVELOPE.
///
/// Addresses C @todo at receptor.c:513 — "signal should have timestamps".
#[test]
fn test_receptor_signal_timestamp() {
    let mut tree = Tree::new();
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i32;
    let sig = Receptor::make_signal(
        &mut tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::Integer(1),
    );
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i32;

    let ts = Receptor::signal_timestamp(&tree, sig);
    assert!(ts >= before, "timestamp {} should be >= {}", ts, before);
    assert!(ts <= after, "timestamp {} should be <= {}", ts, after);
}

// Maps to testReceptorExpectation (receptor_spec.h:46)
#[test]
fn test_receptor_expectations() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add an expectation
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);

    let action = r.tree.new_root(ACTION);

    r.add_expectation(TEST_SYMBOL, pattern, action);

    assert_eq!(r.expectation_count(), 1);

    let expect = r.tree.child(r.expectations(), 1);
    assert!(semeq(r.tree.symbol(expect), EXPECTATION));
    // First child is CARRIER
    let carrier = r.tree.child(expect, 1);
    assert!(semeq(r.tree.symbol(carrier), CARRIER));
}

#[test]
fn test_process_signals_match() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add an expectation: carrier=TEST_SYMBOL, pattern matches TEST_SYMBOL
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);

    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(TEST_SYMBOL);

    r.add_expectation(TEST_SYMBOL, pattern, action);

    // Create and deliver a matching signal
    let sig = Receptor::make_signal(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::None,
    );
    r.deliver(sig);

    let results = r.process_signals();
    assert_eq!(results.len(), 1);
    match &results[0] {
        SignalResult::BuiltinAction(sym) => assert!(semeq(*sym, TEST_SYMBOL)),
        _ => panic!("expected BuiltinAction"),
    }
}

#[test]
fn test_process_signals_no_match() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add expectation for TEST_SYMBOL
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(TEST_SYMBOL);
    r.add_expectation(TEST_SYMBOL, pattern, action);

    // Deliver a signal with a DIFFERENT symbol in body
    let other_sym = SemanticID {
        context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 99,
    };
    let sig = Receptor::make_signal(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        other_sym,
        Surface::None,
    );
    r.deliver(sig);

    let results = r.process_signals();
    assert_eq!(results.len(), 1);
    match &results[0] {
        SignalResult::Unmatched => {}
        _ => panic!("expected Unmatched"),
    }
}

// Maps to testReceptorInstances (receptor_spec.h)
#[test]
fn test_receptor_instances_standalone() {
    let mut inst = Instances::new();

    let mut tree = Tree::new();
    let root = tree.new_root(TEST_SYMBOL);
    let node = tree.new_int(root, TEST_SYMBOL, 314);

    let idx = inst.store(TEST_SYMBOL, node);
    assert_eq!(idx, 1);
    assert_eq!(inst.count(), 1);

    let (sym, _nid) = inst.get(idx).unwrap();
    assert!(semeq(sym, TEST_SYMBOL));

    assert!(inst.delete(idx));
    assert_eq!(inst.count(), 0);
}

// === Phase C1: Receptor instance CRUD tests ===

#[test]
fn test_receptor_instance_crud() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Store an instance
    let node1 = r.tree.new_root(TEST_SYMBOL);
    *r.tree.surface_mut(node1) = Surface::Integer(42);
    let xaddr1 = r.new_instance(TEST_SYMBOL, node1);
    assert_eq!(xaddr1.addr, 1);
    assert_eq!(r.instance_count(), 1);

    // Retrieve it
    let retrieved = r.get_instance(xaddr1).unwrap();
    assert_eq!(r.tree.surface(retrieved).as_int(), 42);

    // Store another
    let node2 = r.tree.new_root(TEST_SYMBOL);
    *r.tree.surface_mut(node2) = Surface::Integer(99);
    let xaddr2 = r.new_instance(TEST_SYMBOL, node2);
    assert_eq!(xaddr2.addr, 2);
    assert_eq!(r.instance_count(), 2);

    // Update first
    let node3 = r.tree.new_root(TEST_SYMBOL);
    *r.tree.surface_mut(node3) = Surface::Integer(100);
    assert!(r.set_instance(xaddr1, node3));
    assert_eq!(r.tree.surface(r.get_instance(xaddr1).unwrap()).as_int(), 100);

    // Delete first
    let old = r.delete_instance(xaddr1);
    assert!(old.is_some());
    assert_eq!(r.instance_count(), 1);
    assert!(r.get_instance(xaddr1).is_none());

    // Second still exists
    assert!(r.get_instance(xaddr2).is_some());
}

// === Phase C2-C3: Expectation lifecycle tests ===

#[test]
fn test_receptor_remove_expectation() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);
    r.add_expectation(TEST_SYMBOL, pattern, action);
    assert_eq!(r.expectation_count(), 1);

    r.remove_expectation(1);
    assert_eq!(r.expectation_count(), 0);
}

#[test]
fn test_receptor_remove_expectation_with_cleanup() {
    // Removing an expectation should also clean up pending responses
    // with matching carrier. Maps from C receptor.c:178 @todo.
    let mut r = Receptor::new(TEST_RECEPTOR);

    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);
    r.add_expectation(TEST_SYMBOL, pattern, action);

    // Add pending responses — one matching the carrier, one not
    r.pending_responses.push(PendingResponse {
        uuid: SignalUuid(1),
        carrier: TEST_SYMBOL,
        wakeup: WakeupRef { process_id: 0, code_path: vec![] },
        end_conditions: None,
        conversation_id: None,
    });
    r.pending_responses.push(PendingResponse {
        uuid: SignalUuid(2),
        carrier: SemanticID::new(99, 0, 999), // different carrier
        wakeup: WakeupRef { process_id: 0, code_path: vec![] },
        end_conditions: None,
        conversation_id: None,
    });
    assert_eq!(r.pending_responses.len(), 2);

    r.remove_expectation_with_cleanup(1);
    assert_eq!(r.expectation_count(), 0);
    // Only the non-matching pending response should survive
    assert_eq!(r.pending_responses.len(), 1);
    assert_eq!(r.pending_responses[0].uuid, SignalUuid(2));
}

#[test]
fn test_receptor_expectation_with_end_condition() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);
    *r.tree.surface_mut(action) = Surface::Symbol(TEST_SYMBOL);

    r.add_expectation_with_end(TEST_SYMBOL, pattern, action, Some(1));
    assert_eq!(r.expectation_count(), 1);

    // Verify END_CONDITIONS node exists in the expectation
    let expect = r.tree.child(r.expectations(), 1);
    let end_cond = r.tree.find_by_symbol(expect, END_CONDITIONS);
    assert!(end_cond.is_some());
}

#[test]
fn test_receptor_instance_by_symbol() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let other_sym = SemanticID {
        context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 50,
    };

    // Store instances of two different types
    let n1 = r.tree.new_root(TEST_SYMBOL);
    r.new_instance(TEST_SYMBOL, n1);
    let n2 = r.tree.new_root(TEST_SYMBOL);
    r.new_instance(TEST_SYMBOL, n2);
    let n3 = r.tree.new_root(other_sym);
    r.new_instance(other_sym, n3);

    let test_instances = r.get_instances_by_symbol(TEST_SYMBOL);
    assert_eq!(test_instances.len(), 2);
    let other_instances = r.get_instances_by_symbol(other_sym);
    assert_eq!(other_instances.len(), 1);
}

// === Phase C4: Request/Response tests ===

// Maps to testReceptorResponseDeliver (receptor_spec.h)
#[test]
fn test_receptor_request_response() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Create a request signal
    let req_uuid = SignalUuid::new();
    let _request = Receptor::make_signal_with_uuid(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::String("what time?".into()),
        req_uuid,
        None,
    );

    // Register pending response
    r.register_pending_response_with_count(
        req_uuid,
        TEST_SYMBOL,
        WakeupRef { process_id: 1, code_path: vec![1, 2] },
        Some(1),
        None,
    );
    assert_eq!(r.pending_response_count(), 1);

    // Create a response signal referencing the request's UUID
    let response = Receptor::make_signal_with_uuid(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::String("3:30pm".into()),
        SignalUuid::new(),
        Some(req_uuid),
    );
    r.deliver(response);

    // Deliver the response — should match pending response
    let delivered_signal = r.tree.child(r.signals(), 1);
    let result = r.deliver_response(delivered_signal);

    assert!(result.is_some());
    let (wakeup, body_node) = result.unwrap();
    assert_eq!(wakeup.process_id, 1);
    assert_eq!(wakeup.code_path, vec![1, 2]);

    // Verify body content
    assert_eq!(r.tree.surface(body_node).as_str(), "3:30pm");

    // Pending response should be cleaned up (max_responses was 1)
    assert_eq!(r.pending_response_count(), 0);
}

#[test]
fn test_receptor_response_no_match() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Create a response with no matching pending request
    let response = Receptor::make_signal_with_uuid(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::Integer(42),
        SignalUuid::new(),
        Some(SignalUuid(99999)),  // non-existent request UUID
    );
    r.deliver(response);

    let delivered = r.tree.child(r.signals(), 1);
    let result = r.deliver_response(delivered);
    assert!(result.is_none());
}

#[test]
fn test_receptor_response_unlimited() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let req_uuid = SignalUuid::new();
    r.register_pending_response_with_count(
        req_uuid,
        TEST_SYMBOL,
        WakeupRef { process_id: 1, code_path: vec![] },
        None,  // unlimited
        None,
    );

    // First response
    let resp1 = Receptor::make_signal_with_uuid(
        &mut r.tree, TEST_RECEPTOR, TEST_RECEPTOR,
        TEST_SYMBOL, Surface::Integer(1),
        SignalUuid::new(), Some(req_uuid),
    );
    r.deliver(resp1);
    let sig1 = r.tree.child(r.signals(), 1);
    assert!(r.deliver_response(sig1).is_some());

    // Pending response should NOT be cleaned up (unlimited)
    assert_eq!(r.pending_response_count(), 1);

    // Second response also matches
    let resp2 = Receptor::make_signal_with_uuid(
        &mut r.tree, TEST_RECEPTOR, TEST_RECEPTOR,
        TEST_SYMBOL, Surface::Integer(2),
        SignalUuid::new(), Some(req_uuid),
    );
    r.deliver(resp2);
    let sig2 = r.tree.child(r.signals(), 2);
    assert!(r.deliver_response(sig2).is_some());
    assert_eq!(r.pending_response_count(), 1);
}

// === Phase C5: Conversation tests ===

// Maps to testReceptorConversations (receptor_spec.h)
#[test]
fn test_receptor_conversations() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add a top-level conversation
    let conv1 = r.add_conversation(None, None);
    assert_eq!(r.conversation_count(), 1);

    // Find it
    let found = r.find_conversation(conv1);
    assert!(found.is_some());
    assert!(found.unwrap().active);

    // Add a sub-conversation
    let conv2 = r.add_conversation(Some(conv1), None);
    assert_eq!(r.conversation_count(), 2);

    // Verify parent relationship
    let sub = r.find_conversation(conv2).unwrap();
    assert_eq!(sub.parent_id, Some(conv1));

    // Get sub-conversations of conv1
    let subs = r.sub_conversations(conv1);
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].id, conv2);
}

// Maps to testReceptorDeliverConversation (receptor_spec.h)
#[test]
fn test_receptor_end_conversation() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Start conversation with wakeup
    let wakeup = WakeupRef { process_id: 5, code_path: vec![1] };
    let conv_id = r.add_conversation(None, Some(wakeup));

    // Add a pending response tied to this conversation
    let req_uuid = SignalUuid::new();
    r.register_pending_response_with_count(
        req_uuid,
        TEST_SYMBOL,
        WakeupRef { process_id: 5, code_path: vec![] },
        Some(1),
        Some(conv_id),
    );
    assert_eq!(r.pending_response_count(), 1);

    // End the conversation
    let wakeup = r.end_conversation(conv_id);
    assert!(wakeup.is_some());
    assert_eq!(wakeup.unwrap().process_id, 5);

    // Conversation and its pending responses should be cleaned up
    assert_eq!(r.conversation_count(), 0);
    assert_eq!(r.pending_response_count(), 0);
}

#[test]
fn test_receptor_end_conversation_with_sub() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let parent = r.add_conversation(None, None);
    let _child = r.add_conversation(Some(parent), None);
    assert_eq!(r.conversation_count(), 2);

    // Ending parent should also remove sub-conversations
    r.end_conversation(parent);
    assert_eq!(r.conversation_count(), 0);
}

// === Phase C6: Runtime definition tests ===

// Maps to testReceptorDef (receptor_spec.h)
// === Phase C7: Receptor serialization tests ===

// Maps to testReceptorSerialize (receptor_spec.h)
#[test]
fn test_receptor_serialize_roundtrip() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add an expectation
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);
    r.add_expectation(TEST_SYMBOL, pattern, action);

    // Store an instance
    let node = r.tree.new_root(TEST_SYMBOL);
    *r.tree.surface_mut(node) = Surface::Integer(42);
    r.new_instance(TEST_SYMBOL, node);

    // Serialize
    let data = r.serialize();
    assert!(!data.is_empty());

    // Deserialize
    let r2 = Receptor::deserialize(&data, TEST_RECEPTOR);
    assert!(semeq(r2.tree.symbol(r2.root), RECEPTOR_INSTANCE));
    assert_eq!(r2.state, ReceptorState::Alive);

    // The tree structure should be preserved
    let flux = r2.flux();
    assert!(semeq(r2.tree.symbol(flux), FLUX));

    // Expectations should be preserved in the tree
    assert_eq!(r2.expectation_count(), 1);
}

// === Phase C6: Runtime definition tests ===

#[test]
fn test_receptor_runtime_definitions() {
    use ceptr_tree::semantic::SemTable;

    let mut sem = SemTable::new();
    let mut tree = Tree::new();
    let context = sem.new_context("test");

    // Define a symbol
    let my_sym = Receptor::define_symbol(&mut sem, &mut tree, context, "MY_SYMBOL", INTEGER);
    assert_eq!(my_sym.context, context);
    assert_eq!(my_sym.semtype, ceptr_tree::semantic::SEM_TYPE_SYMBOL);

    // Retrieve structure association
    let structure = sem.get_symbol_structure(my_sym);
    assert!(structure.is_some());
    assert!(semeq(structure.unwrap(), INTEGER));

    // Define a structure
    let my_struct = Receptor::define_structure(&mut sem, &mut tree, context, "MY_STRUCT");
    assert_eq!(my_struct.context, context);
    assert_eq!(my_struct.semtype, ceptr_tree::semantic::SEM_TYPE_STRUCTURE);

    // Define a process
    let my_proc = Receptor::define_process(&mut sem, &mut tree, context, "MY_PROCESS");
    assert_eq!(my_proc.context, context);
    assert_eq!(my_proc.semtype, ceptr_tree::semantic::SEM_TYPE_PROCESS);
}

#[test]
fn test_signal_uuid_extraction() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let sig = Receptor::make_signal(
        &mut r.tree, TEST_RECEPTOR, TEST_RECEPTOR,
        TEST_SYMBOL, Surface::Integer(42),
    );

    let uuid = Receptor::signal_uuid(&r.tree, sig);
    assert!(uuid.0 > 0);

    // No response-to on a regular signal
    assert!(Receptor::signal_response_to(&r.tree, sig).is_none());

    // Make a response signal
    let req_uuid = SignalUuid::new();
    let resp = Receptor::make_signal_with_uuid(
        &mut r.tree, TEST_RECEPTOR, TEST_RECEPTOR,
        TEST_SYMBOL, Surface::Integer(99),
        SignalUuid::new(), Some(req_uuid),
    );
    let extracted = Receptor::signal_response_to(&r.tree, resp);
    assert_eq!(extracted, Some(req_uuid));
}

// === Process Queue Integration tests ===

#[test]
fn test_receptor_process_queue() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Create a run tree: (RUN_TREE (ADD_INT 10 20) (PARAMS ...))
    let rt = crate::process::make_run_tree(&mut r.tree, ADD_INT, &[
        (TEST_INT_SYMBOL, Surface::Integer(10)),
        (TEST_INT_SYMBOL, Surface::Integer(20)),
    ]);

    // Add to process queue
    let _id = r.add_process(rt);
    assert_eq!(r.active_process_count(), 1);

    // Run to completion
    r.reduce_all_processes().unwrap();
    assert_eq!(r.active_process_count(), 0);
    assert_eq!(r.completed_process_count(), 1);

    // Check result
    let code = r.tree.child(rt, 1);
    assert_eq!(*r.tree.surface(code), Surface::Integer(30));
}

#[test]
fn test_receptor_process_queue_with_instances() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Store an instance directly
    let stored = r.tree.new_root(TEST_SYMBOL);
    *r.tree.surface_mut(stored) = Surface::Integer(42);
    r.new_instance(TEST_SYMBOL, stored);

    // Create a run tree: (RUN_TREE (GET (WHICH_XADDR ...)) (PARAMS))
    let rt = r.tree.new_root(RUN_TREE);
    let code = r.tree.new_child(rt, GET);
    let xaddr_node = r.tree.new_child(code, WHICH_XADDR);
    r.tree.new_symbol(xaddr_node, NEW_TYPE, TEST_SYMBOL);
    r.tree.new_int(xaddr_node, TEST_INT_SYMBOL, 1);
    r.tree.new_child(rt, PARAMS);

    r.add_process(rt);
    r.reduce_all_processes().unwrap();

    // Should have retrieved the instance
    let result = r.tree.child(rt, 1);
    assert_eq!(*r.tree.surface(result), Surface::Integer(42));
}

// === Edge Receptor / Stream tests ===

#[test]
fn test_receptor_add_stream() {
    let mut r = Receptor::new(TEST_RECEPTOR);
    assert_eq!(r.stream_count(), 0);

    let stream = crate::stream::Stream::new_memory(b"hello\nworld\n");
    let idx = r.add_stream(stream);
    assert_eq!(idx, 0);
    assert_eq!(r.stream_count(), 1);

    // Can access the stream
    assert!(r.stream(0).unwrap().alive());

    // Add another
    let stream2 = crate::stream::Stream::new_memory(b"test\n");
    let idx2 = r.add_stream(stream2);
    assert_eq!(idx2, 1);
    assert_eq!(r.stream_count(), 2);
}

#[test]
fn test_receptor_stream_read_write() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add a writable memory stream
    let stream = crate::stream::Stream::new_memory(b"");
    let idx = r.add_stream(stream);

    // Write through the stream
    r.stream_mut(idx).unwrap().write(b"test data").unwrap();
    assert_eq!(r.stream(idx).unwrap().get_buffer(), b"test data");

    // Add a readable stream
    let reader = crate::stream::Stream::new_memory(b"line1\nline2\n");
    let ridx = r.add_stream(reader);

    let line = r.stream_mut(ridx).unwrap().read_line().unwrap();
    assert_eq!(line, b"line1");
}

// === TIMEOUT_AT end condition tests ===

// Maps to evaluateEndCondition tests (receptor_spec.h)
#[test]
fn test_evaluate_end_condition_count() {
    let mut tree = Tree::new();
    let ec = tree.new_root(END_CONDITIONS);
    tree.new_int(ec, REPETITIONS, 3);

    // Fire 1: count 3 → allow=true, cleanup=false
    let r1 = evaluate_end_condition(&mut tree, ec);
    assert!(r1.allow);
    assert!(!r1.cleanup);

    // Fire 2: count 2
    let r2 = evaluate_end_condition(&mut tree, ec);
    assert!(r2.allow);
    assert!(!r2.cleanup);

    // Fire 3: count 1 → allow=true, cleanup=true (last)
    let r3 = evaluate_end_condition(&mut tree, ec);
    assert!(r3.allow);
    assert!(r3.cleanup);

    // Fire 4: count 0 → allow=false, cleanup=true (expired)
    let r4 = evaluate_end_condition(&mut tree, ec);
    assert!(!r4.allow);
    assert!(r4.cleanup);
}

#[test]
fn test_evaluate_end_condition_unlimited() {
    let mut tree = Tree::new();
    let ec = tree.new_root(END_CONDITIONS);
    tree.new_child(ec, UNLIMITED);

    let r = evaluate_end_condition(&mut tree, ec);
    assert!(r.allow);
    assert!(!r.cleanup);
}

#[test]
fn test_evaluate_end_condition_timeout_future() {
    let mut tree = Tree::new();
    let ec = tree.new_root(END_CONDITIONS);
    let timeout = tree.new_child(ec, TIMEOUT_AT);
    let today_node = tree.new_child(timeout, TODAY);
    tree.new_int(today_node, YEAR, 2099);
    tree.new_int(today_node, MONTH, 12);
    tree.new_int(today_node, DAY, 31);
    let now_node = tree.new_child(timeout, NOW);
    tree.new_int(now_node, HOUR, 23);
    tree.new_int(now_node, MINUTE, 59);
    tree.new_int(now_node, SECOND, 59);

    let r = evaluate_end_condition(&mut tree, ec);
    assert!(r.allow);     // future time → still valid
    assert!(!r.cleanup);
}

#[test]
fn test_evaluate_end_condition_timeout_past() {
    let mut tree = Tree::new();
    let ec = tree.new_root(END_CONDITIONS);
    let timeout = tree.new_child(ec, TIMEOUT_AT);
    let today_node = tree.new_child(timeout, TODAY);
    tree.new_int(today_node, YEAR, 2020);
    tree.new_int(today_node, MONTH, 1);
    tree.new_int(today_node, DAY, 1);
    let now_node = tree.new_child(timeout, NOW);
    tree.new_int(now_node, HOUR, 0);
    tree.new_int(now_node, MINUTE, 0);
    tree.new_int(now_node, SECOND, 0);

    let r = evaluate_end_condition(&mut tree, ec);
    assert!(!r.allow);    // past time → expired
    assert!(r.cleanup);
}

// === Multi-aspect tests ===

// Maps to testReceptorFlux (receptor_spec.h)
#[test]
fn test_receptor_multi_aspect() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Default aspect is always present
    assert_eq!(r.aspect_count(), 1);

    // Add a custom aspect (using a test symbol as the aspect identifier)
    let custom_aspect_sym = SemanticID {
        context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 200,
    };
    let custom = r.add_aspect(custom_aspect_sym);
    assert_eq!(r.aspect_count(), 2);

    // The custom aspect should have EXPECTATIONS and SIGNALS children
    assert_eq!(r.tree.children(custom), 2);
    let expectations = r.tree.child(custom, 1);
    let signals = r.tree.child(custom, 2);
    assert!(semeq(r.tree.symbol(expectations), EXPECTATIONS));
    assert!(semeq(r.tree.symbol(signals), SIGNALS));

    // Can retrieve aspects by index
    assert_eq!(r.aspect(1), Some(r.default_aspect()));
    assert_eq!(r.aspect(2), Some(custom));
    assert_eq!(r.aspect(3), None);
}

#[test]
fn test_receptor_add_expectation_with_timeout() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);

    r.add_expectation_with_timeout(TEST_SYMBOL, pattern, action,
        2099, 12, 31, 23, 59, 59);
    assert_eq!(r.expectation_count(), 1);

    // Verify TIMEOUT_AT is in the END_CONDITIONS
    let expect = r.tree.child(r.expectations(), 1);
    let end_cond = r.tree.find_by_symbol(expect, END_CONDITIONS).unwrap();
    let timeout = r.tree.find_by_symbol(end_cond, TIMEOUT_AT);
    assert!(timeout.is_some());
}

#[test]
fn test_days_to_ymd() {
    use super::edge::days_to_ymd;
    // Jan 1, 1970
    assert_eq!(days_to_ymd(0), (1970, 1, 1));
    // Feb 23, 2026 (we know this date)
    // Days from epoch to 2026-02-23
    // 56 years, accounting for leap years...
    // Just test a few known values
    assert_eq!(days_to_ymd(365), (1971, 1, 1));
    assert_eq!(days_to_ymd(366), (1971, 1, 2));
    // 2000-01-01 = day 10957
    assert_eq!(days_to_ymd(10957), (2000, 1, 1));
}

/// Signal with CONVERSATION_IDENT in HEAD creates a conversation.
///
/// Maps from receptor.c:976-982 conversation context detection.
#[test]
fn test_process_signals_conversation_context() {
    let mut r = Receptor::new(TEST_RECEPTOR);
    assert_eq!(r.conversation_count(), 0);

    // Build a signal with CONVERSATION_IDENT in HEAD
    let conv_uuid = SignalUuid::new();
    let signal = {
        let from = TEST_RECEPTOR;
        let to = TEST_RECEPTOR;
        let aspect = DEFAULT_ASPECT;
        let carrier = TEST_SYMBOL;

        // Build signal manually with conversation ident
        let sig = r.tree.new_root(SIGNAL);
        let envelope = r.tree.new_child(sig, ENVELOPE);
        r.tree.new_int(envelope, SIGNAL_UUID, SignalUuid::new().0 as i32);
        let message = r.tree.new_child(sig, MESSAGE);
        let head = r.tree.new_child(message, HEAD);
        r.tree.new_symbol(head, FROM_ADDRESS, from);
        r.tree.new_symbol(head, TO_ADDRESS, to);
        r.tree.new_symbol(head, ASPECT_IDENT, aspect);
        r.tree.new_symbol(head, CARRIER, carrier);
        // Add CONVERSATION_IDENT with UUID
        let ci = r.tree.new_child(head, CONVERSATION_IDENT);
        r.tree.new_int(ci, CONVERSATION_UUID, conv_uuid.0 as i32);
        let body = r.tree.new_child(message, BODY);
        r.tree.new_int(body, TEST_INT_SYMBOL, 42);
        sig
    };

    // Add signal to receptor's signals list
    let signals_node = r.signals();
    r.tree.reparent(signal, signals_node);

    // Process signals — should detect conversation context
    let _results = r.process_signals();

    // Verify conversation was created
    assert_eq!(r.conversation_count(), 1);
    assert!(r.find_conversation(conv_uuid).is_some());
}

/// Signal without CONVERSATION_IDENT does NOT create a conversation.
#[test]
fn test_process_signals_no_conversation_context() {
    let mut r = Receptor::new(TEST_RECEPTOR);
    assert_eq!(r.conversation_count(), 0);

    // Build a normal signal without conversation ident
    let signal = Receptor::make_signal(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_INT_SYMBOL,
        Surface::Integer(42),
    );

    let signals_node = r.signals();
    r.tree.reparent(signal, signals_node);

    let _results = r.process_signals();

    // No conversation should be created
    assert_eq!(r.conversation_count(), 0);
}

/// Verify add_reader builds the expected ITERATE→SAY→STREAM_READ tree.
///
/// Maps from `_r_addReader` (receptor.c:1114).
#[test]
fn test_edge_receptor_add_reader() {
    let mut r = make_stream_edge_receptor();
    let stream = crate::stream::Stream::new_memory(b"");
    let stream_idx = r.add_stream(stream) + 1; // 1-based

    let to = SemanticID::new(0, 0, 1);      // dummy target address
    let aspect = DEFAULT_ASPECT;
    let carrier = LINE;                       // carrier for text lines

    let _ctx_id = r.add_reader(stream_idx, to, aspect, carrier, LINE, false);

    // Process queue should have one active context
    assert_eq!(r.process_queue.active_count(), 1);

    // Verify the run tree structure: RUN_TREE → ITERATE → PARAMS, STREAM_ALIVE, SAY
    let ctx = r.process_queue.context(0);
    let rt = ctx.run_tree;
    let iterate = r.tree.child(rt, 1);
    assert!(semeq(r.tree.symbol(iterate), ITERATE));

    // ITERATE children: PARAMS, STREAM_ALIVE, SAY
    assert_eq!(r.tree.children(iterate), 3);
    assert!(semeq(r.tree.symbol(r.tree.child(iterate, 1)), PARAMS));
    assert!(semeq(r.tree.symbol(r.tree.child(iterate, 2)), STREAM_ALIVE));
    assert!(semeq(r.tree.symbol(r.tree.child(iterate, 3)), SAY));

    // SAY should have TO_ADDRESS, ASPECT_IDENT, CARRIER, STREAM_READ
    let say = r.tree.child(iterate, 3);
    assert_eq!(r.tree.children(say), 4);
    assert!(semeq(r.tree.symbol(r.tree.child(say, 4)), STREAM_READ));
}

/// Verify add_reader with conversation=true wraps in CONVERSE/SCOPE.
#[test]
fn test_edge_receptor_add_reader_conversation() {
    let mut r = make_stream_edge_receptor();
    let stream = crate::stream::Stream::new_memory(b"");
    let stream_idx = r.add_stream(stream) + 1;

    let to = SemanticID::new(0, 0, 1);
    r.add_reader(stream_idx, to, DEFAULT_ASPECT, LINE, LINE, true);

    let ctx = r.process_queue.context(0);
    let rt = ctx.run_tree;
    let conv = r.tree.child(rt, 1);
    assert!(semeq(r.tree.symbol(conv), CONVERSE));
    let scope = r.tree.child(conv, 1);
    assert!(semeq(r.tree.symbol(scope), SCOPE));
    let iterate = r.tree.child(scope, 1);
    assert!(semeq(r.tree.symbol(iterate), ITERATE));
}

/// Verify add_writer installs an expectation with SEMTREX_SYMBOL_ANY pattern.
///
/// Maps from `_r_addWriter` (receptor.c:1149).
#[test]
fn test_edge_receptor_add_writer() {
    let mut r = make_stream_edge_receptor();
    let stream = crate::stream::Stream::new_memory(b"");
    let stream_idx = r.add_stream(stream) + 1;

    let initial_expectations = r.expectation_count();
    r.add_writer(stream_idx, DEFAULT_ASPECT, LINE);

    assert_eq!(r.expectation_count(), initial_expectations + 1);

    // Verify expectation structure: EXPECTATION → CARRIER + PATTERN + ACTION
    let expectations = r.expectations();
    let exp = r.tree.child(expectations, initial_expectations + 1);
    assert!(semeq(r.tree.symbol(exp), EXPECTATION));

    // CARRIER should be LINE
    let carrier_node = r.tree.child(exp, 1);
    assert!(semeq(r.tree.symbol(carrier_node), CARRIER));

    // PATTERN should contain SEMTREX_SYMBOL_ANY
    let pattern = r.tree.child(exp, 2);
    assert!(semeq(r.tree.symbol(pattern), PATTERN));
    let any = r.tree.child(pattern, 1);
    assert!(semeq(r.tree.symbol(any), SEMTREX_SYMBOL_ANY));

    // ACTION should contain STREAM_WRITE
    let action = r.tree.child(exp, 3);
    assert!(semeq(r.tree.symbol(action), ACTION));
    let write = r.tree.child(action, 1);
    assert!(semeq(r.tree.symbol(write), STREAM_WRITE));
}

// === GAP 1.5: Response carrier validation should check HEAD CARRIER, not body symbol ===
//
// C (receptor.c:772-776): Compares the CARRIER field from signal's HEAD
// against the expected carrier from pending response.
//
// Rust: Compares the body content's symbol against expected carrier.
// This means if body symbol != HEAD carrier, wrong results occur.
#[test]
fn test_response_carrier_checks_head_carrier() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    let req_uuid = SignalUuid::new();
    let expected_carrier = TEST_SYMBOL;

    r.register_pending_response_with_count(
        req_uuid,
        expected_carrier,
        WakeupRef { process_id: 1, code_path: vec![] },
        Some(1),
        None,
    );

    // Create a response where HEAD carrier = TEST_SYMBOL but body symbol differs
    let body_sym = SemanticID::new(99, ceptr_tree::semantic::SEM_TYPE_SYMBOL, 77);
    let response = Receptor::make_signal_full(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        body_sym,               // body uses different symbol
        Surface::Integer(42),
        SignalUuid::new(),
        Some(req_uuid),         // response to our request
        DEFAULT_ASPECT,
        expected_carrier,       // HEAD carrier matches expected
    );
    r.deliver(response);

    let delivered = r.tree.child(r.signals(), 1);
    let result = r.deliver_response(delivered);

    // C would accept this because HEAD carrier matches expected_carrier.
    // Current Rust rejects it because body_sym != expected_carrier.
    assert!(result.is_some(),
        "Response should be accepted when HEAD CARRIER matches expected carrier, \
         even if body symbol differs");
}

// === GAP 1.8: end_conversation() should clean expectations on ALL aspects ===
//
// C (receptor.c:885-915): _cleaner() walks ALL aspects in r->flux.
// Rust: Only cleans DEFAULT_ASPECT expectations.
#[test]
fn test_end_conversation_cleans_all_aspects() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Start a conversation
    let conv_id = r.add_conversation(None, Some(WakeupRef { process_id: 1, code_path: vec![] }));

    // Add expectation on DEFAULT_ASPECT scoped to this conversation
    let pattern1 = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern1, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action1 = r.tree.new_root(ACTION);
    r.add_expectation(TEST_SYMBOL, pattern1, action1);

    // Tag the expectation with conversation ID
    let exp1 = r.tree.child(r.expectations(), 1);
    let ci1 = r.tree.new_child(exp1, CONVERSATION_IDENT);
    r.tree.new_int(ci1, CONVERSATION_UUID, conv_id.0 as i32);

    // Add a custom aspect with its own expectation scoped to the conversation
    let custom_aspect_sym = SemanticID::new(99, ceptr_tree::semantic::SEM_TYPE_SYMBOL, 200);
    let custom_aspect = r.add_aspect(custom_aspect_sym);
    let custom_expectations = r.tree.child(custom_aspect, 1); // EXPECTATIONS

    let pattern2 = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern2, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action2 = r.tree.new_root(ACTION);

    let exp2 = r.tree.new_child(custom_expectations, EXPECTATION);
    r.tree.new_symbol(exp2, CARRIER, TEST_SYMBOL);
    r.tree.reparent(pattern2, exp2);
    r.tree.reparent(action2, exp2);
    let ci2 = r.tree.new_child(exp2, CONVERSATION_IDENT);
    r.tree.new_int(ci2, CONVERSATION_UUID, conv_id.0 as i32);

    // Verify both aspects have expectations
    assert_eq!(r.tree.children(r.expectations()), 1, "default aspect should have 1 expectation");
    assert_eq!(r.tree.children(custom_expectations), 1, "custom aspect should have 1 expectation");

    // End the conversation — should clean expectations on BOTH aspects
    r.end_conversation(conv_id);

    assert_eq!(r.tree.children(r.expectations()), 0,
        "default aspect expectations should be cleaned");
    assert_eq!(r.tree.children(custom_expectations), 0,
        "GAP 1.8: custom aspect expectations should also be cleaned on conversation end");
}

// === GAP 1.3: WAKEUP_REFERENCE should force cleanup and fill params ===
//
// C (receptor.c:708-714): When action is WAKEUP_REFERENCE, C:
// 1. Forces cleanup = true (removes expectation after wakeup)
// 2. Fills params from match results
//
// Rust: Does NOT force expectation cleanup after wakeup.
#[test]
fn test_wakeup_reference_forces_cleanup() {
    let mut r = Receptor::new(TEST_RECEPTOR);

    // Add expectation with WAKEUP_REFERENCE action
    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);

    let action = r.tree.new_root(WAKEUP_REFERENCE);
    r.tree.new_int(action, PROCESS_IDENT, 1); // process_id = 1

    r.add_expectation(TEST_SYMBOL, pattern, action);
    assert_eq!(r.expectation_count(), 1);

    // Deliver a matching signal
    let sig = Receptor::make_signal(
        &mut r.tree,
        TEST_RECEPTOR,
        TEST_RECEPTOR,
        TEST_SYMBOL,
        Surface::None,
    );
    r.deliver(sig);

    let results = r.process_signals();
    assert_eq!(results.len(), 1);
    match &results[0] {
        SignalResult::Wakeup(_, _) => {}
        other => panic!("expected Wakeup, got {:?}", other),
    }

    // C forces cleanup=true for WAKEUP_REFERENCE — expectation should be removed
    assert_eq!(r.expectation_count(), 0,
        "GAP 1.3: WAKEUP_REFERENCE should force expectation cleanup after wakeup");
}

// ========================
// GAP 2.9: add_expectation() should always include PARAMS and END_CONDITIONS
// ========================
#[test]
fn test_add_expectation_creates_full_structure() {
    // C (receptor.c): __r_build_expectation() always creates at least 5 children:
    // (EXPECTATION (CARRIER) (pattern) (action) (PARAMS) (END_CONDITIONS))
    let mut r = Receptor::new(TEST_RECEPTOR);

    let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
    r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
    let action = r.tree.new_root(ACTION);

    r.add_expectation(TEST_SYMBOL, pattern, action);

    let exp = r.tree.child(r.expectations(), 1);
    let num_children = r.tree.children(exp);

    // After fix: should have at least 5 children (CARRIER, pattern, action, PARAMS, END_CONDITIONS)
    assert!(num_children >= 5,
        "GAP 2.9: add_expectation should create 5 children \
         (CARRIER, pattern, action, PARAMS, END_CONDITIONS), got {}", num_children);

    // Verify PARAMS at position 4
    let params = r.tree.child(exp, 4);
    assert!(semeq(r.tree.symbol(params), PARAMS),
        "Child 4 should be PARAMS, got {:?}", r.tree.symbol(params));

    // Verify END_CONDITIONS at position 5
    let end_cond = r.tree.child(exp, 5);
    assert!(semeq(r.tree.symbol(end_cond), END_CONDITIONS),
        "Child 5 should be END_CONDITIONS, got {:?}", r.tree.symbol(end_cond));
}

// ========================
// GAP 2.10: make_signal_full() should accept CONVERSATION_IDENT
// ========================
#[test]
fn test_make_signal_full_with_conversation_ident() {
    // C: __r_make_signal() accepts CONVERSATION_IDENT, adds it to HEAD.
    let mut t = ceptr_tree::Tree::new();
    let uuid = SignalUuid::new();
    let conv_id = SignalUuid::new();

    let signal = Receptor::make_signal_full_with_options(
        &mut t,
        SemanticID::new(0, 0, 1), // from
        SemanticID::new(0, 0, 2), // to
        TEST_SYMBOL,
        Surface::Integer(42),
        uuid,
        None,                      // in_response_to
        DEFAULT_ASPECT,
        TEST_SYMBOL,               // carrier
        Some(conv_id),             // conversation_id
        None,                      // end_conditions
    );

    // HEAD should contain CONVERSATION_IDENT
    let message = t.child(signal, 2);
    let head = t.child(message, 1);
    let head_children = t.children(head);

    let mut found = false;
    for i in 1..=head_children {
        if semeq(t.symbol(t.child(head, i)), CONVERSATION_IDENT) {
            found = true;
            break;
        }
    }
    assert!(found,
        "GAP 2.10: make_signal_full_with_options should include CONVERSATION_IDENT \
         in HEAD when conversation_id is provided");
}

// ========================
// GAP 2.16: SELF_RECEPTOR_ADDR resolution in deliver_signals
// ========================
#[test]
fn test_self_receptor_addr_resolution() {
    // C (vmhost.c:235-268): Resolves address -1 (SELF_RECEPTOR_ADDR)
    // to the sender's own address.
    use crate::vmhost::VMHost;

    let mut vm = VMHost::new();
    let r_sym = SemanticID::new(0, 0, 42);
    let idx = vm.new_receptor(r_sym);

    // Create a signal from the receptor to SELF_RECEPTOR_ADDR
    let self_addr = crate::vmhost::SELF_RECEPTOR_ADDR;
    let r = &mut vm.receptors[idx];
    let signal = Receptor::make_signal_full(
        &mut r.tree,
        r_sym,          // from: self
        self_addr,      // to: SELF_RECEPTOR_ADDR (-1 equivalent)
        TEST_SYMBOL,
        Surface::Integer(99),
        SignalUuid::new(),
        None,
        DEFAULT_ASPECT,
        TEST_SYMBOL,
    );
    r.tree.reparent(signal, r.pending_signals());

    // deliver_signals should resolve self_addr to sender's address
    let delivered = vm.deliver_signals();
    assert_eq!(delivered, 1,
        "GAP 2.16: deliver_signals should resolve SELF_RECEPTOR_ADDR to sender's address");
}
