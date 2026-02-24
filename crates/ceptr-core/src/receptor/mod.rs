//! Receptors: the fundamental unit of computation in ceptr.
//!
//! A receptor is a coherence context that:
//! - Has a semantic identity ([`SemanticID`])
//! - Maintains its state as a tree (flux, expectations, signals)
//! - Receives and processes signals via aspects
//! - Defines expectations — pattern-action pairs that fire when a
//!   matching signal arrives
//!
//! ## Internal Tree Structure
//!
//! ```text
//! (RECEPTOR_INSTANCE
//!   (RECEPTOR_STATE
//!     (FLUX
//!       (DEFAULT_ASPECT
//!         (EXPECTATIONS)     ← pattern-action pairs
//!         (SIGNALS)))        ← delivered signal queue
//!     (PENDING_SIGNALS)
//!     (PENDING_RESPONSES)
//!     (CONVERSATIONS)))
//! ```
//!
//! The [`Instances`] store provides CRUD operations for receptor-owned
//! data objects, addressed by 1-based index (Xaddr).
//!
//! Maps from C: `receptor.c`, `receptor.h`.

mod signals;
mod expectations;
mod instances;
mod conversations;
mod edge;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use ceptr_tree::{NodeId, SemanticID, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::SemTable;

pub use instances::Instances;
pub use edge::{make_stream_edge_receptor, evaluate_end_condition, EndConditionResult};

/// A simple monotonic UUID for signal correlation.
///
/// Each signal gets a unique ID so that responses can be matched back
/// to their originating requests. Uses an atomic counter for
/// thread-safe generation.
///
/// Maps from C: `UUIDt` (ceptr_types.h:255).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalUuid(pub u64);

static NEXT_UUID: AtomicU64 = AtomicU64::new(1);

impl SignalUuid {
    /// Generate a new unique signal UUID.
    pub fn new() -> Self {
        SignalUuid(NEXT_UUID.fetch_add(1, Ordering::Relaxed))
    }
}

/// Wakeup reference: identifies a blocked process and its code point.
///
/// When a process blocks (e.g., on REQUEST or LISTEN), this struct
/// records which process to resume and where in the run tree to
/// inject the result.
///
/// Maps from C: `WAKEUP_REFERENCE` tree (process.c:1931).
#[derive(Debug, Clone)]
pub struct WakeupRef {
    /// The process context ID to resume.
    pub process_id: usize,
    /// The code path (tree path) where the result should be injected.
    pub code_path: Vec<usize>,
}

/// A pending response entry: tracks an outstanding request.
///
/// Created by [`Receptor::register_pending_response`] when a process sends a
/// REQUEST signal. The `uuid` is matched against incoming response
/// signals' `IN_RESPONSE_TO_UUID` field.
///
/// Maps from C: `PENDING_RESPONSE` tree (receptor.c:575).
#[derive(Debug)]
pub struct PendingResponse {
    /// UUID of the original request signal.
    pub uuid: SignalUuid,
    /// Expected response carrier symbol.
    pub carrier: SemanticID,
    /// Wakeup info for resuming the blocked process.
    pub wakeup: WakeupRef,
    /// END_CONDITIONS tree node (stored as root in receptor tree).
    /// Evaluated via `evaluate_end_condition()` on each response.
    /// None = unlimited (no end conditions).
    ///
    /// Maps from C: PENDING_RESPONSE stores full END_CONDITIONS subtree.
    pub end_conditions: Option<NodeId>,
    /// Conversation ID this request belongs to (if any).
    pub conversation_id: Option<SignalUuid>,
}

/// A conversation scope for grouped interactions.
///
/// Conversations group related signals (requests and responses)
/// under a single identity. They support nesting (sub-conversations)
/// and optional blocking (a process can wait for a conversation to
/// complete).
///
/// Maps from C: `CONVERSATION` tree (receptor.c:821).
#[derive(Debug)]
pub struct Conversation {
    /// This conversation's unique ID.
    pub id: SignalUuid,
    /// Parent conversation ID (for nesting).
    pub parent_id: Option<SignalUuid>,
    /// Whether this conversation is still active.
    pub active: bool,
    /// Optional wakeup for a process blocking on this conversation.
    pub wakeup: Option<WakeupRef>,
    /// Optional end conditions (TIMEOUT_AT, COUNT/REPETITIONS) for this conversation.
    /// Cloned from the CONVERSE node's END_CONDITIONS child (if present).
    ///
    /// Maps from C: `until` parameter passed to `_r_add_conversation` (receptor.c).
    pub end_conditions: Option<NodeId>,
}

/// Cross-reference address: identifies a stored instance by symbol and index.
///
/// An Xaddr is the "pointer" to a specific instance in a receptor's
/// instance store. The `symbol` identifies the type and `addr` is the
/// 1-based index within that type's storage.
///
/// Maps from C: `Xaddr` (ceptr_types.h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Xaddr {
    /// The symbol type of the stored instance.
    pub symbol: SemanticID,
    /// 1-based index within that symbol's store.
    pub addr: usize,
}

/// Result of processing a signal against expectations.
#[derive(Debug)]
pub enum SignalResult {
    /// No expectation matched this signal
    Unmatched,
    /// A built-in action was identified by this symbol marker
    BuiltinAction(SemanticID),
    /// A run tree action was matched.
    /// Contains (run_tree_root, matched_signal) NodeIds in the receptor's tree.
    RunTree(NodeId, NodeId),
    /// A blocked process should be woken up (WAKEUP_REFERENCE action).
    /// Contains (wakeup_ref, matched_signal).
    Wakeup(WakeupRef, NodeId),
}

/// A receptor instance with its state tree and process context.
///
/// Created via [`Receptor::new`]. The receptor owns a [`Tree`] containing
/// its full state (flux, expectations, signals, conversations) and provides
/// methods to deliver signals and register expectations.
///
/// Maps from C: `Receptor *` (receptor.h).
pub struct Receptor {
    /// The receptor's tree containing all state
    pub tree: Tree,
    /// Root node of the receptor instance tree
    pub root: NodeId,
    /// The receptor's semantic identity
    pub symbol: SemanticID,
    /// Whether this receptor is alive or shut down
    pub state: ReceptorState,
    /// Cached node IDs for fast access
    flux: NodeId,
    pending_signals: NodeId,
    /// Instance store: symbol → list of (NodeId) instances.
    /// Maps from C: receptor's `instances` field.
    pub instances: HashMap<SemanticID, Vec<Option<NodeId>>>,
    /// Pending responses: outstanding requests awaiting replies.
    /// Maps from C: `receptor->pending_responses`.
    pub pending_responses: Vec<PendingResponse>,
    /// Conversations: active conversation scopes.
    /// Maps from C: `receptor->conversations`.
    pub conversations: Vec<Conversation>,
    /// Stream table for STREAM_* process operations.
    pub streams: Vec<crate::stream::Stream>,
    /// Process queue for executing run trees.
    /// Maps from C: `Q *q` in receptor.
    pub process_queue: crate::process::ProcessQueue,
    /// Semantic table for runtime definitions (DEF_SYMBOL, DEF_STRUCTURE, etc.).
    /// Maps from C: the receptor's SemTable (`r->sem`).
    pub sem_table: SemTable,
}

/// Lifecycle state of a receptor.
///
/// Maps from C: `receptor->state` (receptor.h).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceptorState {
    /// Receptor is running and processing signals.
    Alive,
    /// Receptor has been shut down and will not process further signals.
    Dead,
}

impl Receptor {
    /// Create a new receptor with the given semantic identity.
    ///
    /// Allocates the internal state tree with the standard structure
    /// (RECEPTOR_INSTANCE → RECEPTOR_STATE → FLUX → DEFAULT_ASPECT →
    /// EXPECTATIONS + SIGNALS, plus PENDING_SIGNALS, PENDING_RESPONSES,
    /// CONVERSATIONS).
    ///
    /// Maps from `_r_new` (receptor.c:88).
    pub fn new(symbol: SemanticID) -> Self {
        let mut tree = Tree::new();

        // Build receptor instance tree:
        // (RECEPTOR_INSTANCE
        //   (CONTEXT_NUM:ctx)
        //   (PARENT_CONTEXT_NUM:parent_ctx)
        //   (RECEPTOR_STATE
        //     (FLUX
        //       (DEFAULT_ASPECT
        //         (EXPECTATIONS)
        //         (SIGNALS)))
        //     (PENDING_SIGNALS)
        //     (PENDING_RESPONSES)
        //     (CONVERSATIONS)))
        let root = tree.new_root(RECEPTOR_INSTANCE);

        let state = tree.new_child(root, RECEPTOR_STATE);

        let flux = tree.new_child(state, FLUX);
        let aspect = tree.new_child(flux, DEFAULT_ASPECT);
        tree.new_child(aspect, EXPECTATIONS);
        tree.new_child(aspect, SIGNALS);

        let pending_signals = tree.new_child(state, PENDING_SIGNALS);
        tree.new_child(state, PENDING_RESPONSES);
        tree.new_child(state, CONVERSATIONS);

        // Initialize SemTable with a context for this receptor
        let mut sem_table = SemTable::new();
        // Context 0 is the system context (base_defs); create a receptor context
        let _receptor_ctx = sem_table.new_context(&format!("receptor_{}", symbol.id));

        Receptor {
            tree,
            root,
            symbol,
            state: ReceptorState::Alive,
            flux,
            pending_signals,
            instances: HashMap::new(),
            pending_responses: Vec::new(),
            conversations: Vec::new(),
            streams: Vec::new(),
            process_queue: crate::process::ProcessQueue::new(),
            sem_table,
        }
    }

    /// Create a [`ReductionContext`](crate::process::ReductionContext) by
    /// split-borrowing disjoint fields.  This allows the process engine to
    /// mutate the tree, instances, conversations, etc. without holding a
    /// single `&mut self` on the whole Receptor.
    pub fn reduction_context(&mut self) -> crate::process::ReductionContext<'_> {
        let expectations = self.expectations();
        let ctx = self.symbol.context;
        crate::process::ReductionContext {
            tree: &mut self.tree,
            instances: &mut self.instances,
            pending_responses: &mut self.pending_responses,
            conversations: &mut self.conversations,
            receptor_addr: self.symbol,
            streams: &mut self.streams,
            pending_signals: self.pending_signals,
            sem_table: Some(&mut self.sem_table),
            expectations: Some(expectations),
            receptor_context: ctx,
        debug_on: false,
        quit_requested: false,
        }
    }

    /// Get the flux node
    pub fn flux(&self) -> NodeId {
        self.flux
    }

    /// Get the pending signals node
    pub fn pending_signals(&self) -> NodeId {
        self.pending_signals
    }

    /// Get the default aspect node
    pub fn default_aspect(&self) -> NodeId {
        self.tree.child(self.flux, 1)
    }

    /// Get the expectations node for the default aspect
    pub fn expectations(&self) -> NodeId {
        self.tree.child(self.default_aspect(), 1)
    }

    /// Get the signals node for the default aspect
    pub fn signals(&self) -> NodeId {
        self.tree.child(self.default_aspect(), 2)
    }

    /// Deliver a signal to this receptor by adding it to the default
    /// aspect's SIGNALS queue.
    ///
    /// The `signal` node must already exist in this receptor's tree
    /// (as a detached root).
    ///
    /// Maps from `_r_deliver` (receptor.c).
    pub fn deliver(&mut self, signal: NodeId) {
        self.tree.reparent(signal, self.signals());
    }

    // === Phase C6: Runtime definitions ===

    /// Define a new symbol at runtime within this receptor's context.
    ///
    /// Returns the `SemanticID` for the new symbol. The symbol is
    /// registered in the provided `SemTable` and associated with the
    /// given structure.
    ///
    /// Maps from `_r_define_symbol` (receptor.c).
    pub fn define_symbol(
        sem: &mut ceptr_tree::semantic::SemTable,
        tree: &mut Tree,
        context: u32,
        label: &str,
        structure: SemanticID,
    ) -> SemanticID {
        sem.define_symbol(tree, context, label, structure)
    }

    /// Define a new structure at runtime.
    ///
    /// Maps from `_r_define_structure` (receptor.c).
    pub fn define_structure(
        sem: &mut ceptr_tree::semantic::SemTable,
        tree: &mut Tree,
        context: u32,
        label: &str,
    ) -> SemanticID {
        sem.define_structure(tree, context, label)
    }

    /// Define a new process at runtime.
    ///
    /// Maps from `_r_define_process` (receptor.c).
    pub fn define_process(
        sem: &mut ceptr_tree::semantic::SemTable,
        tree: &mut Tree,
        context: u32,
        label: &str,
    ) -> SemanticID {
        sem.define_process(tree, context, label)
    }

    // === Phase C7: Receptor serialization ===

    /// Serialize the receptor's state tree to bytes.
    ///
    /// Uses the tree serialization format from `ceptr_tree::serialize`.
    ///
    /// Maps from `_r_serialize` (receptor.c).
    pub fn serialize(&self) -> Vec<u8> {
        ceptr_tree::serialize::serialize(&self.tree, self.root)
    }

    /// Deserialize a receptor from bytes.
    ///
    /// Restores the tree and cached node IDs.
    ///
    /// Maps from `_r_unserialize` (receptor.c).
    pub fn deserialize(data: &[u8], symbol: SemanticID) -> Self {
        let mut tree = Tree::new();
        let root = ceptr_tree::serialize::deserialize(&mut tree, data);

        // Walk tree to find cached nodes
        let state = tree.child(root, 1); // RECEPTOR_STATE
        let flux = tree.child(state, 1); // FLUX
        let pending_signals = tree.child(state, 2); // PENDING_SIGNALS

        Receptor {
            tree,
            root,
            symbol,
            state: ReceptorState::Alive,
            flux,
            pending_signals,
            instances: std::collections::HashMap::new(),
            pending_responses: Vec::new(),
            conversations: Vec::new(),
            streams: Vec::new(),
            process_queue: crate::process::ProcessQueue::new(),
            sem_table: SemTable::new(),
        }
    }
}
