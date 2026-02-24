//! Miscellaneous process reductions: TRANSCODE, INITIATE_PROTOCOL, MAGIC,
//! MAKE_TIMESTAMP, PARAMETER, PARAM_REF, SIGNAL_REF.

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;
use ceptr_tree::path;

use super::{ReductionContext, ReductionError};
use super::queue::RunContext;

/// Resolve PARAM_REF by following the path into the run tree's params.
pub(super) fn reduce_param_ref(tree: &mut Tree, run_tree: NodeId, code: NodeId) -> Result<(), ReductionError> {
    // PARAM_REF has a TreePath surface pointing into the run tree
    if let Surface::TreePath(ref p) = tree.surface(code).clone() {
        if let Some(target) = path::get_by_path(tree, run_tree, p) {
            let target_sym = tree.symbol(target);
            let target_surface = tree.surface(target).clone();
            // Replace code node with the referenced value
            tree.morph(code, target_sym, target_surface);
            // Clone children from target to code
            let target_children: Vec<NodeId> = (1..=tree.children(target))
                .map(|i| tree.child(target, i))
                .collect();
            for child_id in target_children {
                let cloned = tree.clone_subtree(child_id);
                tree.reparent(cloned, code);
            }
            Ok(())
        } else {
            Err(ReductionError::TreeError(format!("PARAM_REF path not found: {:?}", p)))
        }
    } else {
        Err(ReductionError::TreeError("PARAM_REF must have TreePath surface".into()))
    }
}

/// Resolve SIGNAL_REF by following the path into the incoming signal.
///
/// Maps from C: `SIGNAL_REF` (base_defs:236, process.c).
pub(super) fn reduce_signal_ref(tree: &mut Tree, ctx: &RunContext, code: NodeId) -> Result<(), ReductionError> {
    let signal = ctx.incoming_signal.ok_or_else(|| {
        ReductionError::TreeError("SIGNAL_REF: no incoming signal in context".into())
    })?;

    if let Surface::TreePath(ref p) = tree.surface(code).clone() {
        if let Some(target) = path::get_by_path(tree, signal, p) {
            let target_sym = tree.symbol(target);
            let target_surface = tree.surface(target).clone();
            tree.morph(code, target_sym, target_surface);
            while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
            for i in 1..=tree.children(target) {
                let child_id = tree.child(target, i);
                let cloned = tree.clone_subtree(child_id);
                tree.reparent(cloned, code);
            }
            Ok(())
        } else {
            Err(ReductionError::TreeError(format!("SIGNAL_REF path not found: {:?}", p)))
        }
    } else {
        Err(ReductionError::TreeError("SIGNAL_REF must have TreePath surface".into()))
    }
}

/// PARAMETER: resolve a parameter reference with result-type transformation.
///
/// Maps from process.c:1639-1671.
pub(super) fn reduce_parameter(rctx: &mut ReductionContext, ctx: &RunContext, code: NodeId) -> Result<(), ReductionError> {
    let ref_node = rctx.tree.child(code, 1); // PARAMETER_REFERENCE
    let ref_child = rctx.tree.child(ref_node, 1); // PARAM_PATH or PARAM_LABEL
    let ref_sym = rctx.tree.symbol(ref_child);

    // Resolve the parameter
    let param = if semeq(ref_sym, PARAM_PATH) {
        if let Surface::TreePath(ref p) = rctx.tree.surface(ref_child).clone() {
            path::get_by_path(rctx.tree, ctx.run_tree, p)
                .ok_or_else(|| ReductionError::TreeError(format!(
                    "PARAMETER path not found: {:?}", p
                )))?
        } else {
            return Err(ReductionError::TreeError(
                "PARAM_PATH must have TreePath surface".into(),
            ));
        }
    } else if semeq(ref_sym, PARAM_LABEL) {
        // Look up the label in SemTable to get the symbol, then find it in PARAMS
        let label = match rctx.tree.surface(ref_child) {
            Surface::String(s) => s.clone(),
            _ => return Err(ReductionError::TreeError(
                "PARAM_LABEL must have String surface".into(),
            )),
        };
        let target_sym = if let Some(sem) = rctx.sem_table.as_ref() {
            sem.symbol_for_label(&label).ok_or_else(|| {
                ReductionError::TreeError(format!("PARAM_LABEL not found in SemTable: {}", label))
            })?
        } else {
            return Err(ReductionError::TreeError(
                "PARAM_LABEL requires SemTable for resolution".into(),
            ));
        };
        // Search PARAMS for a child with that symbol
        let params = rctx.tree.child(ctx.run_tree, 2);
        let mut found = None;
        for pi in 1..=rctx.tree.children(params) {
            let p = rctx.tree.child(params, pi);
            if semeq(rctx.tree.symbol(p), target_sym) {
                found = Some(p);
                break;
            }
        }
        found.ok_or_else(|| ReductionError::TreeError(
            format!("PARAM_LABEL '{}' resolved to {:?} but not found in PARAMS", label, target_sym)
        ))?
    } else {
        return Err(ReductionError::TreeError(format!(
            "unknown PARAMETER reference type: {:?}", ref_sym
        )));
    };

    // Get result type
    let result_node = rctx.tree.child(code, 2); // PARAMETER_RESULT
    let result_spec = rctx.tree.child(result_node, 1); // RESULT_VALUE, RESULT_SYMBOL, or RESULT_LABEL
    let result_sym = rctx.tree.symbol(result_spec);

    if semeq(result_sym, RESULT_VALUE) {
        // Clone the parameter value tree as-is
        let cloned = rctx.tree.clone_subtree(param);
        let sym = rctx.tree.symbol(cloned);
        let surf = rctx.tree.surface(cloned).clone();
        rctx.tree.morph(code, sym, surf);
        while rctx.tree.children(code) > 0 {
            rctx.tree.free(rctx.tree.child(code, 1));
        }
        // Reparent children from the clone
        let children: Vec<NodeId> = (1..=rctx.tree.children(cloned))
            .map(|i| rctx.tree.child(cloned, i))
            .collect();
        for c in children {
            let cc = rctx.tree.clone_subtree(c);
            rctx.tree.reparent(cc, code);
        }
        rctx.tree.free(cloned);
    } else if semeq(result_sym, RESULT_SYMBOL) {
        let target_sym = match rctx.tree.surface(result_spec) {
            Surface::Symbol(s) => *s,
            _ => return Err(ReductionError::TreeError(
                "RESULT_SYMBOL must have Symbol surface".into(),
            )),
        };
        let param_sym = rctx.tree.symbol(param);
        rctx.tree.morph(code, target_sym, Surface::Symbol(param_sym));
        while rctx.tree.children(code) > 0 {
            rctx.tree.free(rctx.tree.child(code, 1));
        }
    } else if semeq(result_sym, RESULT_LABEL) {
        let param_sym = rctx.tree.symbol(param);
        // C (process.c:1659-1665): looks up label via _sem_get_label().
        // Try SemTable first for runtime-defined symbols, fall back to fmt_sym.
        let label = if let Some(sem) = rctx.sem_table.as_ref() {
            sem.label_for(param_sym)
                .map(|s| s.to_string())
                .unwrap_or_else(|| crate::fmt_sym(param_sym))
        } else {
            crate::fmt_sym(param_sym)
        };
        rctx.tree.morph(code, ASCII_STR, Surface::String(label));
        while rctx.tree.children(code) > 0 {
            rctx.tree.free(rctx.tree.child(code, 1));
        }
    } else {
        return Err(ReductionError::TreeError(format!(
            "unknown PARAMETER result type: {:?}", result_sym
        )));
    }

    Ok(())
}

/// TRANSCODE: transform semantic types of items.
///
/// Extracts TRANSCODE_PARAMS (target symbol) and TRANSCODE_ITEMS,
/// then calls `p_transcode` for each item. Single results replace
/// the code node; multiple results are wrapped in DISSOLVE.
///
/// Maps from process.c:860-894 (TRANSCODE_ID case).
pub(super) fn reduce_transcode(
    rctx: &mut ReductionContext,
    code: NodeId,
) -> super::ProcessResult {
    use super::ProcessResult;

    if rctx.tree.children(code) < 2 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    // C (process.c:862-870): detach params, extract to_sym, get structure
    let params = rctx.tree.detach(code, 1);
    if rctx.tree.children(params) == 0 {
        rctx.tree.free(params);
        return ProcessResult::Error(ReductionError::TooFewParams);
    }
    let to_node = rctx.tree.detach(params, 1);
    let to_sym = rctx.tree.surface(to_node).as_symbol();
    rctx.tree.free(to_node);
    rctx.tree.free(params);

    // Look up target structure from SemTable
    let to_structure = rctx.sem_table.as_ref()
        .and_then(|sem| sem.get_symbol_structure(to_sym));

    // C (process.c:872-873): items is now child 1 (after params detached)
    let items = rctx.tree.child(code, 1);
    if rctx.tree.children(items) == 0 {
        return ProcessResult::Error(ReductionError::TooFewParams);
    }

    // C (process.c:874-883): transcode each item, collecting results
    let mut results: Vec<NodeId> = Vec::new();
    let mut needs_redo = false;
    while rctx.tree.children(items) > 0 {
        let src = rctx.tree.detach(items, 1);
        match p_transcode(rctx, src, to_sym, to_structure) {
            TranscodeResult::Ok(node) => results.push(node),
            TranscodeResult::Redo(node) => {
                results.push(node);
                needs_redo = true;
            }
            TranscodeResult::Error(e) => return ProcessResult::Error(e),
        }
    }

    // C (process.c:884-892): single result → unwrap; multiple → DISSOLVE
    if results.len() == 1 {
        let x = results.pop().unwrap();
        // Replace code with result
        while rctx.tree.children(code) > 0 {
            rctx.tree.free(rctx.tree.child(code, 1));
        }
        let x_sym = rctx.tree.symbol(x);
        let x_surface = rctx.tree.surface(x).clone();
        rctx.tree.morph(code, x_sym, x_surface);
        // Move children from x to code
        while rctx.tree.children(x) > 0 {
            let child = rctx.tree.detach(x, 1);
            rctx.tree.reparent(child, code);
        }
        rctx.tree.free(x);
        if needs_redo { ProcessResult::ReEval } else { ProcessResult::Done }
    } else {
        // Wrap in DISSOLVE(PARAMS ...)
        while rctx.tree.children(code) > 0 {
            rctx.tree.free(rctx.tree.child(code, 1));
        }
        rctx.tree.morph(code, DISSOLVE, Surface::None);
        let holder = rctx.tree.new_child(code, PARAMS);
        for r in results {
            rctx.tree.reparent(r, holder);
        }
        ProcessResult::ReEval
    }
}

/// Result of a single item transcode.
enum TranscodeResult {
    /// Transcoded successfully, node is a value.
    Ok(NodeId),
    /// Transcoded but result needs further reduction (e.g. defined transcoder).
    Redo(NodeId),
    /// Incompatible conversion.
    Error(ReductionError),
}

/// Look up a defined transcoder process for (src_sym → to_sym).
///
/// Maps from `_p_get_transcoder` (process.c:82-105).
fn get_transcoder(
    sem: &ceptr_tree::semantic::SemTable,
    src_sym: SemanticID,
    to_sym: SemanticID,
) -> Option<SemanticID> {
    // Hard-coded dispatch table matching C's _p_get_transcoder
    if semeq(src_sym, HTTP_RESPONSE) && semeq(to_sym, LINES) {
        return Some(http_response_2_lines);
    }
    if semeq(src_sym, CONTENT_TYPE) && semeq(to_sym, LINE) {
        return Some(content_type_2_line);
    }
    if semeq(src_sym, ASCII_CHARS) && semeq(to_sym, HTTP_REQUEST) {
        return Some(ascii_chars_2_http_req);
    }
    // Structure-based dispatch
    let src_s = sem.get_symbol_structure(src_sym)?;
    let to_s = sem.get_symbol_structure(to_sym)?;
    if semeq(src_s, DATE) && semeq(to_s, CSTRING) {
        return Some(date2usshortdate);
    }
    if semeq(src_s, TIME) && semeq(to_s, CSTRING) {
        return Some(time2shortime);
    }
    None
}

/// Transcode a single source node to the target symbol/structure.
///
/// Returns the transcoded node (caller must free src if needed).
///
/// Maps from `_p_transcode` (process.c:107-277).
fn p_transcode(
    rctx: &mut ReductionContext,
    src: NodeId,
    to_sym: SemanticID,
    to_structure: Option<SemanticID>,
) -> TranscodeResult {
    let src_sym = rctx.tree.symbol(src);

    // C (process.c:113-116): identity check
    if semeq(to_sym, src_sym) {
        return TranscodeResult::Ok(src);
    }

    // C (process.c:118-126): defined transcoder dispatch
    if let Some(ref sem) = rctx.sem_table {
        if let Some(transcoder) = get_transcoder(sem, src_sym, to_sym) {
            // Wrap src in a process call: (transcoder src)
            let x = rctx.tree.new_root(transcoder);
            rctx.tree.reparent(src, x);
            return TranscodeResult::Redo(x);
        }
    }

    // C (process.c:129): built-in transcodings for built-in structures
    let src_structure = rctx.sem_table.as_ref()
        .and_then(|sem| sem.get_symbol_structure(src_sym));

    // C (process.c:130-134): same structure, different symbol → re-symbol
    if let (Some(src_s), Some(to_s)) = (src_structure, to_structure) {
        if semeq(to_s, src_s) {
            let surface = rctx.tree.surface(src).clone();
            rctx.tree.morph(src, to_sym, surface);
            return TranscodeResult::Ok(src);
        }
    }

    // Dispatch on target structure
    let to_s = to_structure.unwrap_or_else(|| SemanticID::new(0, ceptr_tree::semantic::SEM_TYPE_STRUCTURE, 0));

    // C (process.c:135-139): → INTEGER
    if semeq(to_s, INTEGER) {
        if let Some(src_s) = src_structure {
            if semeq(src_s, CSTRING) {
                let s = rctx.tree.surface(src).as_str();
                let val = s.parse::<i32>().unwrap_or(0);
                let x = rctx.tree.new_root(to_sym);
                *rctx.tree.surface_mut(x) = Surface::Integer(val);
                rctx.tree.free(src);
                return TranscodeResult::Ok(x);
            }
        }
        rctx.tree.free(src);
        return TranscodeResult::Error(ReductionError::IncompatibleType);
    }

    // C (process.c:141-152): → ASCII_CHARS
    if semeq(to_sym, ASCII_CHARS) {
        if let Some(src_s) = src_structure {
            if semeq(src_s, CSTRING) {
                let s = rctx.tree.surface(src).as_str().to_string();
                let x = rctx.tree.new_root(ASCII_CHARS);
                for ch in s.bytes() {
                    let c = rctx.tree.new_child(x, ASCII_CHAR);
                    *rctx.tree.surface_mut(c) = Surface::Char(ch);
                }
                rctx.tree.free(src);
                return TranscodeResult::Ok(x);
            }
        }
        rctx.tree.free(src);
        return TranscodeResult::Error(ReductionError::IncompatibleType);
    }

    // C (process.c:154-198): → CSTRING
    if semeq(to_s, CSTRING) {
        if let Some(src_s) = src_structure {
            // C (process.c:155-159): INTEGER → CSTRING
            if semeq(src_s, INTEGER) {
                let val = rctx.tree.surface(src).as_int();
                let x = rctx.tree.new_root(to_sym);
                *rctx.tree.surface_mut(x) = Surface::String(val.to_string());
                rctx.tree.free(src);
                return TranscodeResult::Ok(x);
            }
            // C (process.c:160-163): FLOAT → CSTRING
            if semeq(src_s, FLOAT) {
                let val = rctx.tree.surface(src).as_float();
                let x = rctx.tree.new_root(to_sym);
                *rctx.tree.surface_mut(x) = Surface::String(format!("{:.6}", val));
                rctx.tree.free(src);
                return TranscodeResult::Ok(x);
            }
            // C (process.c:165-169): CHAR → CSTRING
            if semeq(src_s, CHAR) {
                let ch = match rctx.tree.surface(src) {
                    Surface::Char(c) => *c,
                    _ => 0,
                };
                let x = rctx.tree.new_root(to_sym);
                *rctx.tree.surface_mut(x) = Surface::String(String::from(ch as char));
                rctx.tree.free(src);
                return TranscodeResult::Ok(x);
            }
        }

        // C (process.c:171-197): structure-recursive for optionality structures
        if let Some(ref sem) = rctx.sem_table {
            if let Some(src_s) = src_structure {
                let is_optional = is_optionality_structure(rctx.tree, sem, src_s);
                if is_optional {
                    if rctx.tree.children(src) == 0 {
                        // Empty optionality → empty string
                        let x = rctx.tree.new_root(to_sym);
                        *rctx.tree.surface_mut(x) = Surface::String(String::new());
                        rctx.tree.free(src);
                        return TranscodeResult::Ok(x);
                    }
                    // C (process.c:182-195): DISSOLVE(LINES(transcoded children...))
                    let x = rctx.tree.new_root(DISSOLVE);
                    let lines = rctx.tree.new_child(x, LINES);
                    while rctx.tree.children(src) > 0 {
                        let k = rctx.tree.detach(src, 1);
                        match p_transcode(rctx, k, to_sym, to_structure) {
                            TranscodeResult::Ok(r) | TranscodeResult::Redo(r) => {
                                rctx.tree.reparent(r, lines);
                            }
                            TranscodeResult::Error(e) => {
                                rctx.tree.free(src);
                                rctx.tree.free(x);
                                return TranscodeResult::Error(e);
                            }
                        }
                    }
                    rctx.tree.free(src);
                    return TranscodeResult::Redo(x);
                }
            }
        }

        // C (process.c:197): fallback — serialize to string via surface conversion
        let surface = transcode_surface(rctx.tree.surface(src));
        let x = rctx.tree.new_root(to_sym);
        *rctx.tree.surface_mut(x) = surface;
        rctx.tree.free(src);
        return TranscodeResult::Ok(x);
    }

    // C (process.c:200-270): structure-matching conversions for list types
    if let Some(ref sem) = rctx.sem_table {
        if let (Some(src_s), Some(to_s)) = (src_structure, to_structure) {
            let src_list_element = get_simple_list_element(rctx.tree, sem, src_s);
            let to_list_element = get_simple_list_element(rctx.tree, sem, to_s);

            if let Some(to_elem_sym) = to_list_element {
                let to_elem_structure = sem.get_symbol_structure(to_elem_sym);
                if src_list_element.is_some() {
                    // C (process.c:225-242): both are simple lists → transcode elements
                    let x = rctx.tree.new_root(to_sym);
                    let mut redo = false;
                    while rctx.tree.children(src) > 0 {
                        let m = rctx.tree.detach(src, 1);
                        match p_transcode(rctx, m, to_elem_sym, to_elem_structure) {
                            TranscodeResult::Ok(r) => {
                                rctx.tree.reparent(r, x);
                            }
                            TranscodeResult::Redo(r) => {
                                rctx.tree.reparent(r, x);
                                redo = true;
                            }
                            TranscodeResult::Error(e) => {
                                rctx.tree.free(src);
                                rctx.tree.free(x);
                                return TranscodeResult::Error(e);
                            }
                        }
                    }
                    rctx.tree.free(src);
                    return if redo { TranscodeResult::Redo(x) } else { TranscodeResult::Ok(x) };
                } else {
                    // C (process.c:244-263): singleton into list
                    let singleton = if semeq(src_sym, to_elem_sym) {
                        src
                    } else {
                        match p_transcode(rctx, src, to_elem_sym, to_elem_structure) {
                            TranscodeResult::Ok(r) | TranscodeResult::Redo(r) => r,
                            TranscodeResult::Error(e) => return TranscodeResult::Error(e),
                        }
                    };
                    let x = rctx.tree.new_root(to_sym);
                    rctx.tree.reparent(singleton, x);
                    return TranscodeResult::Ok(x);
                }
            }
        }
    }

    // Fallback: when no structure info available, try surface-based conversion.
    // This handles cases where SemTable is not available (e.g. simple tests).
    // For compound nodes with children, concatenate child surface values.
    if rctx.tree.children(src) > 0 {
        let mut parts: Vec<String> = Vec::new();
        for i in 1..=rctx.tree.children(src) {
            let child = rctx.tree.child(src, i);
            match rctx.tree.surface(child) {
                Surface::Integer(n) => parts.push(n.to_string()),
                Surface::Integer64(n) => parts.push(n.to_string()),
                Surface::Float(f) => parts.push(f.to_string()),
                Surface::String(s) => parts.push(s.clone()),
                Surface::Char(c) => parts.push(String::from(*c as char)),
                _ => {}
            }
        }
        let x = rctx.tree.new_root(to_sym);
        *rctx.tree.surface_mut(x) = Surface::String(parts.join("-"));
        rctx.tree.free(src);
        return TranscodeResult::Ok(x);
    }

    let surface = transcode_surface(rctx.tree.surface(src));
    let x = rctx.tree.new_root(to_sym);
    *rctx.tree.surface_mut(x) = surface;
    rctx.tree.free(src);
    TranscodeResult::Ok(x)
}

/// Check if a structure is an optionality type (ZERO_OR_MORE, ONE_OR_MORE, ZERO_OR_ONE).
///
/// Maps from process.c:175-179 — checks if the structure's definition
/// symbol is not NULL_SYMBOL.
fn is_optionality_structure(
    tree: &Tree,
    sem: &ceptr_tree::semantic::SemTable,
    structure: SemanticID,
) -> bool {
    let store = match sem.stores.get(structure.context as usize) {
        Some(s) => s,
        None => return false,
    };
    let def_node = match store.structure_defs.get(&structure) {
        Some(&n) => n,
        None => return false,
    };
    let def_sym = tree.symbol(def_node);
    semeq(def_sym, STRUCTURE_ZERO_OR_MORE) ||
    semeq(def_sym, STRUCTURE_ONE_OR_MORE) ||
    semeq(def_sym, STRUCTURE_ZERO_OR_ONE)
}

/// Get the element symbol of a simple list structure (*X, +X, ?X).
///
/// Returns `Some(element_symbol)` if the structure is a simple list with
/// a single STRUCTURE_SYMBOL child, `None` otherwise.
///
/// Maps from process.c:206-221 (simple list detection).
fn get_simple_list_element(
    tree: &Tree,
    sem: &ceptr_tree::semantic::SemTable,
    structure: SemanticID,
) -> Option<SemanticID> {
    let store = sem.stores.get(structure.context as usize)?;
    let def_node = *store.structure_defs.get(&structure)?;
    let def_sym = tree.symbol(def_node);
    let is_list = semeq(def_sym, STRUCTURE_ZERO_OR_MORE) ||
                  semeq(def_sym, STRUCTURE_ONE_OR_MORE) ||
                  semeq(def_sym, STRUCTURE_ZERO_OR_ONE);
    if !is_list || tree.children(def_node) != 1 {
        return None;
    }
    let child = tree.child(def_node, 1);
    if semeq(tree.symbol(child), STRUCTURE_SYMBOL) {
        Some(tree.surface(child).as_symbol())
    } else {
        None
    }
}

/// Convert a surface value to its string representation for TRANSCODE.
///
/// Maps from C's built-in sprintf-based conversions (process.c:155-169).
fn transcode_surface(surface: &Surface) -> Surface {
    match surface {
        Surface::Integer(n) => Surface::String(n.to_string()),
        Surface::Integer64(n) => Surface::String(n.to_string()),
        Surface::Float(f) => Surface::String(f.to_string()),
        Surface::Char(c) => Surface::String(String::from(*c as char)),
        Surface::Boolean(b) => Surface::String(if *b { "1" } else { "0" }.into()),
        Surface::String(s) => Surface::String(s.clone()),
        Surface::Symbol(s) => Surface::String(format!("({},{},{})", s.context, s.semtype, s.id)),
        Surface::None => Surface::String(String::new()),
        Surface::Bytes(b) => Surface::String(String::from_utf8_lossy(b).to_string()),
        Surface::TreePath(p) => Surface::String(format!("{:?}", p)),
    }
}

/// INITIATE_PROTOCOL: initiate the first step of a protocol.
///
/// Detaches protocol, interaction, and bindings from code, looks up the
/// protocol definition, builds a RUN_TREE from the INITIATE action, and
/// returns it as `ProcessResult::Pushed` for execution as a child context.
///
/// Maps from process.c:1211 (INITIATE_PROTOCOL_ID case).
pub(super) fn reduce_initiate_protocol(
    rctx: &mut ReductionContext,
    code: NodeId,
) -> super::ProcessResult {
    if rctx.tree.children(code) < 3 {
        return super::ProcessResult::Error(ReductionError::TooFewParams);
    }

    // C: detach protocol, interaction, bindings from code
    let protocol_node = rctx.tree.child(code, 1);
    let protocol_sym = rctx.tree.surface(protocol_node).as_symbol();
    let interaction_node = rctx.tree.child(code, 2);
    let interaction_sym = rctx.tree.surface(interaction_node).as_symbol();
    let bindings_node = rctx.tree.child(code, 3);

    // Look up protocol definition from SemTable (or fail)
    let protocol_def = if let Some(ref sem) = rctx.sem_table {
        sem.get_protocol_def(protocol_sym)
    } else {
        None
    };

    let protocol_def = match protocol_def {
        Some(def) => def,
        None => {
            // No protocol def found in SemTable — fall back to building
            // a simple run tree from the bindings alone.
            let sem_map = crate::protocol::bindings_to_sem_map(rctx.tree, bindings_node);

            // Build flat bindings list
            let map_count = rctx.tree.children(sem_map);
            let mut flat_bindings: Vec<(SemanticID, SemanticID)> = Vec::new();
            for i in 1..=map_count {
                let link = rctx.tree.child(sem_map, i);
                if rctx.tree.children(link) >= 2 {
                    let ref_node = rctx.tree.child(link, 1);
                    let rv_node = rctx.tree.child(link, 2);
                    let ref_sym = rctx.tree.surface(ref_node).as_symbol();
                    if rctx.tree.children(rv_node) > 0 {
                        let actual = rctx.tree.child(rv_node, 1);
                        let actual_sym = rctx.tree.surface(actual).as_symbol();
                        flat_bindings.push((ref_sym, actual_sym));
                    }
                }
            }

            // Replace code node with sem_map result (legacy behavior)
            rctx.tree.morph(code, REDUCTION_ERROR_SYMBOL, Surface::Integer(0));
            while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
            rctx.tree.reparent(sem_map, code);
            return super::ProcessResult::Done;
        }
    };

    // Full pipeline: use initiate_full to build the RUN_TREE
    let included_defs = std::collections::HashMap::new();
    let result = crate::protocol::initiate_full(
        rctx.tree,
        protocol_def,
        interaction_sym,
        Some(bindings_node),
        &included_defs,
    );

    match result {
        Some((run_tree, _sem_map)) => {
            // C (process.c:1213-1219): free protocol and interaction nodes,
            // replace code with NOOP, set err = redoReduction.
            rctx.tree.morph(code, NOOP, Surface::None);
            while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }

            // Return Pushed to create a child context for the run tree
            super::ProcessResult::Pushed(run_tree)
        }
        None => {
            super::ProcessResult::Error(ReductionError::UnknownProcess(interaction_sym))
        }
    }
}

/// Magic operation constants matching C enum `MagicProcesses`.
pub(super) const MAGIC_RECEPTORS: i32 = 0;
pub(super) const MAGIC_QUIT: i32 = 1;
pub(super) const MAGIC_DEBUG: i32 = 2;

/// MAGIC: meta-operations for the runtime.
///
/// Maps from process.c:1252 (MAGIC_ID case).
pub(super) fn reduce_magic(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    let magic_type = match rctx.tree.surface(code) {
        Surface::Integer(n) => *n,
        _ => 0,
    };

    let result_str = match magic_type {
        MAGIC_RECEPTORS => {
            // Build receptor list from instances.
            // C (process.c:1255-1274): iterates G_vm->routing_table.
            // In Rust, we list the instance store keys as a simple representation.
            let mut s = String::new();
            for (sym, instances) in rctx.instances.iter() {
                let count = instances.iter().filter(|i| i.is_some()).count();
                if count > 0 {
                    if !s.is_empty() { s.push(' '); }
                    s.push_str(&format!("{}.{}.{}:{}", sym.context, sym.semtype, sym.id, count));
                }
            }
            if s.is_empty() { s = "no receptors".to_string(); }
            s
        }
        MAGIC_DEBUG => {
            // Toggle debug flag.
            // C (process.c:1277-1284): toggles D_SIGNALS debug.
            rctx.debug_on = !rctx.debug_on;
            if rctx.debug_on {
                "debugging enabled".to_string()
            } else {
                "debugging disabled".to_string()
            }
        }
        MAGIC_QUIT => {
            // Set quit flag.
            // C (process.c:1287-1289): __r_kill(G_vm->r).
            rctx.quit_requested = true;
            "quit".to_string()
        }
        _ => {
            "blorp!".to_string()
        }
    };

    rctx.tree.morph(code, LINE, Surface::String(result_str));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// MAKE_TIMESTAMP: build a TICK tree with the current time.
///
/// Maps from C: `__r_make_timestamp` (receptor.c:1271).
pub(super) fn reduce_make_timestamp(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    // Convert to calendar components (UTC)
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

    // Morph code node into TICK and build children
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
    tree.morph(code, TICK, Surface::None);
    let today = tree.new_child(code, TODAY);
    tree.new_int(today, YEAR, year);
    tree.new_int(today, MONTH, m);
    tree.new_int(today, DAY, d);
    let now = tree.new_child(code, NOW);
    tree.new_int(now, HOUR, hour);
    tree.new_int(now, MINUTE, minute);
    tree.new_int(now, SECOND, second);

    Ok(())
}
