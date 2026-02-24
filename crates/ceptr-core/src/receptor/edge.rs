use std::time::{SystemTime, UNIX_EPOCH};

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;

use super::Receptor;

impl Receptor {
    // === Edge Receptor / Stream Bridge ===

    /// Add a stream to the receptor, returning its index.
    ///
    /// The index can be used with STREAM_READ/STREAM_WRITE processes.
    pub fn add_stream(&mut self, stream: crate::stream::Stream) -> usize {
        let idx = self.streams.len();
        self.streams.push(stream);
        idx
    }

    /// Get the number of streams attached to this receptor.
    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    /// Get a reference to a stream by index.
    pub fn stream(&self, idx: usize) -> Option<&crate::stream::Stream> {
        self.streams.get(idx)
    }

    /// Get a mutable reference to a stream by index.
    pub fn stream_mut(&mut self, idx: usize) -> Option<&mut crate::stream::Stream> {
        self.streams.get_mut(idx)
    }

    // === Process Queue Integration ===

    /// Add a run tree to the receptor's process queue.
    ///
    /// Returns the context ID for tracking/wakeup.
    pub fn add_process(&mut self, run_tree: NodeId) -> usize {
        self.process_queue.add(&self.tree, run_tree)
    }

    /// Step all processes in the queue by one tick.
    ///
    /// Creates a ReductionContext from disjoint fields (excluding
    /// process_queue), then steps the queue.
    ///
    /// Returns the state of the stepped context, or None if queue is empty.
    pub fn step_processes(&mut self) -> Option<crate::process::RunState> {
        let expectations = self.expectations();
        let ctx = self.symbol.context;
        let mut rctx = crate::process::ReductionContext {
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
        };
        self.process_queue.step(&mut rctx)
    }

    /// Run all processes in the queue to completion.
    ///
    /// Returns Ok(()) when all processes are done, or the first error.
    pub fn reduce_all_processes(&mut self) -> Result<(), crate::process::ReductionError> {
        let expectations = self.expectations();
        let ctx = self.symbol.context;
        let mut rctx = crate::process::ReductionContext {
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
        };
        self.process_queue.reduce_all(&mut rctx)
    }

    /// Get the number of active processes in the queue.
    pub fn active_process_count(&self) -> usize {
        self.process_queue.active_count()
    }

    /// Get the number of completed processes in the queue.
    pub fn completed_process_count(&self) -> usize {
        self.process_queue.completed_count()
    }

    /// Set up a reader that loops reading from a stream and sends data
    /// to a target receptor.
    ///
    /// Builds and queues a run tree containing:
    /// ```text
    /// (RUN_TREE
    ///   [CONVERSE (SCOPE]?   ; if conversation=true
    ///     (ITERATE (PARAMS)
    ///       (STREAM_ALIVE stream_idx)
    ///       (SAY (TO_ADDRESS:to) (ASPECT_IDENT:aspect) (CARRIER:carrier)
    ///         (STREAM_READ stream_idx (RESULT_SYMBOL:result_symbol))))
    ///   [))]?                ; close SCOPE + CONVERSE
    ///   (PARAMS))
    /// ```
    ///
    /// `stream_idx` is the 1-based index into the receptor's stream table.
    ///
    /// Returns the context ID of the queued process.
    ///
    /// Maps from `_r_addReader` (receptor.c:1114).
    pub fn add_reader(
        &mut self,
        stream_idx: usize,
        to: SemanticID,
        aspect: SemanticID,
        carrier: SemanticID,
        result_symbol: SemanticID,
        conversation: bool,
    ) -> usize {
        let rt = self.tree.new_root(RUN_TREE);

        // Build the iterate code, optionally wrapped in CONVERSE/SCOPE
        let iterate_parent = if conversation {
            let conv = self.tree.new_child(rt, CONVERSE);
            let scope = self.tree.new_child(conv, SCOPE);
            self.tree.new_child(scope, ITERATE)
        } else {
            self.tree.new_child(rt, ITERATE)
        };

        // ITERATE children: (PARAMS) (STREAM_ALIVE idx) (SAY ...)
        self.tree.new_child(iterate_parent, PARAMS);

        let alive_node = self.tree.new_child(iterate_parent, STREAM_ALIVE);
        self.tree.new_int(alive_node, EDGE_STREAM, stream_idx as i32);

        let say = self.tree.new_child(iterate_parent, SAY);
        self.tree.new_symbol(say, TO_ADDRESS, to);
        self.tree.new_symbol(say, ASPECT_IDENT, aspect);
        self.tree.new_symbol(say, CARRIER, carrier);

        let read = self.tree.new_child(say, STREAM_READ);
        self.tree.new_int(read, EDGE_STREAM, stream_idx as i32);
        self.tree.new_symbol(read, RESULT_SYMBOL, result_symbol);

        // Run tree params (empty)
        self.tree.new_child(rt, PARAMS);

        self.process_queue.add(&self.tree, rt)
    }

    /// Set up a writer that listens for signals on an aspect and writes
    /// matched data to a stream.
    ///
    /// Registers an expectation with a `SEMTREX_SYMBOL_ANY` pattern on the
    /// given aspect.  When a signal matches, the action writes the signal's
    /// body content to the stream.
    ///
    /// `stream_idx` is the 1-based index into the receptor's stream table.
    ///
    /// Maps from `_r_addWriter` (receptor.c:1149).
    pub fn add_writer(
        &mut self,
        stream_idx: usize,
        _aspect: SemanticID,
        carrier: SemanticID,
    ) {
        // Pattern: match any symbol
        let pattern = self.tree.new_root(PATTERN);
        self.tree.new_child(pattern, SEMTREX_SYMBOL_ANY);

        // Action: echo to stream (STREAM_WRITE with PARAM_REF to signal body)
        let action = self.tree.new_root(ACTION);
        let write_code = self.tree.new_child(action, STREAM_WRITE);
        self.tree.new_int(write_code, EDGE_STREAM, stream_idx as i32);
        // PARAM_REF pointing to signal body: path /2/1 → PARAMS child 1
        let pref = self.tree.new_child(write_code, PARAM_REF);
        *self.tree.surface_mut(pref) = Surface::TreePath(vec![2, 1]);

        self.add_expectation(carrier, pattern, action);
    }
}

/// Result of evaluating an expectation's end conditions.
///
/// Maps from C: `evaluateEndCondition` (receptor.c:597).
#[derive(Debug, Clone, Copy)]
pub struct EndConditionResult {
    /// Whether the expectation should be removed after this evaluation.
    pub cleanup: bool,
    /// Whether the expectation should be allowed to fire.
    pub allow: bool,
}

/// Evaluate the end conditions of an expectation.
///
/// Checks COUNT (repetitions), TIMEOUT_AT, and UNLIMITED conditions.
/// Returns whether the expectation should fire and/or be cleaned up.
///
/// Maps from C: `evaluateEndCondition` (receptor.c:597).
pub fn evaluate_end_condition(tree: &mut Tree, ec: NodeId) -> EndConditionResult {
    let mut result = EndConditionResult { cleanup: false, allow: false };

    let mut k = tree.children(ec) as i32;
    // Empty END_CONDITIONS means unlimited — always allow
    if k == 0 {
        return EndConditionResult { cleanup: false, allow: true };
    }
    while k >= 1 {
        let c = tree.child(ec, k as usize);
        let sym = tree.symbol(c);

        if semeq(sym, REPETITIONS) {
            let count = tree.surface(c).as_int();
            if count <= 1 { result.cleanup = true; }
            if count >= 1 { result.allow = true; }
            // Decrement the count
            *tree.surface_mut(c) = Surface::Integer(count - 1);
            break; // COUNT is final, even if there's a timeout
        } else if semeq(sym, TIMEOUT_AT) {
            // Extract date/time from TIMEOUT_AT children:
            // (TIMEOUT_AT (TODAY (YEAR:y)(MONTH:m)(DAY:d)) (NOW (HOUR:h)(MINUTE:min)(SECOND:s)))
            if tree.children(c) >= 2 {
                let td = tree.child(c, 1); // TODAY
                let nw = tree.child(c, 2); // NOW

                if tree.children(td) >= 3 && tree.children(nw) >= 3 {
                    let year = tree.surface(tree.child(td, 1)).as_int();
                    let month = tree.surface(tree.child(td, 2)).as_int();
                    let day = tree.surface(tree.child(td, 3)).as_int();
                    let hour = tree.surface(tree.child(nw, 1)).as_int();
                    let minute = tree.surface(tree.child(nw, 2)).as_int();
                    let second = tree.surface(tree.child(nw, 3)).as_int();

                    // Compare with current UTC time
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default();
                    let secs = now.as_secs();
                    // Simple date comparison: convert both to comparable tuples
                    // Get current UTC date/time components from epoch seconds
                    let cur_secs = secs % 60;
                    let cur_mins = (secs / 60) % 60;
                    let cur_hours = (secs / 3600) % 24;
                    let days_since_epoch = secs / 86400;
                    // Approximate year/month/day from days since epoch
                    let (cur_year, cur_month, cur_day) = days_to_ymd(days_since_epoch);

                    // The C code checks if any field of timeout is > current
                    // This is a simplified comparison using tuples
                    let timeout_tuple = (year, month, day, hour, minute, second);
                    let current_tuple = (cur_year, cur_month, cur_day,
                                        cur_hours as i32, cur_mins as i32, cur_secs as i32);

                    if timeout_tuple > current_tuple {
                        result.allow = true;
                    }
                    result.cleanup = !result.allow;
                }
            }
        } else if semeq(sym, UNLIMITED) {
            result.allow = true;
        }

        k -= 1;
    }

    result
}

/// Convert days since Unix epoch to (year, month, day).
pub(super) fn days_to_ymd(days: u64) -> (i32, i32, i32) {
    // Simplified Gregorian calendar calculation
    let mut y = 1970i32;
    let mut remaining = days as i64;

    loop {
        let days_in_year = if is_leap(y) { 366 } else { 365 };
        if remaining < days_in_year {
            break;
        }
        remaining -= days_in_year;
        y += 1;
    }

    let months = if is_leap(y) {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };

    let mut m = 1i32;
    for &dm in &months {
        if remaining < dm {
            break;
        }
        remaining -= dm;
        m += 1;
    }

    (y, m, remaining as i32 + 1)
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// Create a stream edge receptor for bridging streams to signals.
///
/// A stream edge receptor serves as a boundary element that converts
/// between stream I/O and the receptor signal protocol. Readers on
/// the edge receptor loop-read from streams and SAY the data as signals;
/// writers listen for signals and echo them to streams.
///
/// Maps from `_r_makeStreamEdgeReceptor` (receptor.c:1075).
pub fn make_stream_edge_receptor() -> Receptor {
    Receptor::new(SemanticID::new(
        STREAM_EDGE_CONTEXT as u32,
        ceptr_tree::semantic::SEM_TYPE_RECEPTOR,
        0,
    ))
}

/// The stream edge receptor context ID.
///
/// Maps from `STREAM_EDGE_CONTEXT` (base_defs.h).
const STREAM_EDGE_CONTEXT: usize = 5;
