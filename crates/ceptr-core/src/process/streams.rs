//! Stream process reductions: STREAM_READ, STREAM_WRITE, STREAM_ALIVE, STREAM_CLOSE.

use ceptr_tree::{NodeId, Surface};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;
use tracing::debug;

use super::{ReductionContext, ReductionError};

/// STREAM_READ: read from a stream.
///
/// Three paths (matching C process.c:951-1012):
/// - Data available: read and return result (Path A)
/// - Stream alive, no data: set unblocker info, return Block (Path B)
/// - Stream dead: return `DeadStreamRead` error (Path C)
///
/// Maps from process.c:951.
pub(super) fn reduce_stream_read(
    rctx: &mut ReductionContext,
    code: NodeId,
) -> super::ProcessResult {
    use super::ProcessResult;
    use crate::stream::UnblockerInfo;

    let stream_idx = if rctx.tree.children(code) >= 1 {
        match rctx.tree.surface(rctx.tree.child(code, 1)) {
            Surface::Integer(n) => *n as usize,
            _ => 0,
        }
    } else {
        0
    };

    // Check for RESULT_SYMBOL parameter (child 2) to set output type.
    let result_sym = if rctx.tree.children(code) >= 2 {
        let child2 = rctx.tree.child(code, 2);
        if semeq(rctx.tree.symbol(child2), RESULT_SYMBOL) {
            rctx.tree.surface(child2).as_symbol()
        } else {
            LINE
        }
    } else {
        LINE
    };

    if stream_idx == 0 || stream_idx > rctx.streams.len() {
        rctx.tree.morph(code, result_sym, Surface::String(String::new()));
        while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
        return ProcessResult::Done;
    }

    let stream = &mut rctx.streams[stream_idx - 1];

    match stream.read_line() {
        Some(data) => {
            // Path A: data available — return result.
            // C (process.c:959-996)
            let line = String::from_utf8_lossy(&data).to_string();
            debug!(target: "ceptr::stream", "STREAM_READ: stream_idx={}, got {} bytes", stream_idx, line.len());
            rctx.tree.morph(code, result_sym, Surface::String(line));
            while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
            ProcessResult::Done
        }
        None if stream.alive() => {
            // Path B: stream alive but no data yet — block.
            // C (process.c:998-1007): set callback, start read, return Block.
            debug!(target: "ceptr::stream", "STREAM_READ: stream_idx={}, blocking (no data)", stream_idx);
            stream.set_unblocker(UnblockerInfo {
                process_id: 0, // filled in by ProcessQueue::step after Block
                result_symbol: result_sym,
            });
            ProcessResult::Block
        }
        None => {
            // Path C: stream dead — error.
            // C (process.c:1009-1010): return deadStreamReadReductionErr.
            debug!(target: "ceptr::stream", "STREAM_READ: stream_idx={}, dead stream", stream_idx);
            ProcessResult::Error(ReductionError::DeadStreamRead)
        }
    }
}

/// STREAM_WRITE: write all content children to a stream.
///
/// Child 1 is the stream index. Children 2..N are content to write.
/// C (process.c:1014-1028) iterates over all remaining children and
/// writes each via `_t_write`. Returns BOOLEAN success.
///
/// Maps from process.c:1014.
pub(super) fn reduce_stream_write(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    let stream_idx = if rctx.tree.children(code) >= 1 {
        match rctx.tree.surface(rctx.tree.child(code, 1)) {
            Surface::Integer(n) => *n as usize,
            _ => 0,
        }
    } else {
        0
    };

    // Collect data from ALL content children (2..N), not just child 2.
    // C (process.c:1017-1027): iterates remaining children, calls _t_write on each.
    let count = rctx.tree.children(code);
    let mut all_data = Vec::new();
    for i in 2..=count {
        let child = rctx.tree.child(code, i);
        match rctx.tree.surface(child) {
            Surface::String(s) => all_data.extend_from_slice(s.as_bytes()),
            Surface::Integer(n) => all_data.extend_from_slice(n.to_string().as_bytes()),
            Surface::Char(c) => all_data.push(*c),
            _ => {}
        }
    }

    let success = if stream_idx > 0 && stream_idx <= rctx.streams.len() {
        rctx.streams[stream_idx - 1].write(&all_data).is_ok()
    } else {
        false
    };

    debug!(target: "ceptr::stream", "STREAM_WRITE: stream_idx={}, {} bytes, success={}",
        stream_idx, all_data.len(), success);
    rctx.tree.morph(code, BOOLEAN, Surface::Boolean(success));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// STREAM_ALIVE: check if a stream is still active.
///
/// Maps from process.c:1030.
pub(super) fn reduce_stream_alive(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    let stream_idx = if rctx.tree.children(code) >= 1 {
        match rctx.tree.surface(rctx.tree.child(code, 1)) {
            Surface::Integer(n) => *n as usize,
            _ => 0,
        }
    } else {
        0
    };

    let is_alive: bool = if stream_idx > 0 && stream_idx <= rctx.streams.len() {
        rctx.streams[stream_idx - 1].alive()
    } else {
        false
    };

    rctx.tree.morph(code, BOOLEAN, Surface::Boolean(is_alive));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// STREAM_CLOSE: close a stream.
///
/// Maps from process.c:1039.
pub(super) fn reduce_stream_close(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    let stream_idx = if rctx.tree.children(code) >= 1 {
        match rctx.tree.surface(rctx.tree.child(code, 1)) {
            Surface::Integer(n) => *n as usize,
            _ => 0,
        }
    } else {
        0
    };

    if stream_idx > 0 && stream_idx <= rctx.streams.len() {
        debug!(target: "ceptr::stream", "STREAM_CLOSE: stream_idx={}", stream_idx);
        rctx.streams[stream_idx - 1].close();
    }

    rctx.tree.morph(code, BOOLEAN, Surface::Boolean(true));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}
