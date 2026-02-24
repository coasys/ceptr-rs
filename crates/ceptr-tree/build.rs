//! build.rs - Generates base_defs.rs from defs/base_defs
//!
//! Parses the original ceptr DSL format directly (no TOML intermediate).
//! Reads the base_defs file and generates:
//! - Context enum
//! - Per-context symbol/structure/process ID enums
//! - `const SemanticID` values for every definition
//! - Name lookup functions

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;

// --- Parsed definition types ---

struct StructureDef {
    context: String,
    name: String,
}

struct SymbolDef {
    context: String,
    name: String,
}

struct ProcessDef {
    context: String,
    name: String,
    intention: Option<String>,
}

struct DeclareDef {
    context: String,
    symbols: Vec<String>,
}

// --- DSL Parser ---

/// Split on the first comma not inside parens/brackets/braces.
fn split_first_comma(s: &str) -> (&str, &str) {
    let mut depth = 0i32;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return (&s[..i], &s[i + 1..]),
            _ => {}
        }
    }
    (s, "")
}

/// Split on commas respecting quoted strings and nested parens/brackets.
fn split_csv_respecting_quotes(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut in_quote = false;

    for ch in s.chars() {
        if ch == '"' && depth == 0 {
            in_quote = !in_quote;
            current.push(ch);
        } else if matches!(ch, '(' | '[' | '{') && !in_quote {
            depth += 1;
            current.push(ch);
        } else if matches!(ch, ')' | ']' | '}') && !in_quote {
            depth -= 1;
            current.push(ch);
        } else if ch == ',' && depth == 0 && !in_quote {
            parts.push(current.clone());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// Unquote a string: remove surrounding double quotes if present.
fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

struct ParsedDefs {
    contexts: Vec<String>,
    structures: Vec<StructureDef>,
    symbols: Vec<SymbolDef>,
    processes: Vec<ProcessDef>,
    declares: Vec<DeclareDef>,
}

fn parse_base_defs(content: &str) -> ParsedDefs {
    let mut contexts = Vec::new();
    let mut structures = Vec::new();
    let mut symbols = Vec::new();
    let mut processes = Vec::new();
    let mut declares = Vec::new();
    let mut current_context = String::new();

    // Join continuation lines: directives can span multiple lines until ';'
    let mut joined_lines: Vec<String> = Vec::new();
    let mut accumulator: Option<String> = None;

    let directive_prefixes = [
        "Context:", "Symbol:", "Structure:", "Process:", "ProcessL:",
        "Protocol:", "Data:", "GlobalData:", "Declare:", "Label:",
    ];

    for raw_line in content.lines() {
        let stripped = raw_line.trim();

        // If accumulating a multi-line directive
        if let Some(ref mut acc) = accumulator {
            acc.push(' ');
            acc.push_str(stripped);
            if acc.contains(';') {
                joined_lines.push(acc.clone());
                accumulator = None;
            }
            continue;
        }

        // Skip empty lines and comments
        if stripped.is_empty() || stripped.starts_with('#') {
            continue;
        }

        // Check if this starts a directive
        let is_directive = directive_prefixes.iter().any(|p| stripped.starts_with(p));
        if is_directive {
            if stripped.contains(';') {
                joined_lines.push(stripped.to_string());
            } else {
                accumulator = Some(stripped.to_string());
            }
            continue;
        }
    }

    // If unterminated accumulator, add it
    if let Some(acc) = accumulator {
        joined_lines.push(acc);
    }

    // Parse each joined directive
    for line in &joined_lines {
        // Strip everything after the first semicolon (comments)
        let semi_idx = line.find(';').unwrap_or(line.len());
        let directive_part = line[..semi_idx].trim();

        // Split directive:params on the FIRST colon
        let colon_idx = match directive_part.find(':') {
            Some(i) => i,
            None => continue,
        };
        let directive_type = directive_part[..colon_idx].trim();
        let params_str = directive_part[colon_idx + 1..].trim();

        match directive_type {
            "Context" => {
                current_context = params_str.trim_end_matches(';').trim().to_string();
                contexts.push(current_context.clone());
            }
            "Declare" => {
                let syms: Vec<String> = params_str
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                declares.push(DeclareDef {
                    context: current_context.clone(),
                    symbols: syms,
                });
            }
            "Structure" => {
                let (name, _def) = split_first_comma(params_str);
                structures.push(StructureDef {
                    context: current_context.clone(),
                    name: name.trim().to_string(),
                });
            }
            "Symbol" => {
                let (name, _structure) = split_first_comma(params_str);
                symbols.push(SymbolDef {
                    context: current_context.clone(),
                    name: name.trim().to_string(),
                });
            }
            "Process" => {
                let parts = split_csv_respecting_quotes(params_str);
                let name = parts[0].trim().to_string();
                let intention = if parts.len() > 2 {
                    let raw = unquote(&parts[2]);
                    if raw.is_empty() { None } else { Some(raw.to_string()) }
                } else {
                    None
                };
                processes.push(ProcessDef {
                    context: current_context.clone(),
                    name,
                    intention,
                });
            }
            "ProcessL" => {
                let parts = split_csv_respecting_quotes(params_str);
                let name = parts[0].trim().to_string();
                let intention = if parts.len() > 2 {
                    let raw = unquote(&parts[2]);
                    if raw.is_empty() { None } else { Some(raw.to_string()) }
                } else {
                    None
                };
                processes.push(ProcessDef {
                    context: current_context.clone(),
                    name,
                    intention,
                });
            }
            // Data, GlobalData, Protocol, Label - parsed but not code-generated
            _ => {}
        }
    }

    ParsedDefs {
        contexts,
        structures,
        symbols,
        processes,
        declares,
    }
}

// --- Code Generation (identical logic to previous TOML-based build.rs) ---

fn main() {
    println!("cargo::rerun-if-changed=../../defs/base_defs");

    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let defs_path = Path::new(&manifest_dir).join("../../defs/base_defs");
    let out_dir = env::var("OUT_DIR").unwrap();
    let out_path = Path::new(&out_dir).join("base_defs.rs");

    let content = fs::read_to_string(&defs_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {}", defs_path.display(), e));

    let defs = parse_base_defs(&content);

    let mut out = fs::File::create(&out_path).unwrap();

    writeln!(out, "// Auto-generated from defs/base_defs by build.rs").unwrap();
    writeln!(out, "// DO NOT EDIT - modify defs/base_defs instead").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "use crate::semantic::{{SemanticID, SEM_TYPE_SYMBOL, SEM_TYPE_STRUCTURE, SEM_TYPE_PROCESS}};").unwrap();
    writeln!(out).unwrap();

    // Build forward-declared symbols per context
    let mut forward_declared: HashMap<String, Vec<String>> = HashMap::new();
    for decl in &defs.declares {
        forward_declared
            .entry(decl.context.clone())
            .or_default()
            .extend(decl.symbols.clone());
    }

    // === Context enum ===
    writeln!(out, "/// Semantic contexts").unwrap();
    writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
    writeln!(out, "#[repr(u32)]").unwrap();
    writeln!(out, "#[allow(non_camel_case_types)]").unwrap();
    writeln!(out, "pub enum Context {{").unwrap();
    for (i, ctx) in defs.contexts.iter().enumerate() {
        writeln!(out, "    {}_CONTEXT = {},", ctx, i).unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "pub const NUM_DEFAULT_CONTEXTS: usize = {};", defs.contexts.len()).unwrap();
    writeln!(out).unwrap();

    // Group definitions by context
    let mut ctx_structures: HashMap<String, Vec<&StructureDef>> = HashMap::new();
    let mut ctx_symbols: HashMap<String, Vec<&SymbolDef>> = HashMap::new();
    let mut ctx_processes: HashMap<String, Vec<&ProcessDef>> = HashMap::new();

    for s in &defs.structures {
        ctx_structures.entry(s.context.clone()).or_default().push(s);
    }
    for s in &defs.symbols {
        ctx_symbols.entry(s.context.clone()).or_default().push(s);
    }
    for p in &defs.processes {
        ctx_processes.entry(p.context.clone()).or_default().push(p);
    }

    // === Per-context enums and consts ===
    for (ctx_idx, ctx_name) in defs.contexts.iter().enumerate() {
        // Structure IDs
        let structures = ctx_structures.get(ctx_name).cloned().unwrap_or_default();
        if !structures.is_empty() {
            writeln!(out, "// {}: Structure IDs", ctx_name).unwrap();
            writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
            writeln!(out, "#[repr(u16)]").unwrap();
            writeln!(out, "#[allow(non_camel_case_types)]").unwrap();
            writeln!(out, "pub enum {}StructureId {{", ctx_name).unwrap();
            writeln!(out, "    NULL_STRUCTURE_ID = 0,").unwrap();
            for (i, s) in structures.iter().enumerate() {
                writeln!(out, "    {}_ID = {},", s.name, i + 1).unwrap();
            }
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();

            for (i, s) in structures.iter().enumerate() {
                writeln!(
                    out,
                    "pub const {}: SemanticID = SemanticID {{ context: {}, semtype: SEM_TYPE_STRUCTURE, id: {} }};",
                    s.name, ctx_idx, i + 1
                ).unwrap();
            }
            writeln!(out).unwrap();
        }

        // Symbol IDs - includes forward-declared symbols
        let symbols = ctx_symbols.get(ctx_name).cloned().unwrap_or_default();
        let declared = forward_declared.get(ctx_name).cloned().unwrap_or_default();

        let mut all_symbol_names: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // Declared symbols first
        for d in &declared {
            if !seen.contains(d) {
                all_symbol_names.push(d.clone());
                seen.insert(d.clone());
            }
        }
        // Then defined symbols not already declared
        for s in &symbols {
            if !seen.contains(&s.name) {
                all_symbol_names.push(s.name.clone());
                seen.insert(s.name.clone());
            }
        }

        if !all_symbol_names.is_empty() {
            writeln!(out, "// {}: Symbol IDs", ctx_name).unwrap();
            writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
            writeln!(out, "#[repr(u16)]").unwrap();
            writeln!(out, "#[allow(non_camel_case_types)]").unwrap();
            writeln!(out, "pub enum {}SymbolId {{", ctx_name).unwrap();
            writeln!(out, "    NULL_SYMBOL_ID = 0,").unwrap();
            for (i, name) in all_symbol_names.iter().enumerate() {
                writeln!(out, "    {}_ID = {},", name, i + 1).unwrap();
            }
            writeln!(out, "    NUM_{}_SYMBOLS = {},", ctx_name, all_symbol_names.len() + 1).unwrap();
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();

            for (i, name) in all_symbol_names.iter().enumerate() {
                writeln!(
                    out,
                    "pub const {}: SemanticID = SemanticID {{ context: {}, semtype: SEM_TYPE_SYMBOL, id: {} }};",
                    name, ctx_idx, i + 1
                ).unwrap();
            }
            writeln!(out).unwrap();
        }

        // Process IDs
        let processes = ctx_processes.get(ctx_name).cloned().unwrap_or_default();
        if !processes.is_empty() {
            writeln!(out, "// {}: Process IDs", ctx_name).unwrap();
            writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
            writeln!(out, "#[repr(u16)]").unwrap();
            writeln!(out, "#[allow(non_camel_case_types)]").unwrap();
            writeln!(out, "pub enum {}ProcessId {{", ctx_name).unwrap();
            writeln!(out, "    NULL_PROCESS_ID = 0,").unwrap();
            for (i, p) in processes.iter().enumerate() {
                writeln!(out, "    {}_ID = {},", p.name, i + 1).unwrap();
            }
            writeln!(out, "    NUM_{}_PROCESSES = {},", ctx_name, processes.len() + 1).unwrap();
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();

            for (i, p) in processes.iter().enumerate() {
                writeln!(
                    out,
                    "pub const {}: SemanticID = SemanticID {{ context: {}, semtype: SEM_TYPE_PROCESS, id: {} }};",
                    p.name, ctx_idx, i + 1
                ).unwrap();
            }
            writeln!(out).unwrap();
        }
    }

    // === Lookup tables for names ===
    writeln!(out, "/// Get the name of a base definition by its SemanticID").unwrap();
    writeln!(out, "pub fn base_def_name(s: SemanticID) -> Option<&'static str> {{").unwrap();
    writeln!(out, "    match (s.context, s.semtype, s.id) {{").unwrap();

    for (ctx_idx, ctx_name) in defs.contexts.iter().enumerate() {
        if let Some(structures) = ctx_structures.get(ctx_name) {
            for (i, s) in structures.iter().enumerate() {
                writeln!(out, "        ({}, SEM_TYPE_STRUCTURE, {}) => Some(\"{}\"),", ctx_idx, i + 1, s.name).unwrap();
            }
        }

        let declared = forward_declared.get(ctx_name).cloned().unwrap_or_default();
        let symbols = ctx_symbols.get(ctx_name).cloned().unwrap_or_default();
        let mut all_names: Vec<String> = Vec::new();
        let mut seen2 = std::collections::HashSet::new();
        for d in &declared {
            if seen2.insert(d.clone()) { all_names.push(d.clone()); }
        }
        for s in &symbols {
            if seen2.insert(s.name.clone()) { all_names.push(s.name.clone()); }
        }
        for (i, name) in all_names.iter().enumerate() {
            writeln!(out, "        ({}, SEM_TYPE_SYMBOL, {}) => Some(\"{}\"),", ctx_idx, i + 1, name).unwrap();
        }

        if let Some(processes) = ctx_processes.get(ctx_name) {
            for (i, p) in processes.iter().enumerate() {
                writeln!(out, "        ({}, SEM_TYPE_PROCESS, {}) => Some(\"{}\"),", ctx_idx, i + 1, p.name).unwrap();
            }
        }
    }

    writeln!(out, "        _ => None,").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    // === Process intention lookup ===
    writeln!(out, "/// Get the intention/description of a process").unwrap();
    writeln!(out, "pub fn process_intention(s: SemanticID) -> Option<&'static str> {{").unwrap();
    writeln!(out, "    match (s.context, s.semtype, s.id) {{").unwrap();
    for (ctx_idx, ctx_name) in defs.contexts.iter().enumerate() {
        if let Some(processes) = ctx_processes.get(ctx_name) {
            for (i, p) in processes.iter().enumerate() {
                if let Some(ref intention) = p.intention {
                    writeln!(out, "        ({}, SEM_TYPE_PROCESS, {}) => Some(\"{}\"),",
                        ctx_idx, i + 1, intention.replace('"', "\\\"")).unwrap();
                }
            }
        }
    }
    writeln!(out, "        _ => None,").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    // === Reverse lookup: name → SemanticID ===
    writeln!(out, "/// Look up a base definition by name, returning its SemanticID").unwrap();
    writeln!(out, "pub fn base_def_name_to_id(name: &str) -> Option<SemanticID> {{").unwrap();
    writeln!(out, "    match name {{").unwrap();

    for (ctx_idx, ctx_name) in defs.contexts.iter().enumerate() {
        if let Some(structures) = ctx_structures.get(ctx_name) {
            for (i, s) in structures.iter().enumerate() {
                writeln!(out, "        \"{}\" => Some(SemanticID {{ context: {}, semtype: SEM_TYPE_STRUCTURE, id: {} }}),",
                    s.name, ctx_idx, i + 1).unwrap();
            }
        }

        let declared = forward_declared.get(ctx_name).cloned().unwrap_or_default();
        let symbols = ctx_symbols.get(ctx_name).cloned().unwrap_or_default();
        let mut all_names: Vec<String> = Vec::new();
        let mut seen3 = std::collections::HashSet::new();
        for d in &declared {
            if seen3.insert(d.clone()) { all_names.push(d.clone()); }
        }
        for s in &symbols {
            if seen3.insert(s.name.clone()) { all_names.push(s.name.clone()); }
        }
        for (i, name) in all_names.iter().enumerate() {
            writeln!(out, "        \"{}\" => Some(SemanticID {{ context: {}, semtype: SEM_TYPE_SYMBOL, id: {} }}),",
                name, ctx_idx, i + 1).unwrap();
        }

        if let Some(processes) = ctx_processes.get(ctx_name) {
            for (i, p) in processes.iter().enumerate() {
                writeln!(out, "        \"{}\" => Some(SemanticID {{ context: {}, semtype: SEM_TYPE_PROCESS, id: {} }}),",
                    p.name, ctx_idx, i + 1).unwrap();
            }
        }
    }

    writeln!(out, "        _ => None,").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
}
