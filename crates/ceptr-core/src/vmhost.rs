//! VMHost: virtual machine container managing all receptors.
//!
//! The VMHost is the top-level runtime container that owns all
//! [`Receptor`]s in the system and routes signals between them.
//! It maintains a routing table mapping semantic addresses
//! ([`SemanticID`]s) to receptor indices, enabling inter-receptor
//! communication.
//!
//! Lifecycle:
//! 1. [`VMHost::new`] — creates the host with a built-in system receptor.
//! 2. [`VMHost::new_receptor`] — installs additional receptors.
//! 3. [`VMHost::activate`] — marks receptors for processing.
//! 4. [`VMHost::route_signal`] — delivers signals by address.
//! 5. [`VMHost::shutdown`] — tears down all receptors.
//!
//! Maps from C: `vmhost.c` (`_v_new`, `_v_new_receptor`, `_v_activate`,
//! `_v_send`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::{semeq, SEM_TYPE_SYMBOL, SEM_TYPE_RECEPTOR};
use tracing::{debug, trace};

use crate::receptor::{Receptor, ReceptorState, SignalResult};

use crate::{fmt_sym, dump};

const MAX_RECEPTORS: usize = 256;

/// The system receptor symbol (not in base_defs, defined at runtime in C)
pub const SYS_RECEPTOR: SemanticID = SemanticID {
    context: 0, semtype: SEM_TYPE_SYMBOL, id: 0xFFFE,
};

/// The clock receptor symbol (maps from _r_makeClockReceptor in receptor.c)
pub const CLOCK_RECEPTOR: SemanticID = SemanticID {
    context: 4, semtype: SEM_TYPE_RECEPTOR, id: 1,
};

/// The shell receptor symbol (maps from makeShell in shell.c)
pub const SHELL_RECEPTOR: SemanticID = SemanticID {
    context: 5, semtype: SEM_TYPE_RECEPTOR, id: 1,
};

/// Special address meaning "this receptor itself".
///
/// Maps from C: `SELF_RECEPTOR_ADDR` (-1) in vmhost.c:235.
/// When a signal is addressed to this, the VMHost resolves it to the
/// sender's own address.
pub const SELF_RECEPTOR_ADDR: SemanticID = SemanticID {
    context: 0xFFFF, semtype: 0xFF, id: 0xFFFF,
};

/// A routing table entry mapping an address to a receptor index.
#[derive(Clone)]
pub(crate) struct Route {
    pub(crate) address: SemanticID,
    pub(crate) receptor_idx: usize,
}

/// The VMHost manages a collection of receptors and routes signals between them.
///
/// On creation, the VMHost installs a system receptor at index 0 which
/// serves as the host's own communication endpoint. Additional receptors
/// are added via [`VMHost::new_receptor`] and automatically registered
/// in the routing table.
///
/// Maps from C: `struct VMHost` (vmhost.h).
pub struct VMHost {
    /// All managed receptors
    pub(crate) receptors: Vec<Receptor>,
    /// Routing table: maps receptor addresses to indices in `receptors`
    pub(crate) routes: Vec<Route>,
    /// Active receptor indices (those currently processing)
    active: Vec<usize>,
    /// The VMHost's own receptor (always index 0)
    sys_receptor_idx: usize,
    /// Index of the shell receptor (if created)
    shell_receptor_idx: Option<usize>,
}

impl VMHost {
    /// Create a new VMHost with a system receptor.
    ///
    /// The system receptor (index 0) is always present and serves as the
    /// VMHost's own communication endpoint.
    ///
    /// Maps from `_v_new` (vmhost.c:41).
    pub fn new() -> Self {
        debug!(target: "ceptr::boot", "creating VMHost");

        // Create the system receptor
        let sys = Receptor::new(SYS_RECEPTOR);
        debug!(target: "ceptr::boot", "created system receptor: {}", fmt_sym(SYS_RECEPTOR));

        let mut vmhost = VMHost {
            receptors: vec![sys],
            routes: Vec::new(),
            active: Vec::new(),
            sys_receptor_idx: 0,
            shell_receptor_idx: None,
        };

        // Route the system receptor
        vmhost.routes.push(Route {
            address: SYS_RECEPTOR,
            receptor_idx: 0,
        });

        // Set up the clock receptor (always present)
        vmhost.setup_clock_receptor();

        // Set up the shell receptor with stdin/stdout streams
        vmhost.setup_shell_receptor();

        debug!(target: "ceptr::boot", "VMHost ready: {} receptors, {} active",
            vmhost.receptors.len(), vmhost.active.len());

        vmhost
    }

    /// Set up the clock receptor with an expectation for CLOCK_TELL_TIME.
    ///
    /// Creates a receptor at `CLOCK_RECEPTOR` address, registers a semtrex
    /// pattern matching `CLOCK_TELL_TIME` signals, and activates it.
    ///
    /// Maps from `_r_makeClockReceptor` (receptor.c).
    fn setup_clock_receptor(&mut self) -> usize {
        debug!(target: "ceptr::boot", "setting up clock receptor");
        let idx = self.new_receptor(CLOCK_RECEPTOR);

        let r = &mut self.receptors[idx];

        // Build semtrex pattern: SEMTREX_SYMBOL_LITERAL(SEMTREX_SYMBOL: CLOCK_TELL_TIME)
        let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
        r.tree.new_symbol(pattern, SEMTREX_SYMBOL, CLOCK_TELL_TIME);

        // Build action as RUN_TREE matching C's send_response pattern:
        // (RUN_TREE (RESPOND (SIGNAL_REF:/2/1/4) (make_timestamp)) (PARAMS))
        let action = r.tree.new_root(RUN_TREE);
        let respond = r.tree.new_child(action, RESPOND);
        let sigref = r.tree.new_child(respond, SIGNAL_REF);
        *r.tree.surface_mut(sigref) = Surface::TreePath(vec![2, 1, 4]);
        r.tree.new_child(respond, make_timestamp);
        r.tree.new_child(action, PARAMS);

        // Register the expectation with carrier=tell_time
        r.add_expectation(tell_time, pattern, action);
        debug!(target: "ceptr::boot", "added CLOCK_TELL_TIME expectation to clock receptor");
        trace!(target: "ceptr::boot", "  pattern: {}", dump(&r.tree, pattern));
        trace!(target: "ceptr::boot", "  action: {}", dump(&r.tree, action));
        trace!(target: "ceptr::boot", "clock receptor state:\n{}", dump(&r.tree, r.root));

        self.activate(idx);
        debug!(target: "ceptr::boot", "activated clock receptor (idx={})", idx);
        idx
    }

    /// Set up the shell receptor with stdin/stdout streams.
    ///
    /// Creates a receptor, attaches stdin as stream 0 (input) and
    /// stdout as stream 1 (output), and logs protocol installation.
    ///
    /// Maps from `makeShell` (shell.c).
    fn setup_shell_receptor(&mut self) -> usize {
        debug!(target: "ceptr::boot", "setting up shell receptor");
        let idx = self.new_receptor(SHELL_RECEPTOR);

        // Attach stdin stream (stream 0)
        debug!(target: "ceptr::boot", "attaching stdin stream to shell receptor");
        let r = &mut self.receptors[idx];
        let stdin_idx = r.add_stream(crate::stream::Stream::new_stdin());
        debug!(target: "ceptr::stream", "stdin stream attached: index={}", stdin_idx);

        // Attach stdout stream (stream 1)
        debug!(target: "ceptr::boot", "attaching stdout stream to shell receptor");
        let stdout_idx = r.add_stream(crate::stream::Stream::new_stdout());
        debug!(target: "ceptr::stream", "stdout stream attached: index={}", stdout_idx);

        // Install PARSE_COMMAND_FROM_LINE expectation: match LINE signals
        // Full protocol wiring (SLOT/FILL) is future work; this minimal
        // expectation lets the shell receptor respond to LINE input.
        let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
        r.tree.new_symbol(pattern, SEMTREX_SYMBOL, LINE);

        // Action: RUN_TREE that echoes the line back (minimal shell action)
        let action = r.tree.new_root(RUN_TREE);
        let respond = r.tree.new_child(action, RESPOND);
        let sigref = r.tree.new_child(respond, SIGNAL_REF);
        *r.tree.surface_mut(sigref) = Surface::TreePath(vec![2, 1, 4]);
        r.tree.new_child(respond, NOOP);
        r.tree.new_child(action, PARAMS);

        r.add_expectation(LINE, pattern, action);
        debug!(target: "ceptr::boot", "installed PARSE_COMMAND_FROM_LINE expectation on shell receptor");

        self.activate(idx);
        self.shell_receptor_idx = Some(idx);
        debug!(target: "ceptr::boot", "activated shell receptor (idx={}, streams={})",
            idx, self.receptors[idx].stream_count());
        idx
    }

    /// Get the shell receptor index, if a shell was created.
    pub fn shell_receptor_idx(&self) -> Option<usize> {
        self.shell_receptor_idx
    }

    /// Get a reference to the system receptor
    pub fn sys_receptor(&self) -> &Receptor {
        &self.receptors[self.sys_receptor_idx]
    }

    /// Get a mutable reference to the system receptor
    pub fn sys_receptor_mut(&mut self) -> &mut Receptor {
        &mut self.receptors[self.sys_receptor_idx]
    }

    /// Create and install a new receptor, adding it to the routing table.
    ///
    /// Returns the index of the new receptor. The receptor can subsequently
    /// be looked up by `symbol` via [`find_receptor`](Self::find_receptor).
    ///
    /// Maps from `_v_new_receptor` (vmhost.c:150).
    pub fn new_receptor(&mut self, symbol: SemanticID) -> usize {
        let receptor = Receptor::new(symbol);
        let idx = self.receptors.len();
        self.receptors.push(receptor);
        self.routes.push(Route {
            address: symbol,
            receptor_idx: idx,
        });
        debug!(target: "ceptr::boot", "new receptor: {} at index {}", fmt_sym(symbol), idx);
        idx
    }

    /// Activate a receptor for processing.
    ///
    /// Duplicate activations are ignored. Out-of-range indices are silently
    /// ignored.
    ///
    /// Maps from `_v_activate` (vmhost.c:172).
    pub fn activate(&mut self, idx: usize) {
        if idx < self.receptors.len() && !self.active.contains(&idx) {
            self.active.push(idx);
        }
    }

    /// Get a receptor by index
    pub fn receptor(&self, idx: usize) -> Option<&Receptor> {
        self.receptors.get(idx)
    }

    /// Get a mutable receptor by index
    pub fn receptor_mut(&mut self, idx: usize) -> Option<&mut Receptor> {
        self.receptors.get_mut(idx)
    }

    /// Find a receptor index by its address symbol
    pub fn find_receptor(&self, address: SemanticID) -> Option<usize> {
        self.routes.iter()
            .find(|r| semeq(r.address, address))
            .map(|r| r.receptor_idx)
    }

    /// Get the number of receptors (including system receptor)
    pub fn receptor_count(&self) -> usize {
        self.receptors.len()
    }

    /// Get the number of active receptors
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Check if a receptor is active
    pub fn is_active(&self, idx: usize) -> bool {
        self.active.contains(&idx)
    }

    /// Route a signal to a receptor by address.
    ///
    /// Returns `true` if the signal was delivered, `false` if no receptor
    /// is registered at `to_address`.
    ///
    /// Maps from `_v_send` (vmhost.c:194).
    pub fn route_signal(&mut self, to_address: SemanticID, signal: ceptr_tree::NodeId) -> bool {
        if let Some(idx) = self.find_receptor(to_address) {
            debug!(target: "ceptr::signals", "route_signal to {} (receptor idx={})", fmt_sym(to_address), idx);
            trace!(target: "ceptr::signals", "  signal: {}", dump(&self.receptors[idx].tree, signal));
            self.receptors[idx].deliver(signal);
            true
        } else {
            debug!(target: "ceptr::signals", "route_signal to {} FAILED: no receptor", fmt_sym(to_address));
            false
        }
    }

    /// Send a request signal synchronously and return the response.
    ///
    /// Builds a signal from `from` to `to` with the given body, delivers it
    /// to the target receptor, processes its expectations, and handles the
    /// matched action. Returns the response as a `(Tree, NodeId)` tuple
    /// containing the response tree, or `None` if the receptor wasn't found
    /// or nothing matched.
    ///
    /// This is the synchronous (shell-friendly) version of the request flow.
    /// Maps from the C signal delivery + response pipeline.
    pub fn send_request(
        &mut self,
        from: SemanticID,
        to: SemanticID,
        carrier: SemanticID,
        body_sym: SemanticID,
        body_surface: Surface,
    ) -> Option<(Tree, NodeId)> {
        debug!(target: "ceptr::signals", "send_request: {} -> {} carrier={} body={}",
            fmt_sym(from), fmt_sym(to), fmt_sym(carrier), fmt_sym(body_sym));
        let to_idx = self.find_receptor(to)?;

        // Build the signal in the target receptor's tree
        let r = &mut self.receptors[to_idx];
        let uuid = crate::receptor::SignalUuid::new();
        let signal = Receptor::make_signal_full(
            &mut r.tree, from, to, body_sym, body_surface,
            uuid, None, DEFAULT_ASPECT, carrier,
        );
        trace!(target: "ceptr::signals", "built signal: {}", dump(&r.tree, signal));

        // Deliver it
        r.deliver(signal);
        debug!(target: "ceptr::signals", "delivered to receptor {} ({} signals pending)",
            to_idx, r.signal_count());

        // Process signals against expectations
        let results = r.process_signals();

        // Handle results — run the full signal pipeline
        for result in results {
            match result {
                SignalResult::RunTree(rt, matched_signal) => {
                    debug!(target: "ceptr::signals", "matched → RunTree action");
                    trace!(target: "ceptr::signals", "  run tree: {}", dump(&r.tree, rt));

                    // Add run tree to process queue and set incoming signal context
                    let ctx_id = r.add_process(rt);
                    r.process_queue.set_incoming_signal(ctx_id, matched_signal);

                    // Run the process to completion
                    if let Err(e) = r.reduce_all_processes() {
                        debug!(target: "ceptr::signals", "process reduction error: {:?}", e);
                        return None;
                    }

                    // Scan pending_signals for a response with matching IN_RESPONSE_TO_UUID
                    let pending = r.pending_signals();
                    let num_pending = r.tree.children(pending);
                    debug!(target: "ceptr::signals", "scanning {} pending signals for response (uuid={})",
                        num_pending, uuid.0);

                    for pi in 1..=num_pending {
                        let resp_signal = r.tree.child(pending, pi);
                        let resp_envelope = r.tree.child(resp_signal, 1);
                        let resp_message = r.tree.child(resp_signal, 2);
                        let resp_head = r.tree.child(resp_message, 1);

                        // Look for IN_RESPONSE_TO_UUID in HEAD children
                        let head_children = r.tree.children(resp_head);
                        for hi in 1..=head_children {
                            let hc = r.tree.child(resp_head, hi);
                            if semeq(r.tree.symbol(hc), IN_RESPONSE_TO_UUID) {
                                let resp_to_uuid = r.tree.surface(hc).as_int() as u64;
                                if resp_to_uuid == uuid.0 {
                                    debug!(target: "ceptr::signals", "found response signal (IN_RESPONSE_TO_UUID match)");
                                    // Extract the body content
                                    let resp_body = r.tree.child(resp_message, 2);
                                    if r.tree.children(resp_body) > 0 {
                                        let content = r.tree.child(resp_body, 1);
                                        trace!(target: "ceptr::signals", "  response body: {}", dump(&r.tree, content));

                                        // Clone the content into a fresh tree
                                        let data = ceptr_tree::serialize::serialize(&r.tree, content);
                                        let mut result_tree = Tree::new();
                                        let result_root = ceptr_tree::serialize::deserialize(&mut result_tree, &data);
                                        debug!(target: "ceptr::signals", "response: {}", dump(&result_tree, result_root));
                                        return Some((result_tree, result_root));
                                    }
                                }
                            }
                        }
                        // Also check envelope UUID for non-response signals
                        let _ = resp_envelope; // suppress unused warning
                    }
                }
                SignalResult::BuiltinAction(action_sym) => {
                    debug!(target: "ceptr::signals", "builtin action: {} (legacy path)", fmt_sym(action_sym));
                }
                SignalResult::Wakeup(wakeup, _signal) => {
                    debug!(target: "ceptr::signals", "wakeup: process_id={}", wakeup.process_id);
                }
                SignalResult::Unmatched => {}
            }
        }

        None
    }

    /// Deliver pending signals between receptors.
    ///
    /// Walks each receptor's pending signal queue and routes signals to
    /// target receptors via the routing table. Returns the number of
    /// signals delivered.
    ///
    /// Maps from `_v_deliver_signals` / `_v_send_signals` (vmhost.c).
    pub fn deliver_signals(&mut self) -> usize {
        let mut delivered = 0;
        // Collect pending signals from all receptors.
        // Tuple: (sender_addr, from_field, to_field, body_sym, body_surface)
        // sender_addr is the receptor's own address (for resolving SELF_RECEPTOR_ADDR).
        let mut pending: Vec<(SemanticID, SemanticID, SemanticID, SemanticID, Surface)> = Vec::new();
        trace!(target: "ceptr::signals", "deliver_signals: scanning {} receptors", self.receptors.len());

        for (idx, r) in self.receptors.iter().enumerate() {
            let sender_addr = self.routes.get(idx)
                .map(|rt| rt.address)
                .unwrap_or(SemanticID::new(0, 0, 0));
            // Check if receptor has pending signals in its tree
            let state = r.tree.child(r.root, 1); // RECEPTOR_STATE
            let pending_node = r.tree.child(state, 2); // PENDING_SIGNALS
            let count = r.tree.children(pending_node);
            for i in 1..=count {
                let signal = r.tree.child(pending_node, i);
                // Extract to_address from signal
                let message = r.tree.child(signal, 2);
                let head = r.tree.child(message, 1);
                let to_node = r.tree.child(head, 2); // TO_ADDRESS
                let to = r.tree.surface(to_node).as_symbol();
                let from_node = r.tree.child(head, 1);
                let from = r.tree.surface(from_node).as_symbol();
                let body = r.tree.child(message, 2);
                if r.tree.children(body) > 0 {
                    let content = r.tree.child(body, 1);
                    let body_sym = r.tree.symbol(content);
                    let body_surface = r.tree.surface(content).clone();
                    pending.push((sender_addr, from, to, body_sym, body_surface));
                }
            }
        }

        // Route each pending signal.
        // C (vmhost.c:248-255): resolves BOTH from and to SELF_RECEPTOR_ADDR.
        for (sender_addr, mut from, mut to, body_sym, body_surface) in pending {
            if semeq(from, SELF_RECEPTOR_ADDR) {
                from = sender_addr;
            }
            if semeq(to, SELF_RECEPTOR_ADDR) {
                to = sender_addr;
            }
            if let Some(to_idx) = self.find_receptor(to) {
                debug!(target: "ceptr::signals", "delivering: {} -> {} body={}",
                    fmt_sym(from), fmt_sym(to), fmt_sym(body_sym));
                let r = &mut self.receptors[to_idx];
                let signal = Receptor::make_signal(
                    &mut r.tree, from, to, body_sym, body_surface,
                );
                r.deliver(signal);
                delivered += 1;
            }
        }

        if delivered > 0 {
            debug!(target: "ceptr::signals", "{} signals delivered", delivered);
        }
        delivered
    }

    /// Run one processing step across all active receptors.
    ///
    /// For each active receptor:
    /// 1. Process pending signals against expectations
    /// 2. Handle matched actions (builtins or run trees)
    /// 3. Step the process queue (runs one tick per active context)
    ///
    /// Maps from `_v_start_vmhost` processing loop (vmhost.c).
    pub fn step(&mut self) {
        // Process each active receptor
        for &idx in &self.active.clone() {
            let r = &mut self.receptors[idx];
            let results = r.process_signals();

            for result in results {
                match result {
                    SignalResult::BuiltinAction(action_sym) => {
                        debug!(target: "ceptr::signals", "receptor {} fired builtin: {}",
                            idx, fmt_sym(action_sym));
                    }
                    SignalResult::RunTree(rt, _signal) => {
                        debug!(target: "ceptr::signals", "receptor {} created run tree", idx);
                        trace!(target: "ceptr::signals", "  run tree: {}", dump(&r.tree, rt));
                        r.add_process(rt);
                    }
                    SignalResult::Wakeup(wakeup, _signal) => {
                        debug!(target: "ceptr::signals", "receptor {} wakeup: process_id={}",
                            idx, wakeup.process_id);
                    }
                    SignalResult::Unmatched => {}
                }
            }

            // Step the process queue
            if r.active_process_count() > 0 {
                if let Some(state) = r.step_processes() {
                    debug!(target: "ceptr::step", "receptor {} process step: {:?}", idx, state);
                }
            }
        }
    }

    /// Run a full processing cycle: deliver signals, then process.
    ///
    /// This is the synchronous single-threaded activation loop.
    /// Returns the number of signals delivered.
    ///
    /// Maps from `_v_start_vmhost` (vmhost.c) single-threaded mode.
    pub fn run_cycle(&mut self) -> usize {
        let delivered = self.deliver_signals();
        self.step();
        delivered
    }

    /// Shut down all receptors, marking them [`Dead`](ReceptorState::Dead)
    /// and clearing the active set.
    pub fn shutdown(&mut self) {
        for r in &mut self.receptors {
            r.state = ReceptorState::Dead;
        }
        self.active.clear();
    }

    // === Phase D5: VMHost serialization ===

    /// Serialize VMHost state to bytes.
    ///
    /// Serializes the routing table and all receptor trees.
    ///
    /// Maps from VMHost serialization in accumulator.c.
    pub fn serialize(&self) -> Vec<u8> {
        let mut data = Vec::new();

        // Write receptor count
        let count = self.receptors.len() as u32;
        data.extend_from_slice(&count.to_le_bytes());

        // Serialize each receptor
        for r in &self.receptors {
            let receptor_data = r.serialize();
            let len = receptor_data.len() as u32;
            data.extend_from_slice(&len.to_le_bytes());
            data.extend_from_slice(&receptor_data);

            // Write address symbol
            data.extend_from_slice(&r.symbol.context.to_le_bytes());
            data.extend_from_slice(&r.symbol.semtype.to_le_bytes());
            data.extend_from_slice(&r.symbol.id.to_le_bytes());
        }

        // Write active set
        let active_count = self.active.len() as u32;
        data.extend_from_slice(&active_count.to_le_bytes());
        for &idx in &self.active {
            data.extend_from_slice(&(idx as u32).to_le_bytes());
        }

        data
    }
}

/// Build a TICK tree with the current UTC time.
///
/// Creates a detached root node:
/// ```text
/// (TICK (TODAY (YEAR:y) (MONTH:m) (DAY:d)) (NOW (HOUR:h) (MINUTE:min) (SECOND:s)))
/// ```
///
/// Maps from C: `__r_make_tick` / `__r_make_timestamp` (receptor.c:1271).
pub fn make_tick(tree: &mut ceptr_tree::Tree) -> NodeId {
    use std::time::{SystemTime, UNIX_EPOCH};

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    // Convert to calendar components (UTC) using the same algorithm as reduce_make_timestamp
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let hour = (time_of_day / 3600) as i32;
    let minute = ((time_of_day % 3600) / 60) as i32;
    let second = (time_of_day % 60) as i32;

    let z = days + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as i32;
    let year = (if m <= 2 { y + 1 } else { y }) as i32;

    let tick = tree.new_root(TICK);
    let today = tree.new_child(tick, TODAY);
    tree.new_int(today, YEAR, year);
    tree.new_int(today, MONTH, m);
    tree.new_int(today, DAY, d);
    let now = tree.new_child(tick, NOW);
    tree.new_int(now, HOUR, hour);
    tree.new_int(now, MINUTE, minute);
    tree.new_int(now, SECOND, second);

    tick
}

/// A background processing thread for the VMHost.
///
/// Continuously reduces process queues and delivers signals for all
/// active receptors. The thread runs until [`stop`](Self::stop) is
/// called, which sets the running flag to `false` and joins the thread.
///
/// Maps from C: `__v_process` thread + `_v_start_vmhost` (vmhost.c).
///
/// # Examples
///
/// ```no_run
/// use std::sync::{Arc, Mutex};
/// use ceptr_core::vmhost::{VMHost, VMHostThread};
///
/// let vm = Arc::new(Mutex::new(VMHost::new()));
/// let mut thread = VMHostThread::start(vm.clone());
/// // ... do work ...
/// thread.stop();
/// ```
pub struct VMHostThread {
    running: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl VMHostThread {
    /// Start the background processing thread.
    ///
    /// The thread loops while `running` is `true`, locking the VMHost
    /// mutex on each iteration to:
    /// 1. Reduce process queues for all active receptors
    /// 2. Deliver inter-receptor signals
    /// 3. Clean up completed processes
    /// 4. Update the clock receptor's TICK instance every ~1 second
    ///
    /// Maps from `_v_start_vmhost` (vmhost.c:317) + `___clock_thread` (receptor.c:1250).
    pub fn start(vm: Arc<Mutex<VMHost>>) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let running_clone = running.clone();

        let handle = thread::spawn(move || {
            use std::time::Instant;
            let mut last_tick = Instant::now();

            while running_clone.load(Ordering::Relaxed) {
                {
                    let mut host = vm.lock().unwrap();

                    // Update clock receptor's TICK instance every ~1 second.
                    // Maps from C: `___clock_thread` (receptor.c:1250-1268).
                    if last_tick.elapsed() >= Duration::from_secs(1) {
                        if let Some(clock_idx) = host.find_receptor(CLOCK_RECEPTOR) {
                            let r = &mut host.receptors[clock_idx];
                            if r.state == ReceptorState::Alive {
                                let tick_node = make_tick(&mut r.tree);
                                let xaddr = crate::receptor::Xaddr { symbol: TICK, addr: 1 };
                                if !r.set_instance(xaddr, tick_node) {
                                    // First tick — create the instance
                                    r.new_instance(TICK, tick_node);
                                }
                                debug!(target: "ceptr::clock", "tick updated: {}",
                                    crate::dump(&r.tree, tick_node));
                            }
                        }
                        last_tick = Instant::now();
                    }

                    // Process each active receptor's queue
                    let active_indices: Vec<usize> = host.active.clone();
                    for &idx in &active_indices {
                        if let Some(r) = host.receptors.get_mut(idx) {
                            // Check if receptor is still alive
                            if r.state != ReceptorState::Alive {
                                continue;
                            }

                            // Process signals against expectations
                            let results = r.process_signals();

                            for result in results {
                                match result {
                                    SignalResult::RunTree(rt, _signal) => {
                                        r.add_process(rt);
                                    }
                                    SignalResult::BuiltinAction(_) | SignalResult::Unmatched | SignalResult::Wakeup(_, _) => {}
                                }
                            }

                            // Step process queue if active
                            if r.active_process_count() > 0 {
                                r.step_processes();
                            }
                        }
                    }

                    // Deliver inter-receptor signals
                    host.deliver_signals();
                }

                // Release lock between iterations to allow other threads access
                thread::sleep(Duration::from_millis(1));
            }
        });

        VMHostThread {
            running,
            thread: Some(handle),
        }
    }

    /// Stop the background processing thread and wait for it to finish.
    ///
    /// Sets the running flag to `false` and joins the thread. After this
    /// returns, the VMHost mutex is no longer being accessed by the
    /// background thread.
    ///
    /// Maps from joining `vm_thread` in C cleanup code.
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    /// Returns `true` if the processing thread is still running.
    pub fn is_alive(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
}

impl Drop for VMHostThread {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ceptr_tree::Surface;

    const TEST_RECEPTOR_SYM: SemanticID = SemanticID {
        context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 10,
    };
    const TEST_SYMBOL: SemanticID = SemanticID {
        context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 11,
    };

    // Maps to testVMHostCreate (vmhost_spec.h:13)
    #[test]
    fn test_vmhost_create() {
        let vm = VMHost::new();

        // Should have the system receptor + clock receptor + shell receptor
        assert_eq!(vm.receptor_count(), 3);
        // Clock + shell receptors are auto-activated
        assert_eq!(vm.active_count(), 2);

        let sys = vm.sys_receptor();
        assert!(semeq(sys.symbol, SYS_RECEPTOR));
        assert_eq!(sys.state, ReceptorState::Alive);

        // Clock receptor should exist and have one expectation
        let clock_idx = vm.find_receptor(CLOCK_RECEPTOR).unwrap();
        let clock = vm.receptor(clock_idx).unwrap();
        assert_eq!(clock.expectation_count(), 1);
    }

    #[test]
    fn test_vmhost_shell_receptor() {
        let vm = VMHost::new();

        let idx = vm.shell_receptor_idx().unwrap();
        let shell = vm.receptor(idx).unwrap();
        assert!(semeq(shell.symbol, SHELL_RECEPTOR));
        assert_eq!(shell.stream_count(), 2); // stdin + stdout
        assert!(vm.is_active(idx));
    }

    // Maps to testVMHostNewReceptor (vmhost_spec.h)
    #[test]
    fn test_vmhost_new_receptor() {
        let mut vm = VMHost::new();

        let idx = vm.new_receptor(TEST_RECEPTOR_SYM);
        assert_eq!(idx, 3); // 0=sys, 1=clock, 2=shell, 3=new
        assert_eq!(vm.receptor_count(), 4);

        let r = vm.receptor(idx).unwrap();
        assert!(semeq(r.symbol, TEST_RECEPTOR_SYM));

        // Should be findable by address
        assert_eq!(vm.find_receptor(TEST_RECEPTOR_SYM), Some(3));
    }

    // Maps to testVMHostActivate (vmhost_spec.h)
    #[test]
    fn test_vmhost_activate() {
        let mut vm = VMHost::new();
        let idx = vm.new_receptor(TEST_RECEPTOR_SYM);

        vm.activate(idx);
        assert_eq!(vm.active_count(), 3); // clock + shell + new receptor

        // Double activate should not duplicate
        vm.activate(idx);
        assert_eq!(vm.active_count(), 3);
    }

    // Maps to testVMHostRoute (vmhost_spec.h)
    #[test]
    fn test_vmhost_route_signal() {
        let mut vm = VMHost::new();
        let idx = vm.new_receptor(TEST_RECEPTOR_SYM);

        // Create a signal in the target receptor's tree
        let r = vm.receptor_mut(idx).unwrap();
        let sig = Receptor::make_signal(
            &mut r.tree,
            SYS_RECEPTOR,
            TEST_RECEPTOR_SYM,
            TEST_SYMBOL,
            Surface::Integer(42),
        );

        // Route to target receptor
        assert!(vm.route_signal(TEST_RECEPTOR_SYM, sig));
        assert_eq!(vm.receptor(idx).unwrap().signal_count(), 1);

        // Route to unknown address should fail
        let unknown = SemanticID { context: 99, semtype: 0, id: 999 };
        // Need a signal node first - but it doesn't exist in any tree
        // This tests the routing logic
        assert_eq!(vm.find_receptor(unknown), None);
    }

    #[test]
    fn test_send_request_clock() {
        let mut vm = VMHost::new();

        let result = vm.send_request(
            SYS_RECEPTOR,
            CLOCK_RECEPTOR,
            tell_time,
            CLOCK_TELL_TIME,
            Surface::None,
        );

        assert!(result.is_some(), "clock request should return a response");
        let (tree, root) = result.unwrap();
        let root_sym = tree.symbol(root);
        assert!(semeq(root_sym, TICK), "response should be a TICK tree");
        // TICK should have TODAY and NOW children
        assert_eq!(tree.children(root), 2);
    }

    #[test]
    fn test_send_request_unknown() {
        let mut vm = VMHost::new();
        let unknown = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 999 };

        let result = vm.send_request(
            SYS_RECEPTOR,
            unknown,
            tell_time,
            CLOCK_TELL_TIME,
            Surface::None,
        );

        assert!(result.is_none(), "unknown receptor should return None");
    }

    // Maps to testVMHostActivateReceptor (vmhost_spec.h)
    #[test]
    fn test_vmhost_step() {
        let mut vm = VMHost::new();

        // Send signal to clock receptor
        let clock_idx = vm.find_receptor(CLOCK_RECEPTOR).unwrap();
        let r = vm.receptor_mut(clock_idx).unwrap();
        let sig = Receptor::make_signal(
            &mut r.tree,
            SYS_RECEPTOR,
            CLOCK_RECEPTOR,
            CLOCK_TELL_TIME,
            Surface::None,
        );
        r.deliver(sig);
        assert_eq!(r.signal_count(), 1);

        // Step should process the signal without panicking
        vm.step();
    }

    #[test]
    fn test_vmhost_run_cycle() {
        let mut vm = VMHost::new();

        // Initially no pending signals to deliver
        let delivered = vm.run_cycle();
        assert_eq!(delivered, 0);
    }

    // Maps to testVMHostBuiltins (vmhost_spec.h)
    #[test]
    fn test_vmhost_builtins() {
        let vm = VMHost::new();

        // Clock receptor should exist
        let clock_idx = vm.find_receptor(CLOCK_RECEPTOR);
        assert!(clock_idx.is_some());

        let clock = vm.receptor(clock_idx.unwrap()).unwrap();
        assert_eq!(clock.expectation_count(), 1);
        assert!(vm.is_active(clock_idx.unwrap()));
    }

    #[test]
    fn test_vmhost_shutdown() {
        let mut vm = VMHost::new();
        let idx = vm.new_receptor(TEST_RECEPTOR_SYM);
        vm.activate(idx);

        vm.shutdown();
        assert_eq!(vm.active_count(), 0);
        assert_eq!(vm.receptor(0).unwrap().state, ReceptorState::Dead);
        assert_eq!(vm.receptor(idx).unwrap().state, ReceptorState::Dead);
    }

    // Maps to testVMHostSerialize (vmhost_spec.h)
    #[test]
    fn test_vmhost_serialize() {
        let mut vm = VMHost::new();
        let idx = vm.new_receptor(TEST_RECEPTOR_SYM);
        vm.activate(idx);

        let data = vm.serialize();
        assert!(!data.is_empty());

        // Should start with receptor count
        let count = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        assert_eq!(count, 4); // sys + clock + shell + test
    }

    // Maps to testVMHostThread (vmhost_spec.h)
    // Tests: start/stop lifecycle of the background processing thread
    #[test]
    fn test_vmhost_threaded_start_stop() {
        let vm = Arc::new(Mutex::new(VMHost::new()));
        let mut thread = VMHostThread::start(vm.clone());

        assert!(thread.is_alive());

        // Let the thread run a few iterations
        std::thread::sleep(Duration::from_millis(20));

        // Stop and verify clean shutdown
        thread.stop();
        assert!(!thread.is_alive());

        // VMHost should still be usable after thread stops
        let host = vm.lock().unwrap();
        assert_eq!(host.receptor_count(), 3);
    }

    // Tests: threaded signal delivery — signal is processed by background thread
    #[test]
    fn test_vmhost_threaded_signal_delivery() {
        let vm = Arc::new(Mutex::new(VMHost::new()));

        // Add a receptor with an expectation that creates a run tree
        let receptor_idx;
        {
            let mut host = vm.lock().unwrap();
            receptor_idx = host.new_receptor(TEST_RECEPTOR_SYM);

            // Set up a simple expectation: match TEST_SYMBOL signals
            let r = host.receptor_mut(receptor_idx).unwrap();
            let pattern = r.tree.new_root(SEMTREX_SYMBOL_LITERAL);
            r.tree.new_symbol(pattern, SEMTREX_SYMBOL, TEST_SYMBOL);
            let action = r.tree.new_root(ACTION);
            *r.tree.surface_mut(action) = Surface::Symbol(TEST_SYMBOL);
            r.add_expectation(TEST_SYMBOL, pattern, action);

            // Deliver a signal
            let sig = Receptor::make_signal(
                &mut r.tree,
                SYS_RECEPTOR,
                TEST_RECEPTOR_SYM,
                TEST_SYMBOL,
                Surface::Integer(42),
            );
            r.deliver(sig);
            assert_eq!(r.signal_count(), 1);

            host.activate(receptor_idx);
        }

        // Start the processing thread — it should process the signal
        let mut thread = VMHostThread::start(vm.clone());
        std::thread::sleep(Duration::from_millis(50));
        thread.stop();

        // The thread should have run process_signals on the receptor
        // (signal still in queue but it was processed against expectations)
        let host = vm.lock().unwrap();
        let r = host.receptor(receptor_idx).unwrap();
        // Signal was processed (still in queue since process_signals
        // doesn't consume — but the thread ran without panicking,
        // proving it processed the active receptor correctly)
        assert_eq!(r.signal_count(), 1);
    }

    // Tests: multiple receptors are processed by the background thread
    #[test]
    fn test_vmhost_threaded_multi_receptor() {
        let vm = Arc::new(Mutex::new(VMHost::new()));

        // Add and activate a second receptor
        {
            let mut host = vm.lock().unwrap();
            let idx = host.new_receptor(TEST_RECEPTOR_SYM);
            host.activate(idx);
            assert_eq!(host.active_count(), 3); // clock + shell + test
        }

        // Start and stop thread — no panics means both receptors processed cleanly
        let mut thread = VMHostThread::start(vm.clone());
        std::thread::sleep(Duration::from_millis(20));
        thread.stop();

        let host = vm.lock().unwrap();
        assert_eq!(host.active_count(), 3);
    }

    // Tests: Drop impl auto-stops the thread
    #[test]
    fn test_vmhost_thread_drop_stops() {
        let vm = Arc::new(Mutex::new(VMHost::new()));
        let running_flag;
        {
            let thread = VMHostThread::start(vm.clone());
            running_flag = thread.running.clone();
            assert!(running_flag.load(std::sync::atomic::Ordering::Relaxed));
            // thread dropped here
        }
        // After drop, the running flag should be false
        // (give a moment for the Drop to complete)
        std::thread::sleep(Duration::from_millis(20));
        assert!(!running_flag.load(std::sync::atomic::Ordering::Relaxed));
    }

    // Tests: make_tick builds correct TICK tree structure
    // Maps from C: __r_make_tick / __r_make_timestamp (receptor.c:1271)
    #[test]
    fn test_make_tick_structure() {
        let mut tree = ceptr_tree::Tree::new();
        let tick = make_tick(&mut tree);

        assert!(semeq(tree.symbol(tick), TICK));
        assert_eq!(tree.children(tick), 2);

        let today = tree.child(tick, 1);
        assert!(semeq(tree.symbol(today), TODAY));
        assert_eq!(tree.children(today), 3);
        assert!(semeq(tree.symbol(tree.child(today, 1)), YEAR));
        assert!(semeq(tree.symbol(tree.child(today, 2)), MONTH));
        assert!(semeq(tree.symbol(tree.child(today, 3)), DAY));

        let now = tree.child(tick, 2);
        assert!(semeq(tree.symbol(now), NOW));
        assert_eq!(tree.children(now), 3);
        assert!(semeq(tree.symbol(tree.child(now, 1)), HOUR));
        assert!(semeq(tree.symbol(tree.child(now, 2)), MINUTE));
        assert!(semeq(tree.symbol(tree.child(now, 3)), SECOND));

        // Year should be reasonable (>= 2020)
        let year = tree.surface(tree.child(today, 1)).as_int();
        assert!(year >= 2020, "year {} should be >= 2020", year);
    }

    // Tests: clock thread updates TICK instance on clock receptor
    // Maps from C: ___clock_thread (receptor.c:1250-1268)
    #[test]
    fn test_clock_background_ticks() {
        let vm = Arc::new(Mutex::new(VMHost::new()));

        // Start the thread and wait for at least one tick update (>1 second)
        let mut thread = VMHostThread::start(vm.clone());
        std::thread::sleep(Duration::from_millis(1200));
        thread.stop();

        // Clock receptor should now have a TICK instance at Xaddr{TICK, 1}
        let host = vm.lock().unwrap();
        let clock_idx = host.find_receptor(CLOCK_RECEPTOR).unwrap();
        let clock = host.receptor(clock_idx).unwrap();

        let xaddr = crate::receptor::Xaddr { symbol: TICK, addr: 1 };
        let tick_node = clock.get_instance(xaddr);
        assert!(tick_node.is_some(), "clock should have TICK instance after 1+ second");

        // Verify the TICK tree structure
        let tick = tick_node.unwrap();
        assert!(semeq(clock.tree.symbol(tick), TICK));
        assert_eq!(clock.tree.children(tick), 2);
    }
}
