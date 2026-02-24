# Ceptr C→Rust Port

## Goal

**FULL PORT** of the C codebase's functionality, behavior, and *processing model*.
No short-cuts.

## What "Port" Means

A port is NOT "produce the same output through any means." A port means the
Rust code uses **the same processing model** as the C code:

- If C flows data through signals between receptors, Rust must too.
  Do NOT substitute a synchronous function call.
- If C uses ITERATE + STREAM_READ + SAY to read from stdin and signal a
  receptor, Rust must too. Do NOT substitute a Rust loop with `println!`.
- If C creates edge receptors to bridge streams to signals, Rust must too.
  Do NOT read/write streams directly from shell code.
- If C uses INITIATE_PROTOCOL to begin an interaction, Rust must too.
  Do NOT call the target receptor's methods directly.
- If C routes signals through the VMHost processing thread, Rust must too.
  Do NOT process signals synchronously inside `send_request()`.

**The ceptr processing model IS the product.** The tree, the signals, the
receptors, the expectations, the protocols, the process reductions — these
are not implementation details to be optimized away. They are the thing
being ported.

## Ground Truth: The C Binary

Before marking any system-level feature "complete," **run the C binary and
compare**:

1. Build C: `cd /home/eric/code/metacurrency/holochain/ceptr && make`
2. Run with debug: `echo "time" | timeout 5 ./ceptr 2>&1`
3. Observe the processing flow in debug output — which receptors fire,
   which signals flow, which process instructions execute
4. The Rust port must show the same conceptual flow (same receptors, same
   signal paths, same instruction sequences)

If the Rust debug trace shows a different processing model than C, the
port is wrong regardless of whether the output matches.

## Test Integrity

**Do NOT write tests that validate your own shortcuts.** Tests must verify
that the system behaves like C, not that your reimplementation works:

- **Unit tests** for individual instructions (STREAM_READ, SAY, RESPOND,
  etc.) are necessary but NOT sufficient
- **Integration tests** must exercise the composed system — signals flowing
  between receptors through the VMHost, protocols mediating interactions,
  edge receptors bridging streams
- **Before writing a test**, check how C tests the same thing. The C test
  files (`*_spec.h`) are the ground truth for what behavior to verify.
- **A test that only you wrote for code that only you wrote proves nothing**
  about port fidelity

## Common Failure Modes to Avoid

1. **Synchronous shortcuts**: Replacing C's async signal pipeline with a
   direct function call that "gets the same result." The pipeline IS the
   point.

2. **Self-referential testing**: Writing a test → writing code that passes
   the test → marking it complete. The test validates your model, not C's
   behavior.

3. **Premature Rust idioms**: Replacing C's multi-receptor composition with
   a single Rust function because it's "cleaner." The composition is the
   architecture, not an accident.

4. **Confusing pieces with system**: All individual instructions work
   (STREAM_READ, SAY, ITERATE, etc.) but they're never composed into the
   actual ceptr execution model. Individual pieces passing tests ≠ system
   working.

5. **Inflated completion claims**: "~97% complete" when the system has never
   run end-to-end through the ceptr processing model. Count behavioral
   fidelity, not function coverage.

## Justified Exceptions

- **Architectural improvements** (A1–A28 in PORT-ANALYSIS.md) — arena tree,
  Surface enum, split-borrow ReductionContext, etc. These are better than C.
- **C-specific pointer types** — `_t_new_receptor`, `_t_new_cptr`, etc.
  Rust's type system makes these unnecessary.
- **Never-implemented C features** — `_r_new_receptor_from_package`,
  `_v_install_r` (both `raise_error` in C).

Everything else must be ported completely, **including the processing model**.

## Conventions

- **TDD**: write failing tests first, then implement
- **Rustdocs**: document C function origins (e.g., `/// Maps from _p_step (process.c:1350).`)
- **No stubs**: all implementations must be complete
- **Verify**: run `cargo test --workspace && cargo clippy --workspace` after each change
- **Test symbols**: use context=99 for test isolation
- **base_defs gotcha**: `base_defs::*` glob import includes lowercase constants — avoid naming local variables `alive`, `dead`, etc.

## Project Structure

```
ceptr-rs/crates/
├── ceptr-tree/    — arena tree, SemanticID, SemTable, serialization, parse, base_defs
├── ceptr-semtrex/ — pattern matching FSA (fsa, matcher, parser, replace)
└── ceptr-core/    — runtime
    ├── process/   — state machine, queue, reduce_* by category
    ├── receptor/  — receptor, signals, expectations, conversations, edge, instances
    ├── protocol.rs, vmhost.rs, accumulator.rs, stream.rs, scape.rs, group.rs, shell.rs
```

## Key Types

- `Tree` + `NodeId` — arena-allocated tree
- `Surface` enum — typed node payload (Integer, String, Symbol, TreePath, etc.)
- `SemanticID { context, semtype, id }` — 8-byte semantic triple
- `ReductionContext` — split-borrow struct for process execution
- `ProcessQueue` — active/blocked/completed context management
- `RunContext` — per-process execution state
