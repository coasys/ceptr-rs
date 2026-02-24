use ceptr_tree::{NodeId, SemanticID, Surface};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::{semeq, NULL_SYMBOL};
use tracing::{debug, trace};
use crate::{fmt_sym, dump};

use super::{Receptor, SignalResult, SignalUuid, WakeupRef};
use super::edge::evaluate_end_condition;

impl Receptor {
    /// Add an expectation (pattern-action pair) to the default aspect.
    ///
    /// An expectation fires when a signal matching the `carrier` symbol
    /// arrives and the `pattern` (a semtrex tree) matches the signal body.
    /// The `action` tree is then executed.
    ///
    /// Both `pattern` and `action` must be detached roots in this receptor's
    /// tree; they will be reparented under the new EXPECTATION node.
    ///
    /// Maps from `_r_add_expectation` (receptor.c:164).
    pub fn add_expectation(
        &mut self,
        carrier: SemanticID,
        pattern: NodeId,
        action: NodeId,
    ) {
        let expect = self.tree.new_child(self.expectations(), EXPECTATION);
        self.tree.new_symbol(expect, CARRIER, carrier);   // child 1
        self.tree.reparent(pattern, expect);                // child 2
        self.tree.reparent(action, expect);                 // child 3
        self.tree.new_child(expect, PARAMS);                // child 4
        self.tree.new_child(expect, END_CONDITIONS);        // child 5
    }

    /// Get the number of pending signals
    pub fn signal_count(&self) -> usize {
        self.tree.children(self.signals())
    }

    /// Get the number of expectations
    pub fn expectation_count(&self) -> usize {
        self.tree.children(self.expectations())
    }

    /// Remove an expectation by 1-based index.
    ///
    /// Detaches and frees the expectation node and its children.
    ///
    /// Maps from `_r_remove_expectation` (receptor.c).
    pub fn remove_expectation(&mut self, idx: usize) {
        let expectations = self.expectations();
        if idx >= 1 && idx <= self.tree.children(expectations) {
            let node = self.tree.detach(expectations, idx);
            self.tree.free(node);
        }
    }

    /// Remove an expectation and clean up any pending responses that were
    /// associated with it.
    ///
    /// When an expectation is removed, blocked processes that were waiting
    /// on matching signals through this expectation may become stale.
    /// This method removes the expectation and any pending responses whose
    /// carrier matches the removed expectation's carrier, preventing stale
    /// wakeup references from lingering.
    ///
    /// Maps from C receptor.c:174 @todo ("if there are any processes
    /// blocked on this expectation they should actually get cleaned up").
    pub fn remove_expectation_with_cleanup(&mut self, idx: usize) {
        let expectations = self.expectations();
        if idx >= 1 && idx <= self.tree.children(expectations) {
            let node = self.tree.child(expectations, idx);
            // Get the carrier before removing
            let carrier = if self.tree.children(node) >= 1
                && semeq(self.tree.symbol(self.tree.child(node, 1)), CARRIER)
            {
                Some(self.tree.surface(self.tree.child(node, 1)).as_symbol())
            } else {
                None
            };
            // Remove the expectation
            let detached = self.tree.detach(expectations, idx);
            self.tree.free(detached);
            // Clean up pending responses with matching carrier
            if let Some(carrier_sym) = carrier {
                self.pending_responses.retain(|pr| !semeq(pr.carrier, carrier_sym));
            }
        }
    }

    /// Add an expectation with end conditions.
    ///
    /// Add an expectation with all optional parameters.
    ///
    /// Maps from C: `__r_build_expectation(carrier, pattern, action, with, until, using, cid)`
    /// (receptor.c:133-150).
    ///
    /// - `params`: optional PARAMS node (child 4). If None, creates empty PARAMS.
    /// - `end_conditions`: optional END_CONDITIONS node (child 5). If None, creates empty.
    /// - `sem_map`: optional SEMANTIC_MAP node (child 6). If Some, attached after end_conditions.
    /// - `conversation_id`: optional CONVERSATION_IDENT node (child 7).
    pub fn add_expectation_full(
        &mut self,
        carrier: SemanticID,
        pattern: NodeId,
        action: NodeId,
        params: Option<NodeId>,
        end_conditions: Option<NodeId>,
        sem_map: Option<NodeId>,
        conversation_id: Option<NodeId>,
    ) {
        let expect = self.tree.new_child(self.expectations(), EXPECTATION);
        self.tree.new_symbol(expect, CARRIER, carrier);   // child 1
        self.tree.reparent(pattern, expect);                // child 2
        self.tree.reparent(action, expect);                 // child 3

        // child 4: PARAMS
        if let Some(p) = params {
            self.tree.reparent(p, expect);
        } else {
            self.tree.new_child(expect, PARAMS);
        }

        // child 5: END_CONDITIONS
        if let Some(ec) = end_conditions {
            self.tree.reparent(ec, expect);
        } else {
            self.tree.new_child(expect, END_CONDITIONS);
        }

        // child 6: SEMANTIC_MAP (optional)
        if let Some(sm) = sem_map {
            self.tree.reparent(sm, expect);
        }

        // child 7: CONVERSATION_IDENT (optional)
        if let Some(cid) = conversation_id {
            self.tree.reparent(cid, expect);
        }
    }

    /// `end_condition` specifies when the expectation expires:
    /// - `None` → unlimited (stays until explicitly removed)
    /// - `Some(n)` → fires at most `n` times, then auto-removes
    ///
    /// Maps from `_r_add_expectation` with END_CONDITIONS (receptor.c).
    pub fn add_expectation_with_end(
        &mut self,
        carrier: SemanticID,
        pattern: NodeId,
        action: NodeId,
        max_fires: Option<u32>,
    ) {
        let expect = self.tree.new_child(self.expectations(), EXPECTATION);
        self.tree.new_symbol(expect, CARRIER, carrier);
        self.tree.reparent(pattern, expect);
        self.tree.reparent(action, expect);

        // Add PARAMS placeholder
        self.tree.new_child(expect, PARAMS);

        // Add END_CONDITIONS
        let end = self.tree.new_child(expect, END_CONDITIONS);
        if let Some(count) = max_fires {
            self.tree.new_int(end, REPETITIONS, count as i32);
        }
    }

    /// Add an expectation with a TIMEOUT_AT end condition.
    ///
    /// The expectation will expire at the given UTC time. After that time,
    /// signals matching it will no longer trigger.
    ///
    /// Maps from `_r_add_expectation` with TIMEOUT_AT (receptor.c).
    pub fn add_expectation_with_timeout(
        &mut self,
        carrier: SemanticID,
        pattern: NodeId,
        action: NodeId,
        year: i32, month: i32, day: i32,
        hour: i32, minute: i32, second: i32,
    ) {
        let expect = self.tree.new_child(self.expectations(), EXPECTATION);
        self.tree.new_symbol(expect, CARRIER, carrier);
        self.tree.reparent(pattern, expect);
        self.tree.reparent(action, expect);
        self.tree.new_child(expect, PARAMS);

        let end = self.tree.new_child(expect, END_CONDITIONS);
        let timeout = self.tree.new_child(end, TIMEOUT_AT);
        let today_node = self.tree.new_child(timeout, TODAY);
        self.tree.new_int(today_node, YEAR, year);
        self.tree.new_int(today_node, MONTH, month);
        self.tree.new_int(today_node, DAY, day);
        let now_node = self.tree.new_child(timeout, NOW);
        self.tree.new_int(now_node, HOUR, hour);
        self.tree.new_int(now_node, MINUTE, minute);
        self.tree.new_int(now_node, SECOND, second);
    }

    // === Multi-aspect support ===

    /// Add an additional aspect to this receptor's flux.
    ///
    /// Creates a new aspect node under the FLUX with its own EXPECTATIONS
    /// and SIGNALS children. Returns the NodeId of the new aspect node.
    ///
    /// Maps from C: `__r_add_aspect` (receptor.c:47).
    pub fn add_aspect(&mut self, aspect_sym: SemanticID) -> NodeId {
        let a = self.tree.new_child(self.flux, aspect_sym);
        self.tree.new_child(a, EXPECTATIONS);
        self.tree.new_child(a, SIGNALS);
        a
    }

    /// Get an aspect by its 1-based index within the flux.
    ///
    /// Index 1 = DEFAULT_ASPECT (always present).
    pub fn aspect(&self, idx: usize) -> Option<NodeId> {
        if idx >= 1 && idx <= self.tree.children(self.flux) {
            Some(self.tree.child(self.flux, idx))
        } else {
            None
        }
    }

    /// Number of aspects in this receptor's flux.
    pub fn aspect_count(&self) -> usize {
        self.tree.children(self.flux)
    }

    /// Process all pending signals against registered expectations.
    ///
    /// For each signal in the SIGNALS queue, checks each expectation's
    /// carrier match and runs semtrex pattern matching on the signal body.
    /// When matched, extracts the action marker from the expectation.
    ///
    /// Maps from `__r_test_expectation` / `_r_deliver` loop in receptor.c.
    pub fn process_signals(&mut self) -> Vec<SignalResult> {
        let signals_node = self.signals();
        let expectations_node = self.expectations();
        let num_signals = self.tree.children(signals_node);
        let num_expectations = self.tree.children(expectations_node);

        if num_signals == 0 {
            return Vec::new();
        }

        debug!(target: "ceptr::signals", "process_signals: {} signals, {} expectations",
            num_signals, num_expectations);

        let mut results = Vec::new();
        let mut expectations_to_remove: Vec<usize> = Vec::new();

        for si in 1..=num_signals {
            let signal = self.tree.child(signals_node, si);

            // Signal structure: (SIGNAL (ENVELOPE ...) (MESSAGE (HEAD ...) (BODY (content))))
            let message = self.tree.child(signal, 2); // MESSAGE
            let head = self.tree.child(message, 1);   // HEAD
            let body = self.tree.child(message, 2);   // BODY

            // Extract signal carrier from HEAD child 4 (GAP 1.3)
            let signal_carrier = if self.tree.children(head) >= 4 {
                self.tree.surface(self.tree.child(head, 4)).as_symbol()
            } else {
                NULL_SYMBOL
            };

            // Parse optional HEAD items for conversation context.
            // HEAD structure: (HEAD (FROM_ADDRESS) (TO_ADDRESS) (ASPECT_IDENT) (CARRIER) ...optionals)
            // Optionals start at index 5.
            // Maps from receptor.c:963-982.
            let head_children = self.tree.children(head);
            let mut signal_conv_id: Option<SignalUuid> = None;
            for opt_idx in 5..=head_children {
                let opt = self.tree.child(head, opt_idx);
                let opt_sym = self.tree.symbol(opt);
                if semeq(opt_sym, CONVERSATION_IDENT) {
                    // Extract UUID from first child (CONVERSATION_UUID)
                    if self.tree.children(opt) > 0 {
                        let uuid_node = self.tree.child(opt, 1);
                        if let Surface::Integer(v) = self.tree.surface(uuid_node) {
                            let conv_uuid = SignalUuid(*v as u64);
                            signal_conv_id = Some(conv_uuid);
                            // Find or create conversation scope
                            self.add_conversation_with_id(conv_uuid, None);
                            debug!(target: "ceptr::signals",
                                "signal has CONVERSATION_IDENT: {}", conv_uuid.0);
                        }
                    }
                } else if semeq(opt_sym, IN_RESPONSE_TO_UUID) {
                    if let Surface::Integer(v) = self.tree.surface(opt) {
                        let resp_uuid = SignalUuid(*v as u64);
                        debug!(target: "ceptr::signals",
                            "signal is response to UUID: {}", resp_uuid.0);
                        // Response delivery is handled by deliver_response()
                        // which is called separately by the caller.
                    }
                }
            }

            // Body content is the first child of BODY
            let body_content = if self.tree.children(body) > 0 {
                self.tree.child(body, 1)
            } else {
                debug!(target: "ceptr::signals", "signal {} has empty body, skipping", si);
                results.push(SignalResult::Unmatched);
                continue;
            };

            let body_sym = self.tree.symbol(body_content);
            debug!(target: "ceptr::signals", "processing signal {}: body={}", si, fmt_sym(body_sym));
            trace!(target: "ceptr::signals", "  signal tree: {}", dump(&self.tree, signal));

            let mut matched = false;

            for ei in 1..=num_expectations {
                if expectations_to_remove.contains(&ei) { continue; }
                let expectation = self.tree.child(expectations_node, ei);

                // Expectation structure: (EXPECTATION (CARRIER:sym) (pattern) (action) [PARAMS] [END_CONDITIONS] [CONVERSATION_IDENT])
                let carrier_node = self.tree.child(expectation, 1); // CARRIER
                let carrier_sym = self.tree.surface(carrier_node).as_symbol();

                trace!(target: "ceptr::signals", "  testing expectation {}: carrier={}", ei, fmt_sym(carrier_sym));
                trace!(target: "ceptr::signals", "    expectation: {}", dump(&self.tree, expectation));

                // GAP 1.3: Validate carrier matches (unless expectation carrier is NULL_SYMBOL wildcard)
                if !semeq(carrier_sym, signal_carrier) && !semeq(carrier_sym, NULL_SYMBOL) {
                    trace!(target: "ceptr::signals", "  carrier mismatch: expected={}, signal={}",
                        fmt_sym(carrier_sym), fmt_sym(signal_carrier));
                    continue;
                }

                // GAP 1.4: Validate conversation ID matching
                let expect_conv_id = self.find_expectation_conversation_id(expectation);
                if let Some(exp_cid) = expect_conv_id {
                    match signal_conv_id {
                        Some(sig_cid) if sig_cid == exp_cid => {} // match OK
                        _ => {
                            trace!(target: "ceptr::signals", "  conversation ID mismatch");
                            continue;
                        }
                    }
                }

                // The pattern (semtrex) is the second child of the expectation
                let pattern = self.tree.child(expectation, 2);

                // Run semtrex match with results for parameter extraction (GAP 2.9)
                let match_result = ceptr_semtrex::t_matchr(
                    &self.tree, pattern,
                    &self.tree, body_content,
                );

                if let Some(ref _mr) = match_result {
                    // GAP 2.6: Evaluate end conditions before firing
                    let ec_node = self.tree.find_by_symbol(expectation, END_CONDITIONS);
                    if let Some(ec) = ec_node {
                        let ec_result = evaluate_end_condition(&mut self.tree, ec);
                        if !ec_result.allow {
                            trace!(target: "ceptr::signals", "  end condition prevents firing");
                            if ec_result.cleanup {
                                expectations_to_remove.push(ei);
                            }
                            continue;
                        }
                        if ec_result.cleanup {
                            expectations_to_remove.push(ei);
                        }
                    }

                    // Extract action (third child of expectation)
                    let action = self.tree.child(expectation, 3);
                    let action_sym = self.tree.symbol(action);

                    // Handle WAKEUP_REFERENCE action
                    if semeq(action_sym, WAKEUP_REFERENCE) {
                        debug!(target: "ceptr::signals", "  matched expectation {}: action=WAKEUP_REFERENCE", ei);
                        let process_id = if self.tree.children(action) >= 1 {
                            self.tree.surface(self.tree.child(action, 1)).as_int() as usize
                        } else {
                            0
                        };
                        // GAP 1.3-sub: Extract code_path from TREE_PATH child
                        let code_path: Vec<usize> = if self.tree.children(action) >= 2 {
                            let path_child = self.tree.child(action, 2);
                            if let Surface::TreePath(ref p) = self.tree.surface(path_child) {
                                p.iter().map(|&x| x as usize).collect()
                            } else {
                                vec![]
                            }
                        } else {
                            vec![]
                        };
                        let wakeup = WakeupRef { process_id, code_path };
                        results.push(SignalResult::Wakeup(wakeup, signal));
                        // C forces cleanup=true for WAKEUP_REFERENCE (receptor.c:714)
                        if !expectations_to_remove.contains(&ei) {
                            expectations_to_remove.push(ei);
                        }
                    } else if semeq(action_sym, RUN_TREE) {
                        debug!(target: "ceptr::signals", "  matched expectation {}: action=RUN_TREE", ei);
                        trace!(target: "ceptr::signals", "    run tree: {}", dump(&self.tree, action));
                        // Clone the run tree so it can be added to the process queue
                        let rt_clone = self.tree.clone_subtree(action);

                        // GAP 2.9: Fill params from match results
                        self.fill_run_tree_params(rt_clone, body_content, _mr);

                        // GAP 2.7: Extract SEMANTIC_MAP from expectation optionals
                        // C (receptor.c:722): sm = __t_find(expectation, SEMANTIC_MAP, ExpectationOptionalsIdx)
                        let sm_node = self.tree.find_by_symbol(expectation, SEMANTIC_MAP);
                        if let Some(sm) = sm_node {
                            let sm_clone = self.tree.clone_subtree(sm);
                            self.tree.reparent(sm_clone, rt_clone);
                        }

                        results.push(SignalResult::RunTree(rt_clone, signal));
                    } else {
                        let action_marker = self.tree.surface(action).as_symbol();
                        debug!(target: "ceptr::signals", "  matched expectation {}: action={}", ei, fmt_sym(action_marker));
                        results.push(SignalResult::BuiltinAction(action_marker));
                    }
                    matched = true;
                    break;
                } else {
                    trace!(target: "ceptr::signals", "  no match");
                }
            }

            if !matched {
                results.push(SignalResult::Unmatched);
            }
        }

        // GAP 2.6: Remove expired expectations (in reverse order to preserve indices)
        for &ei in expectations_to_remove.iter().rev() {
            self.remove_expectation(ei);
        }

        results
    }

    /// Find CONVERSATION_IDENT on an expectation, returning the UUID if present.
    pub(super) fn find_expectation_conversation_id(&self, expectation: NodeId) -> Option<SignalUuid> {
        let n = self.tree.children(expectation);
        for i in 1..=n {
            let child = self.tree.child(expectation, i);
            if semeq(self.tree.symbol(child), CONVERSATION_IDENT) {
                if self.tree.children(child) > 0 {
                    let uuid_node = self.tree.child(child, 1);
                    if let Surface::Integer(v) = self.tree.surface(uuid_node) {
                        return Some(SignalUuid(*v as u64));
                    }
                }
                // CONVERSATION_IDENT stored as surface integer directly
                if let Surface::Integer(v) = self.tree.surface(child) {
                    return Some(SignalUuid(*v as u64));
                }
            }
        }
        None
    }

    /// Fill SLOT nodes in a cloned run tree's PARAMS from match results (GAP 2.9).
    fn fill_run_tree_params(&mut self, rt: NodeId, body_content: NodeId, mr: &ceptr_semtrex::MatchResult) {
        // Find PARAMS in the run tree (child 2)
        if self.tree.children(rt) < 2 { return; }
        let params = self.tree.child(rt, 2);
        if !semeq(self.tree.symbol(params), PARAMS) { return; }

        // Build map entries from match groups
        let mut map_entries: Vec<(SemanticID, SemanticID, NodeId)> = Vec::new();
        self.collect_match_map_for_params(body_content, &mr.groups, &mut map_entries);

        // Fill SLOT nodes in params
        self.fill_slots_in_tree(params, &map_entries);
    }

    /// Collect match groups into semantic map entries.
    fn collect_match_map_for_params(
        &self,
        data_root: NodeId,
        groups: &[ceptr_semtrex::MatchGroup],
        entries: &mut Vec<(SemanticID, SemanticID, NodeId)>,
    ) {
        let null_sym = SemanticID::new(0, 0, 0);
        for group in groups {
            if !semeq(group.symbol, null_sym) {
                if let Some(matched_node) = ceptr_semtrex::get_matched_node(&self.tree, data_root, group) {
                    entries.push((USAGE, group.symbol, matched_node));
                }
            }
            self.collect_match_map_for_params(data_root, &group.children, entries);
        }
    }

    /// Fill SLOT nodes in a subtree with values from semantic map entries.
    fn fill_slots_in_tree(&mut self, node: NodeId, map: &[(SemanticID, SemanticID, NodeId)]) {
        let mut i = 1;
        while i <= self.tree.children(node) {
            let child = self.tree.child(node, i);
            if semeq(self.tree.symbol(child), SLOT) {
                if self.tree.children(child) >= 1 {
                    let ref_node = self.tree.child(child, 1);
                    let ref_type = self.tree.symbol(ref_node);
                    let ref_sym = self.tree.surface(ref_node).as_symbol();

                    if let Some((_, _, value_node)) = map.iter().find(|(rt, rs, _)| {
                        semeq(*rt, ref_type) && semeq(*rs, ref_sym)
                    }) {
                        let cloned = self.tree.clone_subtree(*value_node);
                        self.tree.replace(node, i, cloned);
                    }
                }
                i += 1;
            } else {
                self.fill_slots_in_tree(child, map);
                i += 1;
            }
        }
    }
}
