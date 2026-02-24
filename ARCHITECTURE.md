# Ceptr-rs Architecture

This document describes the architecture of the Rust implementation of Ceptr.

## Overview

Ceptr-rs is a Rust rewrite of the [original C implementation](https://github.com/zippy/ceptr). It is organized as a Cargo workspace with three library crates and one binary crate.

```
ceptr-rs/
├── src/main.rs              # CLI binary (ceptr)
├── defs/base_defs           # Semantic definition DSL (shared with C)
└── crates/
    ├── ceptr-tree/          # Semantic trees, paths, serialization
    ├── ceptr-semtrex/       # Semantic tree regular expressions
    └── ceptr-core/          # VMHost, receptors, processes, shell
```

## Crate Dependency Graph

```
ceptr (binary)
  └── ceptr-core
        └── ceptr-tree

ceptr-semtrex
  └── ceptr-tree
```

## Crates

### ceptr-tree

The foundational crate. Provides:

- **`Tree`** — Arena-allocated semantic tree. All nodes live in a single `Vec<Option<Node>>` with a free-list for reuse. Nodes are referenced by opaque `NodeId` handles (cheap `Copy` wrappers around `usize`). Child indices are 1-based, matching the C convention.
- **`SemanticID`** — The universal identifier `(context, semtype, id)`. Type aliases `Symbol`, `Structure`, `Process`, and `Protocol` all resolve to `SemanticID`.
- **`Surface`** — Enum of node payloads: `None`, `Integer`, `Integer64`, `Float`, `Char`, `Boolean`, `String`, `Symbol`, `TreePath`.
- **`path`** — Tree-path operations: `get_by_path`, `get_path`, `path_walk` (depth-first traversal), `sprint_path`.
- **`SemTable`** — Runtime semantic definition repository mapping contexts, labels, and IDs.
- **`base_defs`** (generated) — Constants for all built-in symbols, structures, and processes. Generated at build time by `build.rs` from `defs/base_defs`.
- **`serialize`** — Tree serialization/deserialization.

### ceptr-semtrex

Semantic tree regular expressions — pattern matching on tree structure and values.

- **`fsa`** — Compiles semtrex trees into finite state automata for matching.
- **`matcher`** — `t_match` / `t_matchr` — runs the FSA against a data tree, with optional group capture (`MatchResult`, `MatchGroup`).
- **`parser`** — `parse_semtrex` / `dump_semtrex` — converts between the text semtrex notation (e.g. `/A/(B*,C)`) and semtrex trees.
- **`replace`** — `stx_replace`, `embody_from_match` — tree rewriting driven by semtrex match results.

### ceptr-core

High-level runtime components:

- **`VMHost`** — Virtual machine host. Manages a collection of receptors, a routing table mapping addresses to receptors, and an active set. Routes signals between receptors.
- **`Receptor`** — The fundamental unit of computation. Each receptor has a semantic identity, a state tree (flux, expectations, signals), and can receive/deliver signals and define expectations (pattern-action pairs via semtrex).
- **`process`** — Run-tree reduction engine. Reduces process trees in-place: `IF`, `DO`, arithmetic (`ADD_INT`, `SUB_INT`, `MULT_INT`, `DIV_INT`, `MOD_INT`), comparisons (`EQ_INT`, `LT_INT`, `GT_INT`, etc.), `CONCAT_STR`, `EQ_SYM`, `PARAM_REF`, `NOOP`.
- **`shell`** — Interactive CLI shell with commands: `time`, `receptors`, `debug`, `quit`, `help`.
- **`stream`** — I/O stream abstraction (stub, planned for later).
- **`protocol`** — Protocol definitions and role negotiation (stub, planned for later).

## Key Concepts

### Semantic Trees

All data in Ceptr is represented as semantic trees. Every node carries a `SemanticID` (its symbol) and an optional `Surface` (its data payload). Trees are the universal data structure — code, data, signals, patterns, and state are all trees.

### SemanticID

A triple `(context, semtype, id)` that uniquely identifies any semantic element:
- **context** — which definition context (SYS, TEST, CLOCK, INTERNET, etc.)
- **semtype** — the kind: Structure (1), Symbol (2), Process (3), Receptor (4), Protocol (5)
- **id** — numeric identifier within the context and type

### Base Definitions

The file `defs/base_defs` contains the DSL that defines all built-in semantic elements (structures, symbols, processes, protocols). The `ceptr-tree` build script (`build.rs`) parses this DSL and generates Rust constants, enums, and lookup functions. This file is shared with (and originated from) the C implementation.

### Receptors and Signals

A receptor is a coherence context: it receives signals, matches them against expectations (semtrex patterns), and executes actions. The VMHost manages multiple receptors and routes signals between them via a routing table.

### Process Reduction

Processes are represented as trees ("run trees") where nodes are process invocations. The reduction engine walks the tree bottom-up, replacing process nodes with their computed results until only values remain.

### Semtrex (Semantic Tree Regular Expressions)

Semtrex extends regular expression concepts to trees. Operators include:
- Symbol literals and negation
- Sequences (`,`), alternation (`|`), negation (`~`)
- Quantifiers: `*` (zero-or-more), `+` (one-or-more), `?` (zero-or-one)
- Descend (`/`) and walk (`%`) for tree traversal
- Value literals for matching node surfaces
- Groups (`<>`) for capturing matched subtrees

## Mapping from C

Each Rust module maps to its C counterpart. Comments throughout the codebase reference the original C functions and spec files (e.g., `// Maps from _t_new_root (tree.c:160)`). The test suite mirrors the C spec tests to ensure behavioral equivalence.
