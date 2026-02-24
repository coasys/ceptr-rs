# Ceptr C→Rust Port Analysis

Comprehensive function-by-function analysis of the C codebase (`ceptr/src/`)
against the Rust port (`ceptr-rs/crates/`). Updated 2026-02-24, Pass 8.

400 tests passing (55 integration, 235 unit, 25 semtrex, 78 tree, 7 doc, 2 ignored).

## Executive Summary

| Category | Count |
|----------|-------|
| Functions fully ported | ~230 |
| Functions simplified/partial | ~30 |
| Functions replaced by Rust idioms | ~40 |
| Functions intentionally skipped | ~15 |
| **Total C functions analyzed** | **~315** |

**Individual instruction coverage: ~95%**
**System-level behavioral fidelity: LOW**

Passes 1-7 focused on individual functions, process instructions, and
protocol operations. All work at the instruction level — each reduce_*
function matches C behavior, tests pass.

**Pass 8 finding: The system has never been composed end-to-end using the
ceptr processing model.** The shell bypasses signals, receptors, protocols,
and edge receptors entirely. Running `echo "time" | ./ceptr` in C shows a
multi-receptor, protocol-driven, signal-mediated pipeline. The Rust
equivalent uses a synchronous function call. See "System-Level Gap" below.

---

## System-Level Gap

This is the most important section. Individual instructions work, but the
ceptr processing model — which IS the product — has never been demonstrated
in Rust.

### What C does for `time` command

```
stdin → [Input Edge Receptor]
           ITERATE loop:
             STREAM_ALIVE check
             STREAM_READ from stdin
             SAY LINE to shell receptor
                    ↓
         [Shell Receptor]
           parse_line protocol → line_2_command transcoder
           SHELL_COMMAND("time") signal generated
           Matches "time" expectation
           INITIATE_PROTOCOL reduces
             __o_initiate() builds SAY to clock
                    ↓
         [Clock Receptor]
           RESPOND with GET {TICK,1} (from instance store)
           Signal back to shell
                    ↓
         [Shell Receptor]
           Response handler fires
           SAY to output receptor
                    ↓
         [Output Edge Receptor]
           echo2stream expectation matches
           STREAM_WRITE to stdout
                    ↓
         stdout (fwrite + fflush)
```

6 receptors. Signals flow through VMHost routing. Protocols mediate
interactions. ITERATE, STREAM_ALIVE, STREAM_READ, SAY, INITIATE_PROTOCOL,
GET, RESPOND, STREAM_WRITE all compose together.

### What Rust does for `time` command

```
shell.rs cmd_time():
  vm.send_request(CLOCK_RECEPTOR, CLOCK_TELL_TIME)  ← synchronous shortcut
    → builds signal, delivers, reduces, scans for response
  dump_tree() → println!                             ← direct Rust I/O
```

No edge receptors. No ITERATE. No SAY. No STREAM_READ/WRITE. No
INITIATE_PROTOCOL. No protocol bindings. No VMHost signal routing.
`send_request()` is a ~100-line synchronous method that doesn't exist in C.

### Specific Missing System Components

| Component | C | Rust | Gap |
|-----------|---|------|-----|
| Input edge receptor | `_r_makeStreamEdgeReceptor` + `_r_addReader` → ITERATE/STREAM_ALIVE/STREAM_READ/SAY | Not used | Shell reads stdin directly in Rust loop |
| Output edge receptor | `_r_makeStreamEdgeReceptor` + `_r_addWriter` → echo2stream/STREAM_WRITE | Not used | Shell prints via `println!` |
| Shell command dispatch | `addCommand()` → INITIATE_PROTOCOL → `__o_initiate()` | `match cmd { "time" => cmd_time() }` | Direct function call, no protocol |
| Signal routing | VMHost `__v_process` thread delivers between receptors | `send_request()` synchronous helper | No async, no routing table |
| Protocol mediation | PARSE_COMMAND_FROM_LINE, time protocol, response handler | None | Direct method calls |
| echo2stream process | Defined in INTERNET.cptr, matches any signal on output | Not used | Direct `println!` |

### What Needs to Happen

The shell must be rebuilt to use the ceptr processing model:

1. **Input edge receptor** with `_r_addReader` creating an
   ITERATE+STREAM_ALIVE+STREAM_READ+SAY run tree
2. **Output edge receptor** with `_r_addWriter` creating an
   echo2stream+STREAM_WRITE expectation
3. **Shell receptor** with protocol-driven expectations (PARSE_COMMAND_FROM_LINE,
   addCommand with INITIATE_PROTOCOL)
4. **VMHost processing thread** routing signals between all receptors
5. **Protocol initiation** for commands (not direct function calls)
6. **Remove `send_request()`** — it's a shortcut that hides the processing model
7. **Remove `shell.rs` REPL** — replace with signal-driven processing

---

## Category 1: Missing Things

### Resolved Since Pass 7

| # | Feature | Status | Test |
|---|---------|--------|------|
| M1 | User-defined process invocation (Pushed/Pop) | **DONE** | `test_user_defined_process_invocation`, `test_nested_user_process_calls` |
| M2 | `__t_fill_template` TEMPLATE_CODE | **PARTIAL** — SLOT filling works, TEMPLATE_CODE not tested end-to-end | `test_fill_from_match_uses_usage_category` |
| M3 | `_stx_results2sem_map` | **DONE** | `test_results_to_sem_map_structure` |
| M4 | Full `__p_check_signature` | **DONE** | `test_check_signature_structure_mismatch`, `test_check_signature_symbol_match` |
| M5 | `_p_transcode` recursive engine | **DONE** — primitive conversions + compound | `test_transcode_int_to_string`, `test_transcode_compound` |
| M7 | `redoReduction` with RUN_TREE | **DONE** | `test_sys_process_returns_run_tree` |
| M8 | `express_role` full pipeline | **DONE** | `test_express_role_full_pipeline` |
| M11 | `___clock_thread` background thread | **DONE** — integrated into VMHostThread | `test_clock_background_ticks` |
| M12 | `_r_defineClockReceptor` protocol-based | **PARTIAL** — clock expectation works but not via formal protocol expression | `test_send_request_clock` |
| M13 | `_t_rclone` run-tree clone | **DONE** | `test_rclone_sets_run_node_flags` |
| M15 | Multi-byte stream delimiters | **DONE** | `test_stream_crlf_delimiter` |
| M16 | `__p_buildErr` structured error tree | **DONE** | `test_build_error_tree_structure` |
| M17 | `_r_build_def_semtrex` / `_r_def_match` | **DONE** | `test_build_def_semtrex` |
| M18 | `_p_cleanup` elapsed time | **DONE** | `test_cleanup_records_elapsed_time` |
| M19 | Instance serialization | **DONE** | `test_receptor_roundtrip_with_instances` |

### Still Missing

| # | Feature | C Location | Impact |
|---|---------|-----------|--------|
| M6 | **`processUnblocker` async stream read** | process.c:36-53 | Streams always synchronous; no async block/wakeup on empty stream |
| M9 | Multi-aspect signal routing | receptor.c:997-1010 | All signals route to DEFAULT_ASPECT only |
| M10 | `_r_addListener` / socket listener integration | receptor.c:1080-1112 | No network listener → receptor bridge |
| M14 | `_t_newt` tree-as-surface (orthogonal trees) | tree.c:133-157 | No trees embedded in node surfaces |
| M27 | **`addCommand` dynamic shell commands** | shell.c:16-52 | Rust uses synchronous REPL with hardcoded match — needs full rewrite |

### Low Priority (unchanged from Pass 7)

| # | Feature | Notes |
|---|---------|-------|
| M20 | `_t_new_receptor/scape/cptr` | C-specific pointer-as-surface; N/A in Rust |
| M21 | `_t_build`/`_t_build2` vararg builders | Rust has method chaining |
| M22 | `_t_replace_node` in-place | Rust has `morph` + child manipulation |
| M23 | `__uuid_gen`/`__uuid_equal` | Replaced by monotonic `SignalUuid` counter |
| M24 | `_r_new_receptor_from_package` | `raise_error` in C — never implemented |
| M25 | `_v_install_r` / package loading | `raise_error` in C — never implemented |
| M26 | `__p_make_form`/`__p_make_signature` | Signatures in DSL/build.rs |
| M28 | Debug utilities (`_td`, `__td`) | Rust has `dump()` + logging |
| M29 | `_r_hash` | Convenience wrapper; `tree_hash` exists |
| M30 | COMPOSITORY receptors | Never-implemented package management |

---

## Category 2: Stop-Gap / Partial Implementations

### Resolved Since Pass 7

| # | Issue | Status |
|---|-------|--------|
| S1 | EQ_SYM compares node symbols instead of surfaces | **FIXED** — `test_eq_sym_compares_surfaces` |
| S2 | MAGIC returns placeholder strings | **FIXED** — `test_process_magic_debug`, `test_process_magic_quit` |
| S3 | INITIATE_PROTOCOL returns error | **FIXED** — returns `ProcessResult::Pushed(run_tree)` |
| S4 | initiate() builds bare symbol | **FIXED** — `initiate_full()` builds complete run tree |
| S5 | STREAM_READ always synchronous | **PARTIAL** — blocks on empty, dead-stream error added; no `processUnblocker` wakeup |
| S6 | STREAM_WRITE single-child only | **FIXED** — `test_stream_write_multi_child` |
| S8 | REQUEST missing timeout | **FIXED** — `test_request_default_timeout` |
| S9 | RESPOND missing error on no signal | **FIXED** — `test_process_respond_no_signal_errors` |
| S10 | COMPLETE missing implicit CID | **FIXED** — `test_complete_implicit_cid` |
| S11 | CONVERSE missing END_CONDITIONS | **FIXED** — `test_converse_with_end_conditions` |
| S12 | Error handler gets no structured error info | **FIXED** — `test_error_handler_receives_error_tree` |
| S13 | CONCAT_STR missing RESULT_SYMBOL | **FIXED** — `test_concat_str_with_result_symbol` |
| S14 | add_expectation missing using/cid | **FIXED** — `add_expectation_full` with sem_map and cid |
| S15 | express_role carrier uses wrong source | **FIXED** — uses interaction symbol |
| S16 | express_role missing params/sem_map | **FIXED** — `express_role_full` passes all params |
| S17 | replace_sem_refs doesn't match type | **FIXED** — `test_replace_sem_refs_category_discrimination` |
| S18 | bindings_to_sem_map always creates new | **FIXED** — `test_bindings_to_sem_map_with_defaults` |
| S19 | deliver_signals only resolves `to` | **FIXED** — resolves both `from` and `to` |
| S20 | Shell stdin/stdout memory placeholders | **FIXED** — `StreamKind::Stdin`/`Stdout` variants |
| S21 | Boot doesn't restore SemTable | **FIXED** — `test_boot_restores_runtime_symbols` |
| S22 | stx_replace leaf-only | **FIXED** — `test_stx_replace_subtree` |
| S23 | try_inner_match StateNot | **FIXED** — `test_semtrex_not_with_walk_and_group` |

### Remaining

| # | Issue | C Location | Rust Location | Detail |
|---|-------|-----------|---------------|--------|
| S7 | TRANSCODE — missing defined transcoder dispatch | process.c:197-277 | process/misc.rs | Primitive + compound conversions work; user-defined transcoder lookup not wired |
| S24 | Serialization formats incompatible (C↔Rust) | tree.c:1686-1768 | ceptr-tree/serialize.rs | Different binary formats; justified (different languages) |
| **S25** | **Shell is a synchronous REPL, not signal-driven** | shell.c | shell.rs | **THE MAJOR GAP** — see "System-Level Gap" section above |
| **S26** | **VMHost::send_request() doesn't exist in C** | — | vmhost.rs:306-411 | Synchronous shortcut that bypasses the entire processing model |

---

## Category 3: Architectural Deviations

### Justified (unchanged from Pass 7)

A1–A25: All justified. Arena tree, Surface enum, split-borrow, etc.

### UNJUSTIFIED — Must Be Reworked

| # | Area | C Approach | Rust Approach | Why Wrong |
|---|------|-----------|---------------|-----------|
| A26 | **Shell** | Protocol-driven with stream-edge receptors, ITERATE+SAY pipeline, INITIATE_PROTOCOL | Synchronous REPL with `match` dispatch | **Bypasses the entire ceptr processing model.** Previously listed as "justified: deterministic, testable." It is testable but tests validate the shortcut, not the system. The ceptr processing model IS the product. |
| A27 | **Definitions** | Perl codegen + runtime tree building | DSL file + build.rs → const SemanticID | Justified for base_defs; but runtime-defined process/protocol defs also need to work through the system |

---

## Priority Action Items

### Must Fix — System Level

1. **S25: Rebuild shell using ceptr processing model** — Input/output edge
   receptors, signal-driven command dispatch, INITIATE_PROTOCOL for commands,
   VMHost thread routing. This is the only way to prove the system works.

2. **S26: Remove `VMHost::send_request()`** — Replace with proper async
   signal flow through the VMHost processing thread.

3. **M27: Port `addCommand`** — Dynamic shell command registration via
   protocol expectations, not hardcoded match arms.

4. **M6: `processUnblocker`** — Required for STREAM_READ to work in the
   async edge-receptor pipeline (ITERATE loop blocks on empty stream,
   wakes when data arrives).

### Should Fix

5. **M12: Clock receptor via formal protocol** — Use `express_role` with
   the time protocol definition instead of manual expectation setup.

6. **S7: Defined transcoder dispatch** — Look up user-defined transcoders
   from SemTable.

7. **M9: Multi-aspect routing** — Support non-DEFAULT_ASPECT signal delivery.

### Nice to Have

8. M10: Socket listener integration
9. M14: Orthogonal trees (tree-as-surface)

---

## Passes 1-7 History

### Pass 7 (2026-02-23)
Fresh deep verification. Identified ~30 missing features, ~24 stop-gaps,
28 architectural deviations. Led to 6-phase implementation plan.

### Post-Pass-7 Implementation (2026-02-23 — 2026-02-24)
Executed 6-phase plan. Fixed S1-S23, implemented M1-M19, M27 excepted.
Added 34 tests (366 → 400). All individual instruction-level gaps resolved.

**Critical realization (Pass 8):** All work was at the instruction level.
The system was never composed end-to-end. Running C binary and comparing
debug traces revealed the shell uses a completely different processing
model than C. See "System-Level Gap" section.

### Passes 1-6 (prior)
34 gaps fixed across protocol pipeline, process engine, receptor subsystems.
All remain verified correct.

---

## Module Structure

```
ceptr-rs/crates/
├── ceptr-tree/src/
│   ├── tree.rs          — arena tree (Tree + NodeId)
│   ├── node.rs          — Surface enum, NodeFlags
│   ├── semantic.rs      — SemTable, define_*, build_def_semtrex, serialize/deserialize
│   ├── serialize.rs     — binary serialization, tree_hash
│   ├── json.rs          — JSON export
│   ├── parse.rs         — s-expression parser
│   ├── path.rs          — path operations
│   └── dump.rs          — tree-to-string
├── ceptr-semtrex/src/
│   ├── fsa.rs           — FSA construction
│   ├── matcher.rs       — matching engine
│   ├── parser.rs        — semtrex text parser/dumper
│   ├── replace.rs       — replacement operations
│   └── lib.rs           — tests
└── ceptr-core/src/
    ├── process/
    │   ├── mod.rs        — p_step, reduce_sys_proc, RunState
    │   ├── queue.rs      — ProcessQueue, RunContext
    │   ├── control_flow.rs — DO, IF, COND, ITERATE, CONTINUE
    │   ├── arithmetic.rs — ADD_INT, EQ_SYM, CONCAT_STR, etc.
    │   ├── streams.rs    — STREAM_READ, STREAM_WRITE, STREAM_ALIVE
    │   ├── signaling.rs  — SAY, REQUEST, RESPOND, LISTEN, CONVERSE, COMPLETE
    │   ├── pattern.rs    — MATCH, FILL_FROM_MATCH, fill_template
    │   ├── defs.rs       — DEF_SYMBOL, DEF_STRUCTURE, etc.
    │   ├── instances.rs  — NEW, GET, SET, DELETE instances
    │   ├── misc.rs       — TRANSCODE, MAGIC, INITIATE_PROTOCOL, make_timestamp
    │   └── tests.rs      — process test suite
    ├── receptor/
    │   ├── mod.rs        — Receptor struct, deliver, serialize
    │   ├── signals.rs    — signal construction (make_signal, etc.)
    │   ├── expectations.rs — add_expectation, process_signals
    │   ├── conversations.rs — add_conversation, end_conversation
    │   ├── edge.rs       — add_reader, add_writer, edge receptor
    │   ├── instances.rs  — instance CRUD
    │   └── tests.rs      — receptor test suite
    ├── protocol.rs       — make_protocol_def, unwrap, resolve, express_role, initiate
    ├── vmhost.rs         — VMHost, routing, clock/shell setup, make_tick
    ├── accumulator.rs    — boot, shut_down, persistence
    ├── stream.rs         — Stream, StreamKind (Memory/File/Socket/Stdin/Stdout), ThreadedReader
    ├── scape.rs          — Scape (key-value by TreeHash)
    ├── group.rs          — make_group, group protocol
    └── shell.rs          — shell REPL, command dispatch (NEEDS REWRITE — see System-Level Gap)
```
