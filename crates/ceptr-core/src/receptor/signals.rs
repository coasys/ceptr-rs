use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;

use super::{Receptor, SignalUuid};

impl Receptor {
    /// Create a signal tree node with the standard structure.
    ///
    /// ```text
    /// (SIGNAL
    ///   (ENVELOPE (SIGNAL_UUID: uuid))
    ///   (MESSAGE
    ///     (HEAD (FROM_ADDRESS from) (TO_ADDRESS to))
    ///     (BODY (body_sym body_surface))))
    /// ```
    ///
    /// The signal is created as a root in the provided `tree` and must
    /// be delivered via [`Receptor::deliver`].
    ///
    /// Returns `(signal_node, uuid)` so the caller can track the signal.
    pub fn make_signal(
        tree: &mut Tree,
        from: SemanticID,
        to: SemanticID,
        body_sym: SemanticID,
        body_surface: Surface,
    ) -> NodeId {
        let uuid = SignalUuid::new();
        Self::make_signal_with_uuid(tree, from, to, body_sym, body_surface, uuid, None)
    }

    /// Create a signal with explicit UUID and optional response-to reference.
    ///
    /// Signal HEAD follows the C structure:
    /// `(HEAD (FROM_ADDRESS) (TO_ADDRESS) (ASPECT_IDENT) (CARRIER) ...)`
    /// where child 4 is CARRIER (referenced by `SIGNAL_REF:/2/1/4`).
    ///
    /// When `in_response_to` is `Some(uuid)`, adds an `IN_RESPONSE_TO_UUID`
    /// node in the HEAD, marking this as a response to a prior request.
    ///
    /// Maps from `__r_make_signal` (receptor.c:515).
    pub fn make_signal_with_uuid(
        tree: &mut Tree,
        from: SemanticID,
        to: SemanticID,
        body_sym: SemanticID,
        body_surface: Surface,
        uuid: SignalUuid,
        in_response_to: Option<SignalUuid>,
    ) -> NodeId {
        Self::make_signal_full(tree, from, to, body_sym, body_surface, uuid, in_response_to,
            DEFAULT_ASPECT, body_sym)
    }

    /// Create a signal with full C-compatible HEAD structure.
    ///
    /// HEAD layout: `(FROM_ADDRESS(1) TO_ADDRESS(2) ASPECT_IDENT(3) CARRIER(4) ...)`
    /// This matches C's signal structure so SIGNAL_REF paths work correctly.
    pub fn make_signal_full(
        tree: &mut Tree,
        from: SemanticID,
        to: SemanticID,
        body_sym: SemanticID,
        body_surface: Surface,
        uuid: SignalUuid,
        in_response_to: Option<SignalUuid>,
        aspect: SemanticID,
        carrier: SemanticID,
    ) -> NodeId {
        let signal = tree.new_root(SIGNAL);

        let envelope = tree.new_child(signal, ENVELOPE);
        let uuid_node = tree.new_child(envelope, SIGNAL_UUID);
        *tree.surface_mut(uuid_node) = Surface::Integer(uuid.0 as i32);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i32;
        tree.new_int(envelope, SIGNAL_TIMESTAMP, timestamp);

        let message = tree.new_child(signal, MESSAGE);
        let head = tree.new_child(message, HEAD);
        tree.new_symbol(head, FROM_ADDRESS, from);
        tree.new_symbol(head, TO_ADDRESS, to);
        tree.new_symbol(head, ASPECT_IDENT, aspect);
        tree.new_symbol(head, CARRIER, carrier);

        if let Some(resp_uuid) = in_response_to {
            let resp_node = tree.new_child(head, IN_RESPONSE_TO_UUID);
            *tree.surface_mut(resp_node) = Surface::Integer(resp_uuid.0 as i32);
        }

        let body = tree.new_child(message, BODY);
        let content = tree.new_child(body, body_sym);
        *tree.surface_mut(content) = body_surface;

        signal
    }

    /// Create a signal with full C-compatible HEAD structure, including optional
    /// CONVERSATION_IDENT.
    ///
    /// Maps from C: `__r_make_signal` (receptor.c:515-600) which accepts
    /// END_CONDITIONS and CONVERSATION_IDENT parameters.
    pub fn make_signal_full_with_options(
        tree: &mut Tree,
        from: SemanticID,
        to: SemanticID,
        body_sym: SemanticID,
        body_surface: Surface,
        uuid: SignalUuid,
        in_response_to: Option<SignalUuid>,
        aspect: SemanticID,
        carrier: SemanticID,
        conversation_id: Option<SignalUuid>,
        end_conditions: Option<NodeId>,
    ) -> NodeId {
        let signal = Self::make_signal_full(
            tree, from, to, body_sym, body_surface, uuid, in_response_to, aspect, carrier,
        );
        let message = tree.child(signal, 2);
        let head = tree.child(message, 1);
        if let Some(conv_id) = conversation_id {
            let cid_node = tree.new_child(head, CONVERSATION_IDENT);
            *tree.surface_mut(cid_node) = Surface::Integer(conv_id.0 as i32);
        }
        if let Some(ec) = end_conditions {
            tree.reparent(ec, head);
        }
        signal
    }

    /// Extract the UUID from a signal node.
    pub fn signal_uuid(tree: &Tree, signal: NodeId) -> SignalUuid {
        let envelope = tree.child(signal, 1);
        let uuid_node = tree.child(envelope, 1);
        SignalUuid(tree.surface(uuid_node).as_int() as u64)
    }

    /// Extract the timestamp (seconds since UNIX epoch) from a signal node.
    ///
    /// The timestamp is stored as the second child of the ENVELOPE node.
    pub fn signal_timestamp(tree: &Tree, signal: NodeId) -> i32 {
        let envelope = tree.child(signal, 1);
        let ts_node = tree.child(envelope, 2);
        tree.surface(ts_node).as_int()
    }

    /// Extract the IN_RESPONSE_TO_UUID from a signal, if present.
    pub fn signal_response_to(tree: &Tree, signal: NodeId) -> Option<SignalUuid> {
        let message = tree.child(signal, 2);
        let head = tree.child(message, 1);
        // IN_RESPONSE_TO_UUID is the 3rd child of HEAD (after FROM_ADDRESS, TO_ADDRESS)
        let num_children = tree.children(head);
        for i in 1..=num_children {
            let child = tree.child(head, i);
            if semeq(tree.symbol(child), IN_RESPONSE_TO_UUID) {
                return Some(SignalUuid(tree.surface(child).as_int() as u64));
            }
        }
        None
    }
}
