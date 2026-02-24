use ceptr_tree::{NodeId, SemanticID};
use ceptr_tree::semantic::{semeq, NULL_SYMBOL};

use super::{Receptor, Conversation, SignalUuid, WakeupRef, PendingResponse};

impl Receptor {
    // === Request/Response (Phase C4) ===

    /// Register a pending response for an outgoing request.
    ///
    /// Called when a process sends a REQUEST signal. Records the request's
    /// UUID so that when a response arrives with a matching
    /// `IN_RESPONSE_TO_UUID`, the blocked process can be woken up.
    ///
    /// Maps from `_r_request` (receptor.c:575).
    pub fn register_pending_response(
        &mut self,
        uuid: SignalUuid,
        carrier: SemanticID,
        wakeup: WakeupRef,
        end_conditions: Option<NodeId>,
        conversation_id: Option<SignalUuid>,
    ) {
        self.pending_responses.push(PendingResponse {
            uuid,
            carrier,
            wakeup,
            end_conditions,
            conversation_id,
        });
    }

    /// Convenience: register a pending response with a simple max-response count.
    ///
    /// Creates an END_CONDITIONS node with REPETITIONS if `max_responses` is Some.
    pub fn register_pending_response_with_count(
        &mut self,
        uuid: SignalUuid,
        carrier: SemanticID,
        wakeup: WakeupRef,
        max_responses: Option<u32>,
        conversation_id: Option<SignalUuid>,
    ) {
        use ceptr_tree::base_defs::*;
        let ec = max_responses.map(|count| {
            let ec_node = self.tree.new_root(END_CONDITIONS);
            self.tree.new_int(ec_node, REPETITIONS, count as i32);
            ec_node
        });
        self.register_pending_response(uuid, carrier, wakeup, ec, conversation_id);
    }

    /// Deliver a response signal by matching its IN_RESPONSE_TO_UUID
    /// against pending responses.
    ///
    /// Returns the [`WakeupRef`] if a matching pending response was found
    /// and the end conditions allow acceptance, along with the body content
    /// node. Returns `None` if no match or the response was rejected.
    ///
    /// Maps from `__r_deliver_response` (receptor.c:746).
    pub fn deliver_response(&mut self, signal: NodeId) -> Option<(WakeupRef, NodeId)> {
        let resp_uuid = Self::signal_response_to(&self.tree, signal)?;

        let pos = self.pending_responses.iter().position(|pr| pr.uuid == resp_uuid)?;

        // GAP 1.6: Sanitize response structure before extracting body.
        // C: receptor.c:778 calls __r_sanatize_response().
        if self.tree.children(signal) < 2 { return None; }
        let message = self.tree.child(signal, 2);
        if self.tree.children(message) < 2 { return None; }
        let body = self.tree.child(message, 2);
        if self.tree.children(body) < 1 { return None; }
        let body_content = self.tree.child(body, 1);

        // Validate response carrier matches expected carrier.
        // C: receptor.c:772-776 checks HEAD CARRIER field before waking process.
        let head = self.tree.child(message, 1);
        let signal_carrier = if self.tree.children(head) >= 4 {
            self.tree.surface(self.tree.child(head, 4)).as_symbol()
        } else {
            self.tree.symbol(body_content) // fallback to body symbol
        };
        let expected_carrier = self.pending_responses[pos].carrier;
        if !semeq(signal_carrier, expected_carrier) && !semeq(expected_carrier, NULL_SYMBOL) {
            return None;
        }

        // Check end conditions using evaluate_end_condition (GAP 2.11)
        let pr = &mut self.pending_responses[pos];
        let cleanup = if let Some(ec_node) = pr.end_conditions {
            let ec_result = super::edge::evaluate_end_condition(&mut self.tree, ec_node);
            if !ec_result.allow {
                // End conditions say don't accept — remove and reject
                self.pending_responses.remove(pos);
                return None;
            }
            ec_result.cleanup
        } else {
            false // no end conditions = unlimited
        };

        let wakeup = pr.wakeup.clone();

        if cleanup {
            self.pending_responses.remove(pos);
        }

        Some((wakeup, body_content))
    }

    /// Get the number of pending responses.
    pub fn pending_response_count(&self) -> usize {
        self.pending_responses.len()
    }

    // === Conversations (Phase C5) ===

    /// Start a new conversation scope.
    ///
    /// Returns the conversation's UUID. If `parent_id` is `Some`, this
    /// becomes a sub-conversation of the specified parent.
    ///
    /// Maps from `_r_add_conversation` (receptor.c:821).
    pub fn add_conversation(
        &mut self,
        parent_id: Option<SignalUuid>,
        wakeup: Option<WakeupRef>,
    ) -> SignalUuid {
        let id = SignalUuid::new();
        self.conversations.push(Conversation {
            id,
            parent_id,
            active: true,
            wakeup,
            end_conditions: None,
        });
        id
    }

    /// Add a conversation with an explicit UUID (e.g. from an incoming signal).
    ///
    /// If the conversation already exists, this is a no-op and returns the
    /// existing UUID.
    ///
    /// Maps from `_r_add_conversation` (receptor.c:821) when called with
    /// an external UUID from a signal's `CONVERSATION_IDENT`.
    pub fn add_conversation_with_id(
        &mut self,
        uuid: SignalUuid,
        parent_id: Option<SignalUuid>,
    ) -> SignalUuid {
        if self.find_conversation(uuid).is_some() {
            return uuid;
        }
        self.conversations.push(Conversation {
            id: uuid,
            parent_id,
            active: true,
            wakeup: None,
            end_conditions: None,
        });
        uuid
    }

    /// Find a conversation by its UUID.
    ///
    /// Maps from `_r_find_conversation` (receptor.c:843).
    pub fn find_conversation(&self, uuid: SignalUuid) -> Option<&Conversation> {
        self.conversations.iter().find(|c| c.id == uuid)
    }

    /// Find a mutable conversation by its UUID.
    pub fn find_conversation_mut(&mut self, uuid: SignalUuid) -> Option<&mut Conversation> {
        self.conversations.iter_mut().find(|c| c.id == uuid)
    }

    /// End a conversation, cleaning up associated pending responses
    /// and returning the wakeup reference (if any) for process resumption.
    ///
    /// Maps from `__r_cleanup_conversation` (receptor.c:918).
    pub fn end_conversation(&mut self, uuid: SignalUuid) -> Option<WakeupRef> {
        // Collect all descendant conversation IDs recursively
        let mut all_ids = vec![uuid];
        let mut idx = 0;
        while idx < all_ids.len() {
            let parent = all_ids[idx];
            for conv in &self.conversations {
                if conv.parent_id == Some(parent) && !all_ids.contains(&conv.id) {
                    all_ids.push(conv.id);
                }
            }
            idx += 1;
        }

        // Remove pending responses tied to any conversation in the chain
        self.pending_responses.retain(|pr| {
            pr.conversation_id.map_or(true, |cid| !all_ids.contains(&cid))
        });

        // Remove expectations scoped to any conversation in the chain
        // C: receptor.c:885-915 _cleaner() walks all aspects in r->flux.
        let num_aspects = self.tree.children(self.flux);
        for ai in 1..=num_aspects {
            let aspect = self.tree.child(self.flux, ai);
            let expectations = self.tree.child(aspect, 1);
            let num = self.tree.children(expectations);
            for i in (1..=num).rev() {
                let exp = self.tree.child(expectations, i);
                if let Some(cid) = self.find_expectation_conversation_id(exp) {
                    if all_ids.contains(&cid) {
                        let node = self.tree.detach(expectations, i);
                        self.tree.free(node);
                    }
                }
            }
        }

        // Find and remove the root conversation (to get its wakeup)
        let pos = self.conversations.iter().position(|c| c.id == uuid)?;
        let conv = self.conversations.remove(pos);

        // Remove all descendant conversations
        self.conversations.retain(|c| !all_ids.contains(&c.id));

        conv.wakeup
    }

    /// Get the number of active conversations.
    pub fn conversation_count(&self) -> usize {
        self.conversations.len()
    }

    /// Get sub-conversations of a given parent.
    pub fn sub_conversations(&self, parent_id: SignalUuid) -> Vec<&Conversation> {
        self.conversations.iter()
            .filter(|c| c.parent_id == Some(parent_id))
            .collect()
    }
}
