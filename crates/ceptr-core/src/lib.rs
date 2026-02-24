//! # Ceptr Core Runtime
//!
//! This crate implements the ceptr runtime: the process execution engine,
//! receptors (coherence contexts), the VMHost container, and the CLI shell.
//!
//! ## Modules
//!
//! - [`process`] — the tree reduction engine that evaluates "run trees".
//!   System processes (IF, ADD_INT, CONCAT_STR, etc.) are reduced in-place,
//!   replacing process nodes with their computed results.
//! - [`receptor`] — receptors are the fundamental unit of computation in
//!   ceptr. Each receptor maintains state as a tree, receives signals, and
//!   defines expectations (pattern-action pairs) that fire when matching
//!   signals arrive.
//! - [`vmhost`] — the Virtual Machine Host manages a collection of
//!   receptors and routes signals between them via a routing table.
//! - [`shell`] — the CLI shell providing interactive commands (time,
//!   receptors, debug, quit) that operate on the VMHost.
//! - [`stream`] — I/O stream abstraction for receptor-to-external communication.
//! - [`protocol`] — protocol definitions and role negotiation.
//! - [`accumulator`] — persistence layer for receptor instances (boot/shutdown).
//! - [`scape`] — indexed key-value store mapping tree hashes to instance addresses.
//! - [`group`] — group communication receptor for managing membership and messaging.
//!
//! Maps from C: `process.c`, `receptor.c`, `vmhost.c`, `shell.c`,
//! `stream.c`, `protocol.c`, `accumulator.c`, `scape.c`, `group.c`.

pub mod process;
pub mod receptor;
pub mod vmhost;
pub mod stream;
pub mod protocol;
pub mod shell;
pub mod accumulator;
pub mod scape;
pub mod group;

/// Format a [`SemanticID`](ceptr_tree::SemanticID) for debug output.
///
/// Returns the human-readable name from `base_defs` when available
/// (e.g. `CLOCK_TELL_TIME`), checks runtime-defined symbols
/// (SYS_RECEPTOR, CLOCK_RECEPTOR), and falls back to the numeric triple
/// (e.g. `(4.1.1)`) for dynamically-defined symbols.
pub(crate) fn fmt_sym(s: ceptr_tree::SemanticID) -> String {
    use ceptr_tree::semantic::semeq;
    if let Some(name) = ceptr_tree::base_defs::base_def_name(s) {
        return name.to_string();
    }
    // Runtime-defined symbols not in base_defs
    if semeq(s, vmhost::SYS_RECEPTOR) { return "SYS_RECEPTOR".to_string(); }
    if semeq(s, vmhost::CLOCK_RECEPTOR) { return "CLOCK_RECEPTOR".to_string(); }
    if semeq(s, vmhost::SHELL_RECEPTOR) { return "SHELL_RECEPTOR".to_string(); }
    format!("({}.{}.{})", s.context, s.semtype, s.id)
}

/// Dump a tree using [`fmt_sym`] for full name resolution.
///
/// Unlike `ceptr_tree::dump::dump_tree` which only resolves base_defs,
/// this version also resolves runtime symbols (SYS_RECEPTOR, CLOCK_RECEPTOR, etc.).
pub(crate) fn dump(tree: &ceptr_tree::Tree, root: ceptr_tree::NodeId) -> String {
    ceptr_tree::dump::tree_to_string(tree, root, &|sid| fmt_sym(sid))
}
