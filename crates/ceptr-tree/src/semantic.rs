//! Semantic identifiers and the definition repository.
//!
//! Data in ceptr has both structural and meaningful aspects. A [`SemanticID`]
//! captures the meaning: the *context* it belongs to, what *kind* of thing
//! it names (symbol, structure, process, receptor, protocol), and a numeric
//! *id* within that kind.
//!
//! The [`SemTable`] is the central repository that stores definitions across
//! multiple contexts, mapping names to IDs and tracking the structural
//! decomposition of each symbol.
//!
//! Maps from C: `ceptr_types.h` (SemanticID), `semtable.c` (SemTable),
//! `def.h`/`def.c` (definition functions).

/// The fundamental identifier in ceptr.
///
/// Every node, structure, process, receptor, and protocol is identified by
/// a `SemanticID` triple. The `context` scopes the definition (e.g., SYS=0,
/// TEST=3), the `semtype` discriminates between structures, symbols, processes
/// etc., and the `id` is unique within that (context, semtype) pair.
///
/// Maps from C: `typedef struct SemanticID` (ceptr_types.h:22-27)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SemanticID {
    /// Scoping context (e.g., 0=SYS, 3=TEST, 6=INTERNET)
    pub context: u32,
    /// Kind discriminator — see `SEM_TYPE_*` constants
    pub semtype: u16,
    /// Numeric id, unique within (context, semtype)
    pub id: u16,
}

/// A symbol identifier — names the *meaning* of a tree node.
pub type Symbol = SemanticID;
/// A structure identifier — defines the *shape* of data.
pub type Structure = SemanticID;
/// A process identifier — names a computation.
pub type Process = SemanticID;
/// A protocol identifier — names an interaction pattern.
pub type Protocol = SemanticID;

// Semantic type discriminators (from ceptr_types.h:11).
// These appear in `SemanticID::semtype`.

/// Structure definition type.
pub const SEM_TYPE_STRUCTURE: u16 = 1;
/// Symbol definition type.
pub const SEM_TYPE_SYMBOL: u16 = 2;
/// Process definition type.
pub const SEM_TYPE_PROCESS: u16 = 3;
/// Receptor definition type.
pub const SEM_TYPE_RECEPTOR: u16 = 4;
/// Protocol definition type.
pub const SEM_TYPE_PROTOCOL: u16 = 5;

/// The null symbol — id 0 in context 0.
pub const NULL_SYMBOL: SemanticID = SemanticID { context: 0, semtype: SEM_TYPE_SYMBOL, id: 0 };
/// The null structure — id 0 in context 0.
pub const NULL_STRUCTURE: SemanticID = SemanticID { context: 0, semtype: SEM_TYPE_STRUCTURE, id: 0 };
/// The null process — id 0 in context 0.
pub const NULL_PROCESS: SemanticID = SemanticID { context: 0, semtype: SEM_TYPE_PROCESS, id: 0 };

impl SemanticID {
    /// Create a new `SemanticID`. Usable in `const` contexts.
    pub const fn new(context: u32, semtype: u16, id: u16) -> Self {
        Self { context, semtype, id }
    }

    /// Returns `true` if all fields are zero (the "truly null" id).
    pub fn is_null(&self) -> bool {
        self.context == 0 && self.semtype == 0 && self.id == 0
    }

    /// Returns `true` if this identifies a symbol.
    pub fn is_symbol(&self) -> bool { self.semtype == SEM_TYPE_SYMBOL }
    /// Returns `true` if this identifies a structure.
    pub fn is_structure(&self) -> bool { self.semtype == SEM_TYPE_STRUCTURE }
    /// Returns `true` if this identifies a process.
    pub fn is_process(&self) -> bool { self.semtype == SEM_TYPE_PROCESS }
    /// Returns `true` if this identifies a receptor.
    pub fn is_receptor(&self) -> bool { self.semtype == SEM_TYPE_RECEPTOR }
    /// Returns `true` if this identifies a protocol.
    pub fn is_protocol(&self) -> bool { self.semtype == SEM_TYPE_PROTOCOL }
}

/// Check semantic equality between two identifiers.
///
/// Maps from the C `semeq()` macro. Currently equivalent to `==`, but
/// exists as a named function for readability at match/filter sites.
pub fn semeq(s1: SemanticID, s2: SemanticID) -> bool {
    s1 == s2
}

impl std::fmt::Display for SemanticID {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}.{}.{})", self.context, self.semtype, self.id)
    }
}

use crate::tree::{NodeId, Tree};
use std::collections::HashMap;

/// Storage for a single semantic context's definitions.
///
/// Each context (e.g., SYS, TEST, INTERNET) has its own `ContextStore`
/// holding the label-to-id mappings for all symbols, structures, and
/// processes defined within that context.
pub struct ContextStore {
    /// Human-readable context name (e.g., `"SYS"`)
    pub name: String,
    /// Root of the definitions tree for this context, if any
    pub definitions: Option<NodeId>,
    /// Label → SemanticID lookup table
    pub labels: HashMap<String, SemanticID>,
    /// Symbol → Structure mapping (only for symbols).
    /// Maps from C: `_d_get_symbol_structure` (def.c).
    pub symbol_structures: HashMap<SemanticID, Structure>,
    /// Structure → definition tree root (for compound structures).
    /// The definition tree uses STRUCTURE_SEQUENCE, STRUCTURE_SYMBOL, STRUCTURE_OR, etc.
    /// Maps from C: structure definition trees stored in `sem->stores[ctx].definitions`.
    pub structure_defs: HashMap<SemanticID, NodeId>,
    /// Process → code tree root (for user-defined processes).
    /// The code tree is the RUN_TREE body that gets rcloned on invocation.
    /// Maps from C: process code stored in definitions tree.
    pub process_code: HashMap<SemanticID, NodeId>,
    /// Process → signature tree root (PROCESS_SIGNATURE).
    /// Contains SIGNATURE_* children defining parameter types.
    /// Maps from C: process signature stored in definitions tree.
    pub process_signatures: HashMap<SemanticID, NodeId>,
    /// Protocol → definition tree root (PROTOCOL_DEFINITION).
    /// Maps from C: `_sem_get_def(sem, protocol)` (semtable.c).
    pub protocol_defs: HashMap<SemanticID, NodeId>,
    /// Next ids per semtype (for sequential allocation)
    next_symbol_id: u16,
    next_structure_id: u16,
    next_process_id: u16,
    next_protocol_id: u16,
}

/// Central semantic table coordinating definitions across all contexts.
///
/// The `SemTable` is the runtime equivalent of C's `SemTable` struct
/// (ceptr_types.h:215). It holds one [`ContextStore`] per context and
/// provides define/lookup operations for symbols, structures, and processes.
///
/// # Examples
///
/// ```
/// use ceptr_tree::semantic::{SemTable, NULL_STRUCTURE};
/// use ceptr_tree::Tree;
///
/// let mut sem = SemTable::new();
/// let mut tree = Tree::new();
/// let ctx = sem.new_context("MY_APP");
/// let sym = sem.define_symbol(&mut tree, ctx, "GREETING", NULL_STRUCTURE);
/// assert_eq!(sem.get_name(sym), Some("GREETING"));
/// ```
pub struct SemTable {
    /// One store per context, indexed by context id
    pub stores: Vec<ContextStore>,
}

impl SemTable {
    /// Create an empty `SemTable` with no contexts.
    ///
    /// Contexts are added later via [`SemTable::new_context`].
    ///
    /// Maps from C: `_sem_new` (semtable.c).
    pub fn new() -> Self {
        Self {
            stores: Vec::new(),
        }
    }

    /// Add a new semantic context and return its index.
    ///
    /// Maps from C `_sem_new_context` (semtable.c).
    pub fn new_context(&mut self, name: &str) -> u32 {
        let idx = self.stores.len() as u32;
        self.stores.push(ContextStore {
            name: name.to_string(),
            definitions: None,
            labels: HashMap::new(),
            symbol_structures: HashMap::new(),
            structure_defs: HashMap::new(),
            process_code: HashMap::new(),
            process_signatures: HashMap::new(),
            protocol_defs: HashMap::new(),
            next_symbol_id: 1,
            next_structure_id: 1,
            next_process_id: 1,
            next_protocol_id: 1,
        });
        idx
    }

    /// Returns the number of semantic contexts registered in this table.
    pub fn context_count(&self) -> usize {
        self.stores.len()
    }

    /// Define a symbol in the given context, associating it with a structure.
    ///
    /// The structure describes the shape of data this symbol carries.
    /// Pass [`NULL_STRUCTURE`] for symbols that carry no data or whose
    /// structure is not yet defined.
    ///
    /// Maps from `_r_define_symbol` / `_d_define_symbol` (def.c).
    pub fn define_symbol(&mut self, _tree: &mut Tree, context: u32, name: &str, structure: Structure) -> Symbol {
        let store = &mut self.stores[context as usize];
        let id = store.next_symbol_id;
        store.next_symbol_id += 1;
        let sym = SemanticID::new(context, SEM_TYPE_SYMBOL, id);
        store.labels.insert(name.to_string(), sym);
        if structure != NULL_STRUCTURE {
            store.symbol_structures.insert(sym, structure);
        }
        sym
    }

    /// Define a structure in the given context.
    ///
    /// Maps from `_r_define_structure` / `_d_define_structure` (def.c).
    pub fn define_structure(&mut self, _tree: &mut Tree, context: u32, name: &str) -> Structure {
        let store = &mut self.stores[context as usize];
        let id = store.next_structure_id;
        store.next_structure_id += 1;
        let struc = SemanticID::new(context, SEM_TYPE_STRUCTURE, id);
        store.labels.insert(name.to_string(), struc);
        struc
    }

    /// Define a structure with its definition tree.
    ///
    /// The definition tree root should be a STRUCTURE_SEQUENCE, STRUCTURE_SYMBOL,
    /// STRUCTURE_OR, etc. node describing the compound structure.
    ///
    /// Maps from C: structure definitions stored in the definitions tree.
    pub fn define_structure_with_def(
        &mut self,
        tree: &mut Tree,
        context: u32,
        name: &str,
        def_root: NodeId,
    ) -> Structure {
        let struc = self.define_structure(tree, context, name);
        let store = &mut self.stores[context as usize];
        store.structure_defs.insert(struc, def_root);
        struc
    }

    /// Define a process in the given context.
    ///
    /// Maps from `_r_define_process` / `_d_define_process` (def.c).
    pub fn define_process(&mut self, _tree: &mut Tree, context: u32, name: &str) -> Process {
        let store = &mut self.stores[context as usize];
        let id = store.next_process_id;
        store.next_process_id += 1;
        let proc = SemanticID::new(context, SEM_TYPE_PROCESS, id);
        store.labels.insert(name.to_string(), proc);
        proc
    }

    /// Define a process with code and signature trees.
    ///
    /// The `code` tree is the process body (a RUN_TREE template) and
    /// `signature` is the PROCESS_SIGNATURE tree defining parameter types.
    /// Both are stored in the context and can be retrieved via
    /// [`get_process_code`](Self::get_process_code) and
    /// [`get_process_signature`](Self::get_process_signature).
    ///
    /// Maps from `_d_define_process` with code/signature (def.c).
    pub fn define_process_full(
        &mut self,
        _tree: &mut Tree,
        context: u32,
        name: &str,
        code: NodeId,
        signature: NodeId,
    ) -> Process {
        let proc_sym = self.define_process(_tree, context, name);
        let store = &mut self.stores[context as usize];
        store.process_code.insert(proc_sym, code);
        // Only store the signature if it's not sentinel (sentinel means "no signature")
        if signature != NodeId::sentinel() {
            store.process_signatures.insert(proc_sym, signature);
        }
        proc_sym
    }

    /// Store a process code tree for an already-defined process symbol.
    pub fn store_process_code(&mut self, proc_sym: Process, code: NodeId) {
        if let Some(store) = self.stores.get_mut(proc_sym.context as usize) {
            store.process_code.insert(proc_sym, code);
        }
    }

    /// Store a process signature tree for an already-defined process symbol.
    pub fn store_process_signature(&mut self, proc_sym: Process, sig: NodeId) {
        if let Some(store) = self.stores.get_mut(proc_sym.context as usize) {
            store.process_signatures.insert(proc_sym, sig);
        }
    }

    /// Retrieve the code tree root for a user-defined process.
    pub fn get_process_code(&self, proc_sym: Process) -> Option<NodeId> {
        let store = self.stores.get(proc_sym.context as usize)?;
        store.process_code.get(&proc_sym).copied()
    }

    /// Retrieve the signature tree root for a process.
    pub fn get_process_signature(&self, proc_sym: Process) -> Option<NodeId> {
        let store = self.stores.get(proc_sym.context as usize)?;
        store.process_signatures.get(&proc_sym).copied()
    }

    /// Define a protocol in the given context.
    ///
    /// Maps from `_d_define_protocol` (def.c).
    pub fn define_protocol(&mut self, _tree: &mut Tree, context: u32, name: &str) -> Protocol {
        let store = &mut self.stores[context as usize];
        let id = store.next_protocol_id;
        store.next_protocol_id += 1;
        let proto = SemanticID::new(context, SEM_TYPE_PROTOCOL, id);
        store.labels.insert(name.to_string(), proto);
        proto
    }

    /// Store a protocol definition tree for an already-defined protocol symbol.
    ///
    /// Maps from C: protocol definitions stored in SemTable via `_sem_get_def`.
    pub fn store_protocol_def(&mut self, proto_sym: Protocol, def: NodeId) {
        if let Some(store) = self.stores.get_mut(proto_sym.context as usize) {
            store.protocol_defs.insert(proto_sym, def);
        }
    }

    /// Retrieve the protocol definition tree root.
    ///
    /// Maps from C: `_sem_get_def(sem, protocol)` (semtable.c).
    pub fn get_protocol_def(&self, proto_sym: Protocol) -> Option<NodeId> {
        let store = self.stores.get(proto_sym.context as usize)?;
        store.protocol_defs.get(&proto_sym).copied()
    }

    /// Get the structure associated with a symbol.
    ///
    /// Returns `None` if the symbol has no structure association or the
    /// context doesn't exist.
    ///
    /// Maps from `_d_get_symbol_structure` (def.c).
    pub fn get_symbol_structure(&self, sym: Symbol) -> Option<Structure> {
        let store = self.stores.get(sym.context as usize)?;
        store.symbol_structures.get(&sym).copied()
    }

    /// Get the size in bytes for a system (primitive) structure.
    ///
    /// Returns `Some(size)` for fixed-size structures (INTEGER=4, FLOAT=4,
    /// CHAR=1, etc.) and `None` for variable-size or unknown structures.
    ///
    /// Maps from `_sys_structure_size` (def.c:197).
    pub fn get_sys_structure_size(structure: Structure) -> Option<usize> {
        use crate::base_defs;
        if semeq(structure, base_defs::BIT) { return Some(1); }
        if semeq(structure, base_defs::INTEGER) { return Some(4); }
        if semeq(structure, base_defs::INTEGER64) { return Some(8); }
        if semeq(structure, base_defs::FLOAT) { return Some(4); }
        if semeq(structure, base_defs::CHAR) { return Some(1); }
        if semeq(structure, base_defs::BOOLEAN) { return Some(1); }
        if semeq(structure, base_defs::SYMBOL) { return Some(8); }
        if semeq(structure, base_defs::TREE_PATH) { return None; } // variable
        if semeq(structure, base_defs::CSTRING) { return None; } // variable
        if semeq(structure, base_defs::XADDR) { return Some(12); }
        if semeq(structure, base_defs::UUID) { return Some(16); }
        None
    }

    /// Get the size in bytes for a structure, including compound structures.
    ///
    /// For system structures, returns the primitive size. For compound
    /// structures (STRUCTURE_SEQUENCE), sums the sizes of all components.
    /// Returns `None` for variable-size or structures containing variable
    /// elements.
    ///
    /// Maps from `_d_get_structure_size` (def.c:218).
    pub fn get_structure_size(&self, tree: &Tree, structure: Structure) -> Option<usize> {
        // Check compound structure definitions first
        let def_node = self.stores.get(structure.context as usize)
            .and_then(|s| s.structure_defs.get(&structure).copied());

        if let Some(def) = def_node {
            let def_sym = tree.symbol(def);

            if semeq(def_sym, crate::base_defs::STRUCTURE_SEQUENCE) {
                let mut total = 0usize;
                for i in 1..=tree.children(def) {
                    let child = tree.child(def, i);
                    if semeq(tree.symbol(child), crate::base_defs::STRUCTURE_SYMBOL) {
                        let sym = tree.surface(child).as_symbol();
                        let child_size = self.get_symbol_size_compound(tree, sym)?;
                        total += child_size;
                    } else {
                        return None;
                    }
                }
                Some(total)
            } else if semeq(def_sym, crate::base_defs::STRUCTURE_SYMBOL) {
                let sym = tree.surface(def).as_symbol();
                self.get_symbol_size_compound(tree, sym)
            } else {
                None // OR, ANYTHING, etc. have variable sizes
            }
        } else {
            // No compound definition — try system structures
            Self::get_sys_structure_size(structure)
        }
    }

    /// Get the size in bytes for a primitive structure (backwards-compatible).
    ///
    /// This is the simple version that only handles system structures.
    /// For compound structure support, use [`get_structure_size`](Self::get_structure_size).
    ///
    /// Maps from `_sys_structure_size` (def.c).
    pub fn get_structure_size_simple(structure: Structure) -> Option<usize> {
        Self::get_sys_structure_size(structure)
    }

    /// Get the size in bytes for a symbol's data, based on its structure.
    ///
    /// Maps from `_d_get_symbol_size` (def.c).
    pub fn get_symbol_size(&self, sym: Symbol) -> Option<usize> {
        let structure = self.get_symbol_structure(sym)?;
        Self::get_sys_structure_size(structure)
    }

    /// Get the size in bytes for a symbol, supporting compound structures.
    ///
    /// Recursively calculates sizes for symbols whose structures are compound
    /// (STRUCTURE_SEQUENCE).
    ///
    /// Maps from `_d_get_symbol_size` (def.c:210) with compound support.
    pub fn get_symbol_size_compound(&self, tree: &Tree, sym: Symbol) -> Option<usize> {
        let structure = self.get_symbol_structure(sym)?;
        // Use get_structure_size which checks compound defs first
        self.get_structure_size(tree, structure)
    }

    /// Get the name of a semantic ID
    pub fn get_name(&self, s: SemanticID) -> Option<&str> {
        let store = self.stores.get(s.context as usize)?;
        for (name, id) in &store.labels {
            if *id == s {
                return Some(name.as_str());
            }
        }
        None
    }

    /// Look up a semantic ID by label within a specific context
    pub fn get_by_label(&self, context: u32, label: &str) -> Option<SemanticID> {
        let store = self.stores.get(context as usize)?;
        store.labels.get(label).copied()
    }

    /// Reverse lookup: get the label for a SemanticID.
    ///
    /// Searches the context specified in the SemanticID for a matching label.
    /// Returns `None` if the ID is not found or the context doesn't exist.
    ///
    /// Maps from C: `_sem_get_label` (def.c).
    pub fn label_for(&self, id: SemanticID) -> Option<&str> {
        let store = self.stores.get(id.context as usize)?;
        store.labels.iter()
            .find(|(_, &v)| v == id)
            .map(|(k, _)| k.as_str())
    }

    /// Look up a SemanticID by its label string.
    ///
    /// Searches all contexts for the given label. Returns the first match.
    /// Maps from C: `_sem_get_by_label` (def.c).
    pub fn symbol_for_label(&self, label: &str) -> Option<SemanticID> {
        for store in &self.stores {
            if let Some(&id) = store.labels.get(label) {
                return Some(id);
            }
        }
        None
    }

    /// Serialize the SemTable to bytes for persistence.
    ///
    /// Format:
    /// - context_count (u32)
    /// - For each ContextStore:
    ///   - name_len (u32) + name_bytes
    ///   - next_symbol_id (u16), next_structure_id (u16), next_process_id (u16), next_protocol_id (u16)
    ///   - label_count (u32) + for each: label_len (u32) + label_bytes + SemanticID (8 bytes)
    ///   - symbol_structures_count (u32) + for each: SemanticID (8) + Structure (8)
    pub fn serialize(&self) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&(self.stores.len() as u32).to_le_bytes());

        for store in &self.stores {
            // Name
            let name_bytes = store.name.as_bytes();
            data.extend_from_slice(&(name_bytes.len() as u32).to_le_bytes());
            data.extend_from_slice(name_bytes);

            // Next IDs
            data.extend_from_slice(&store.next_symbol_id.to_le_bytes());
            data.extend_from_slice(&store.next_structure_id.to_le_bytes());
            data.extend_from_slice(&store.next_process_id.to_le_bytes());
            data.extend_from_slice(&store.next_protocol_id.to_le_bytes());

            // Labels
            data.extend_from_slice(&(store.labels.len() as u32).to_le_bytes());
            for (label, id) in &store.labels {
                let label_bytes = label.as_bytes();
                data.extend_from_slice(&(label_bytes.len() as u32).to_le_bytes());
                data.extend_from_slice(label_bytes);
                Self::write_semantic_id(&mut data, id);
            }

            // Symbol structures
            data.extend_from_slice(&(store.symbol_structures.len() as u32).to_le_bytes());
            for (sym, struc) in &store.symbol_structures {
                Self::write_semantic_id(&mut data, sym);
                Self::write_semantic_id(&mut data, struc);
            }
        }

        data
    }

    /// Deserialize a SemTable from bytes.
    pub fn deserialize(data: &[u8]) -> Result<Self, String> {
        let mut pos = 0;

        let ctx_count = Self::read_u32(data, &mut pos)?;
        let mut stores = Vec::with_capacity(ctx_count as usize);

        for _ in 0..ctx_count {
            let name_len = Self::read_u32(data, &mut pos)? as usize;
            if pos + name_len > data.len() { return Err("truncated name".into()); }
            let name = String::from_utf8_lossy(&data[pos..pos + name_len]).to_string();
            pos += name_len;

            let next_symbol_id = Self::read_u16(data, &mut pos)?;
            let next_structure_id = Self::read_u16(data, &mut pos)?;
            let next_process_id = Self::read_u16(data, &mut pos)?;
            let next_protocol_id = Self::read_u16(data, &mut pos)?;

            let label_count = Self::read_u32(data, &mut pos)?;
            let mut labels = HashMap::with_capacity(label_count as usize);
            for _ in 0..label_count {
                let label_len = Self::read_u32(data, &mut pos)? as usize;
                if pos + label_len > data.len() { return Err("truncated label".into()); }
                let label = String::from_utf8_lossy(&data[pos..pos + label_len]).to_string();
                pos += label_len;
                let id = Self::read_semantic_id(data, &mut pos)?;
                labels.insert(label, id);
            }

            let ss_count = Self::read_u32(data, &mut pos)?;
            let mut symbol_structures = HashMap::with_capacity(ss_count as usize);
            for _ in 0..ss_count {
                let sym = Self::read_semantic_id(data, &mut pos)?;
                let struc = Self::read_semantic_id(data, &mut pos)?;
                symbol_structures.insert(sym, struc);
            }

            stores.push(ContextStore {
                name,
                definitions: None,
                labels,
                symbol_structures,
                structure_defs: HashMap::new(),
                process_code: HashMap::new(),
                process_signatures: HashMap::new(),
                protocol_defs: HashMap::new(),
                next_symbol_id,
                next_structure_id,
                next_process_id,
                next_protocol_id,
            });
        }

        Ok(SemTable { stores })
    }

    /// Serialize the SemTable with definition trees for full persistence.
    ///
    /// This extends [`serialize`] by also including structure_defs,
    /// process_code, process_signatures, and protocol_defs. Each definition
    /// tree is serialized as its subtree bytes.
    ///
    /// Maps from C: accumulator.c which persists the full SemTable
    /// including definition trees on shutdown.
    pub fn serialize_with_tree(&self, tree: &Tree) -> Vec<u8> {
        let mut data = self.serialize();

        for store in &self.stores {
            Self::write_node_map(&mut data, tree, &store.structure_defs);
            Self::write_node_map(&mut data, tree, &store.process_code);
            Self::write_node_map(&mut data, tree, &store.process_signatures);
            Self::write_node_map(&mut data, tree, &store.protocol_defs);
        }

        data
    }

    /// Deserialize a SemTable with definition trees.
    ///
    /// Restores structure_defs, process_code, process_signatures, and
    /// protocol_defs by deserializing subtrees into the provided tree.
    pub fn deserialize_with_tree(data: &[u8], tree: &mut Tree) -> Result<Self, String> {
        let mut sem = Self::deserialize(data)?;

        // Re-parse to find where the base data ends
        let mut pos = 0;
        let ctx_count = Self::read_u32(data, &mut pos)?;
        for _ in 0..ctx_count {
            let name_len = Self::read_u32(data, &mut pos)? as usize;
            pos += name_len;
            pos += 8; // 4 × u16 next_ids
            let label_count = Self::read_u32(data, &mut pos)?;
            for _ in 0..label_count {
                let label_len = Self::read_u32(data, &mut pos)? as usize;
                pos += label_len + 8; // label + SemanticID
            }
            let ss_count = Self::read_u32(data, &mut pos)?;
            pos += ss_count as usize * 16; // sym + struc = 16 bytes each
        }

        // Read definition tree data per context (if present)
        if pos < data.len() {
            for store in &mut sem.stores {
                if pos >= data.len() { break; }
                store.structure_defs = Self::read_node_map(data, &mut pos, tree)?;
                store.process_code = Self::read_node_map(data, &mut pos, tree)?;
                store.process_signatures = Self::read_node_map(data, &mut pos, tree)?;
                store.protocol_defs = Self::read_node_map(data, &mut pos, tree)?;
            }
        }

        Ok(sem)
    }

    fn write_node_map(data: &mut Vec<u8>, tree: &Tree, map: &HashMap<SemanticID, NodeId>) {
        data.extend_from_slice(&(map.len() as u32).to_le_bytes());
        for (sym, &node) in map {
            Self::write_semantic_id(data, sym);
            let tree_data = crate::serialize::serialize(tree, node);
            data.extend_from_slice(&(tree_data.len() as u32).to_le_bytes());
            data.extend_from_slice(&tree_data);
        }
    }

    fn read_node_map(
        data: &[u8],
        pos: &mut usize,
        tree: &mut Tree,
    ) -> Result<HashMap<SemanticID, NodeId>, String> {
        let count = Self::read_u32(data, pos)?;
        let mut map = HashMap::with_capacity(count as usize);
        for _ in 0..count {
            let sym = Self::read_semantic_id(data, pos)?;
            let tree_len = Self::read_u32(data, pos)? as usize;
            if *pos + tree_len > data.len() { return Err("truncated tree data".into()); }
            let node = crate::serialize::deserialize(tree, &data[*pos..*pos + tree_len]);
            *pos += tree_len;
            map.insert(sym, node);
        }
        Ok(map)
    }

    fn write_semantic_id(data: &mut Vec<u8>, id: &SemanticID) {
        data.extend_from_slice(&id.context.to_le_bytes());
        data.extend_from_slice(&id.semtype.to_le_bytes());
        data.extend_from_slice(&id.id.to_le_bytes());
    }

    fn read_u32(data: &[u8], pos: &mut usize) -> Result<u32, String> {
        if *pos + 4 > data.len() { return Err("truncated u32".into()); }
        let val = u32::from_le_bytes([data[*pos], data[*pos+1], data[*pos+2], data[*pos+3]]);
        *pos += 4;
        Ok(val)
    }

    fn read_u16(data: &[u8], pos: &mut usize) -> Result<u16, String> {
        if *pos + 2 > data.len() { return Err("truncated u16".into()); }
        let val = u16::from_le_bytes([data[*pos], data[*pos+1]]);
        *pos += 2;
        Ok(val)
    }

    fn read_semantic_id(data: &[u8], pos: &mut usize) -> Result<SemanticID, String> {
        let context = Self::read_u32(data, pos)?;
        let semtype = Self::read_u16(data, pos)?;
        let id = Self::read_u16(data, pos)?;
        Ok(SemanticID::new(context, semtype, id))
    }

    /// Define a receptor type, creating a new semantic context for it.
    ///
    /// Returns the SemanticID for the receptor definition and the context
    /// number of the new context.
    ///
    /// Maps from C: `_d_define_receptor` (def.c:457).
    pub fn define_receptor(&mut self, _tree: &mut Tree, context: u32, name: &str) -> (SemanticID, u32) {
        // Create a new context for this receptor's definitions
        let new_ctx = self.new_context(name);

        // Register the receptor in the parent context
        let store = &mut self.stores[context as usize];
        // Use a receptor-type SemanticID
        let id = store.next_symbol_id; // receptors share the symbol id space in the simple model
        store.next_symbol_id += 1;
        let receptor_id = SemanticID::new(context, SEM_TYPE_RECEPTOR, id);
        store.labels.insert(name.to_string(), receptor_id);

        (receptor_id, new_ctx)
    }

    /// Build a semtrex tree that matches the structure definition of a symbol.
    ///
    /// Given a symbol, looks up its structure and recursively builds a semtrex
    /// that would match any tree conforming to that structure.
    ///
    /// Maps from C: `_d_build_def_semtrex` (def.c:433).
    pub fn build_def_semtrex(&self, tree: &mut Tree, sym: Symbol) -> Option<NodeId> {
        use crate::base_defs::*;

        // Start with a literal match for the symbol itself
        let stx = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(stx, SEMTREX_SYMBOL, sym);

        // Look up the symbol's structure and build the child semtrex
        if let Some(structure) = self.get_symbol_structure(sym) {
            if !semeq(structure, NULL_STRUCTURE) {
                // Check if the structure has a definition tree (compound structure)
                let def_root = self.stores.get(structure.context as usize)
                    .and_then(|s| s.structure_defs.get(&structure).copied());
                if let Some(def) = def_root {
                    self.build_def_semtrex_recursive(tree, def, stx);
                }
                // For primitive structures, no children needed — the literal match suffices
            }
        }

        Some(stx)
    }

    /// Recursively build semtrex from a structure definition tree node.
    ///
    /// Handles STRUCTURE_SYMBOL, STRUCTURE_SEQUENCE, STRUCTURE_OR,
    /// STRUCTURE_ANYTHING, STRUCTURE_ZERO_OR_MORE, STRUCTURE_ONE_OR_MORE.
    ///
    /// Maps from C: `__d_build_def_semtrex` (def.c:362).
    fn build_def_semtrex_recursive(
        &self,
        tree: &mut Tree,
        def: NodeId,
        parent: NodeId,
    ) -> NodeId {
        use crate::base_defs::*;

        let def_sym = tree.symbol(def);

        if semeq(def_sym, STRUCTURE_SYMBOL) {
            // A STRUCTURE_SYMBOL node contains a symbol surface
            let sym = tree.surface(def).as_symbol();
            if !semeq(sym, NULL_SYMBOL) {
                // Recursively build the semtrex for this symbol
                let child_stx = tree.new_child(parent, SEMTREX_SYMBOL_LITERAL);
                tree.new_symbol(child_stx, SEMTREX_SYMBOL, sym);

                // Check if the child symbol has compound structure
                if let Some(structure) = self.get_symbol_structure(sym) {
                    if !semeq(structure, NULL_STRUCTURE) {
                        let child_def = self.stores.get(structure.context as usize)
                            .and_then(|s| s.structure_defs.get(&structure).copied());
                        if let Some(d) = child_def {
                            self.build_def_semtrex_recursive(tree, d, child_stx);
                        }
                    }
                }
                return child_stx;
            }
        } else if semeq(def_sym, STRUCTURE_SEQUENCE) {
            let c = tree.children(def);
            if c > 0 {
                let seq = tree.new_child(parent, SEMTREX_SEQUENCE);
                let children: Vec<NodeId> = (1..=c).map(|i| tree.child(def, i)).collect();
                for child in children {
                    self.build_def_semtrex_recursive(tree, child, seq);
                }
                return seq;
            }
        } else if semeq(def_sym, STRUCTURE_OR) {
            let c = tree.children(def);
            if c == 1 {
                let zoe = tree.new_child(parent, SEMTREX_ZERO_OR_ONE);
                let child = tree.child(def, 1);
                self.build_def_semtrex_recursive(tree, child, zoe);
                return zoe;
            } else if c > 1 {
                // Binary OR tree built from the bottom up.
                // Build each alternative as a root, then chain with SEMTREX_OR nodes.
                let children: Vec<NodeId> = (1..=c).map(|i| tree.child(def, i as usize)).collect();

                // Start with the last child as a standalone subtree
                let last_child = children[c as usize - 1];
                let mut last = {
                    let tmp = tree.new_root(SEMTREX_SYMBOL_LITERAL); // placeholder
                    // Actually build the real semtrex for the last alternative
                    tree.free(tmp);
                    let holder = tree.new_root(NULL_SYMBOL); // temporary parent
                    self.build_def_semtrex_recursive(tree, last_child, holder);
                    let built = if tree.children(holder) > 0 {
                        let c = tree.child(holder, 1);
                        tree.detach(holder, 1);
                        tree.free(holder);
                        c
                    } else {
                        tree.free(holder);
                        return parent;
                    };
                    built
                };

                for i in (0..c as usize - 1).rev() {
                    let or_node = tree.new_root(SEMTREX_OR);
                    self.build_def_semtrex_recursive(tree, children[i], or_node);
                    tree.reparent(last, or_node);
                    last = or_node;
                }
                tree.reparent(last, parent);
                return last;
            }
        } else if semeq(def_sym, STRUCTURE_ANYTHING) {
            let zom = tree.new_child(parent, SEMTREX_ZERO_OR_MORE);
            tree.new_child(zom, SEMTREX_SYMBOL_ANY);
            let c = tree.children(def);
            if c > 0 {
                let child = tree.child(def, 1);
                self.build_def_semtrex_recursive(tree, child, zom);
            }
            return zom;
        } else if semeq(def_sym, STRUCTURE_ZERO_OR_MORE) {
            let zom = tree.new_child(parent, SEMTREX_ZERO_OR_MORE);
            if tree.children(def) > 0 {
                let child = tree.child(def, 1);
                self.build_def_semtrex_recursive(tree, child, zom);
            }
            return zom;
        } else if semeq(def_sym, STRUCTURE_ONE_OR_MORE) {
            let oom = tree.new_child(parent, SEMTREX_ONE_OR_MORE);
            if tree.children(def) > 0 {
                let child = tree.child(def, 1);
                self.build_def_semtrex_recursive(tree, child, oom);
            }
            return oom;
        }

        parent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Tree;

    // Maps to testSemTableCreate (semtable_spec.h:10)
    #[test]
    fn test_sem_table_create() {
        let mut sem = SemTable::new();
        assert_eq!(sem.context_count(), 0);

        let ctx = sem.new_context("SYS");
        assert_eq!(ctx, 0);
        assert_eq!(sem.context_count(), 1);

        let ctx2 = sem.new_context("TEST");
        assert_eq!(ctx2, 1);
        assert_eq!(sem.context_count(), 2);
    }

    // Maps to testSemTableGetName (semtable_spec.h:23)
    #[test]
    fn test_sem_table_get_name() {
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("SYS");

        let sym = sem.define_symbol(&mut tree, ctx, "TEST_INT", NULL_STRUCTURE);
        assert_eq!(sem.get_name(sym), Some("TEST_INT"));
        assert_eq!(sem.get_name(NULL_SYMBOL), None);
    }

    // Maps to testSemGetByLabel (semtable_spec.h:50)
    #[test]
    fn test_sem_get_by_label() {
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("SYS");

        let sym = sem.define_symbol(&mut tree, ctx, "DEFINITIONS", NULL_STRUCTURE);
        assert_eq!(sem.get_by_label(ctx, "DEFINITIONS"), Some(sym));
        assert_eq!(sem.get_by_label(ctx, "NONEXISTENT"), None);
    }

    #[test]
    fn test_semantic_id_basics() {
        let s = SemanticID::new(0, SEM_TYPE_SYMBOL, 42);
        assert!(s.is_symbol());
        assert!(!s.is_structure());
        assert!(!s.is_process());

        assert!(semeq(s, s));
        assert!(!semeq(s, NULL_SYMBOL));

        assert!(NULL_SYMBOL.is_symbol());
        assert!(NULL_STRUCTURE.is_structure());
        assert!(NULL_PROCESS.is_process());
    }

    #[test]
    fn test_semantic_id_display() {
        let s = SemanticID::new(0, SEM_TYPE_SYMBOL, 42);
        assert_eq!(format!("{}", s), "(0.2.42)");
    }

    // === Tests for generated base_defs ===

    // Maps to testDefSysDefs (def_spec.h:209) - verify generated defs loaded correctly
    #[test]
    fn test_base_defs_contexts() {
        use crate::base_defs::*;
        assert_eq!(NUM_DEFAULT_CONTEXTS, 7);
        assert_eq!(Context::SYS_CONTEXT as u32, 0);
        assert_eq!(Context::TEST_CONTEXT as u32, 3);
        assert_eq!(Context::INTERNET_CONTEXT as u32, 6);
    }

    #[test]
    fn test_base_defs_structures() {
        use crate::base_defs::*;
        // Primitive structures should be in SYS context (0) with SEM_TYPE_STRUCTURE
        assert_eq!(BIT.context, 0);
        assert_eq!(BIT.semtype, SEM_TYPE_STRUCTURE);
        assert_eq!(BIT.id, 1);

        assert_eq!(INTEGER.context, 0);
        assert_eq!(INTEGER.semtype, SEM_TYPE_STRUCTURE);

        assert_eq!(CSTRING.context, 0);
        assert_eq!(CSTRING.semtype, SEM_TYPE_STRUCTURE);

        // Different structures should have different IDs
        assert_ne!(BIT, INTEGER);
        assert_ne!(INTEGER, FLOAT);
        assert_ne!(CSTRING, SYMBOL);
    }

    #[test]
    fn test_base_defs_symbols() {
        use crate::base_defs::*;
        // Key SYS symbols
        assert!(DEFINITIONS.is_symbol());
        assert_eq!(DEFINITIONS.context, 0);

        assert!(BOOLEAN.is_symbol());
        assert!(CARRIER.is_symbol());
        assert!(SIGNAL.is_symbol());

        // Semtrex symbols
        assert!(SEMTREX_SYMBOL_LITERAL.is_symbol());
        assert!(SEMTREX_OR.is_symbol());
        assert!(SEMTREX_WALK.is_symbol());

        // TEST context symbols
        assert!(TEST_INT_SYMBOL.is_symbol());
        assert_eq!(TEST_INT_SYMBOL.context, 3); // TEST_CONTEXT
        assert!(TEST_STR_SYMBOL.is_symbol());
    }

    #[test]
    fn test_base_defs_processes() {
        use crate::base_defs::*;
        // Key system processes
        assert!(NOOP.is_process());
        assert_eq!(NOOP.context, 0); // SYS

        assert!(IF.is_process());
        assert!(ADD_INT.is_process());
        assert!(SUB_INT.is_process());
        assert!(CONCAT_STR.is_process());
        assert!(RESPOND.is_process());

        // Process IDs should be unique within context
        assert_ne!(IF, ADD_INT);
        assert_ne!(ADD_INT, SUB_INT);
    }

    #[test]
    fn test_base_defs_name_lookup() {
        use crate::base_defs::*;
        assert_eq!(base_def_name(BOOLEAN), Some("BOOLEAN"));
        assert_eq!(base_def_name(INTEGER), Some("INTEGER"));
        assert_eq!(base_def_name(IF), Some("IF"));
        assert_eq!(base_def_name(ADD_INT), Some("ADD_INT"));
        assert_eq!(base_def_name(TEST_INT_SYMBOL), Some("TEST_INT_SYMBOL"));
    }

    #[test]
    fn test_base_defs_process_intention() {
        use crate::base_defs::*;
        assert_eq!(process_intention(NOOP), Some("no-op"));
        assert_eq!(process_intention(IF), Some("if"));
        assert_eq!(process_intention(ADD_INT), Some("addition"));
        assert_eq!(process_intention(CONCAT_STR), Some("concatinate strings"));
    }

    // === Phase E: Definition system tests ===

    // Maps to testGetSymbolStructure (def_spec.h)
    #[test]
    fn test_sem_get_symbol_structure() {
        use crate::base_defs;
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        let sym = sem.define_symbol(&mut tree, ctx, "MY_INT", base_defs::INTEGER);
        assert_eq!(sem.get_symbol_structure(sym), Some(base_defs::INTEGER));

        let sym2 = sem.define_symbol(&mut tree, ctx, "MY_NONE", NULL_STRUCTURE);
        assert_eq!(sem.get_symbol_structure(sym2), None);
    }

    // Maps to testGetSize (def_spec.h)
    #[test]
    fn test_get_structure_size_primitives() {
        use crate::base_defs;
        assert_eq!(SemTable::get_sys_structure_size(base_defs::INTEGER), Some(4));
        assert_eq!(SemTable::get_sys_structure_size(base_defs::INTEGER64), Some(8));
        assert_eq!(SemTable::get_sys_structure_size(base_defs::FLOAT), Some(4));
        assert_eq!(SemTable::get_sys_structure_size(base_defs::CHAR), Some(1));
        assert_eq!(SemTable::get_sys_structure_size(base_defs::BOOLEAN), Some(1));
        assert_eq!(SemTable::get_sys_structure_size(base_defs::SYMBOL), Some(8));
        assert_eq!(SemTable::get_sys_structure_size(base_defs::BIT), Some(1));
    }

    #[test]
    fn test_get_structure_size_variable() {
        use crate::base_defs;
        // Variable-size structures return None
        assert_eq!(SemTable::get_sys_structure_size(base_defs::CSTRING), None);
        assert_eq!(SemTable::get_sys_structure_size(base_defs::TREE_PATH), None);
    }

    #[test]
    fn test_get_symbol_size() {
        use crate::base_defs;
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        let int_sym = sem.define_symbol(&mut tree, ctx, "MY_INT", base_defs::INTEGER);
        assert_eq!(sem.get_symbol_size(int_sym), Some(4));

        let str_sym = sem.define_symbol(&mut tree, ctx, "MY_STR", base_defs::CSTRING);
        assert_eq!(sem.get_symbol_size(str_sym), None); // variable

        let bare_sym = sem.define_symbol(&mut tree, ctx, "MY_BARE", NULL_STRUCTURE);
        assert_eq!(sem.get_symbol_size(bare_sym), None); // no structure
    }

    #[test]
    fn test_define_protocol() {
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        let proto = sem.define_protocol(&mut tree, ctx, "MY_PROTOCOL");
        assert!(proto.is_protocol());
        assert_eq!(sem.get_name(proto), Some("MY_PROTOCOL"));
    }

    #[test]
    fn test_define_ids_sequential() {
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        let s1 = sem.define_symbol(&mut tree, ctx, "A", NULL_STRUCTURE);
        let s2 = sem.define_symbol(&mut tree, ctx, "B", NULL_STRUCTURE);
        assert_eq!(s1.id, 1);
        assert_eq!(s2.id, 2);

        // Structure and process ids are independent
        let st1 = sem.define_structure(&mut tree, ctx, "SA");
        assert_eq!(st1.id, 1);
        let p1 = sem.define_process(&mut tree, ctx, "PA");
        assert_eq!(p1.id, 1);
    }

    // Maps to testDefineReceptor (def_spec.h)
    #[test]
    fn test_define_receptor_context() {
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("SYS");

        let (receptor_id, new_ctx) = sem.define_receptor(&mut tree, ctx, "MY_RECEPTOR");
        assert!(receptor_id.is_receptor());
        assert_eq!(sem.get_name(receptor_id), Some("MY_RECEPTOR"));

        // New context should exist
        assert!(new_ctx > ctx);
        assert_eq!(sem.stores[new_ctx as usize].name, "MY_RECEPTOR");

        // Can define symbols in the new context
        let sym = sem.define_symbol(&mut tree, new_ctx, "INNER_SYM", NULL_STRUCTURE);
        assert_eq!(sym.context, new_ctx);
        assert_eq!(sem.get_name(sym), Some("INNER_SYM"));
    }

    // Maps to testDefSemtrex (def_spec.h)
    #[test]
    fn test_build_def_semtrex() {
        use crate::base_defs::*;
        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        // Define a symbol with INTEGER structure
        let my_int = sem.define_symbol(&mut tree, ctx, "MY_INT", INTEGER);

        // Build a semtrex that matches MY_INT
        let stx = sem.build_def_semtrex(&mut tree, my_int).unwrap();
        assert!(semeq(tree.symbol(stx), SEMTREX_SYMBOL_LITERAL));

        // Should have a SEMTREX_SYMBOL child with the symbol value
        let sym_child = tree.child(stx, 1);
        assert!(semeq(tree.symbol(sym_child), SEMTREX_SYMBOL));
        assert_eq!(*tree.surface(sym_child), crate::Surface::Symbol(my_int));
    }

    // Maps to testDefSemtrex (def_spec.h) — compound structure support
    #[test]
    fn test_build_def_semtrex_compound() {
        use crate::base_defs::*;

        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        // Define child symbols
        let x_sym = sem.define_symbol(&mut tree, ctx, "X", INTEGER);
        let y_sym = sem.define_symbol(&mut tree, ctx, "Y", INTEGER);

        // Create a compound structure: SEQUENCE of (X, Y)
        let seq_def = tree.new_root(STRUCTURE_SEQUENCE);
        let ss1 = tree.new_child(seq_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss1) = crate::Surface::Symbol(x_sym);
        let ss2 = tree.new_child(seq_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss2) = crate::Surface::Symbol(y_sym);

        let compound = sem.define_structure_with_def(&mut tree, ctx, "POINT", seq_def);
        let point_sym = sem.define_symbol(&mut tree, ctx, "POINT", compound);

        // Build semtrex for POINT
        let stx = sem.build_def_semtrex(&mut tree, point_sym).unwrap();

        // Root should be SEMTREX_SYMBOL_LITERAL for POINT
        assert!(semeq(tree.symbol(stx), SEMTREX_SYMBOL_LITERAL));
        let sym_child = tree.child(stx, 1);
        assert_eq!(*tree.surface(sym_child), crate::Surface::Symbol(point_sym));

        // Should have a SEMTREX_SEQUENCE child with 2 literal matches
        let seq = tree.child(stx, 2);
        assert!(semeq(tree.symbol(seq), SEMTREX_SEQUENCE));
        assert_eq!(tree.children(seq), 2);

        // First child: literal match for X
        let x_lit = tree.child(seq, 1);
        assert!(semeq(tree.symbol(x_lit), SEMTREX_SYMBOL_LITERAL));
        let x_s = tree.child(x_lit, 1);
        assert_eq!(*tree.surface(x_s), crate::Surface::Symbol(x_sym));

        // Second child: literal match for Y
        let y_lit = tree.child(seq, 2);
        assert!(semeq(tree.symbol(y_lit), SEMTREX_SYMBOL_LITERAL));
        let y_s = tree.child(y_lit, 1);
        assert_eq!(*tree.surface(y_s), crate::Surface::Symbol(y_sym));
    }

    // Test OR structure builds correctly
    #[test]
    fn test_build_def_semtrex_or() {
        use crate::base_defs::*;

        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        let a_sym = sem.define_symbol(&mut tree, ctx, "A", INTEGER);
        let b_sym = sem.define_symbol(&mut tree, ctx, "B", CSTRING);

        // Create OR structure: A | B
        let or_def = tree.new_root(STRUCTURE_OR);
        let ss1 = tree.new_child(or_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss1) = crate::Surface::Symbol(a_sym);
        let ss2 = tree.new_child(or_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss2) = crate::Surface::Symbol(b_sym);

        let or_struc = sem.define_structure_with_def(&mut tree, ctx, "A_OR_B", or_def);
        let either_sym = sem.define_symbol(&mut tree, ctx, "EITHER", or_struc);

        // Build semtrex
        let stx = sem.build_def_semtrex(&mut tree, either_sym).unwrap();
        assert!(semeq(tree.symbol(stx), SEMTREX_SYMBOL_LITERAL));

        // Should have a SEMTREX_OR child
        let or_node = tree.child(stx, 2);
        assert!(semeq(tree.symbol(or_node), SEMTREX_OR));
    }

    // Test structure with single OR child (optional)
    #[test]
    fn test_build_def_semtrex_optional() {
        use crate::base_defs::*;

        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        let a_sym = sem.define_symbol(&mut tree, ctx, "A", INTEGER);

        // Single-child OR → ZERO_OR_ONE (optional)
        let or_def = tree.new_root(STRUCTURE_OR);
        let ss = tree.new_child(or_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss) = crate::Surface::Symbol(a_sym);

        let opt_struc = sem.define_structure_with_def(&mut tree, ctx, "OPTIONAL_A", or_def);
        let opt_sym = sem.define_symbol(&mut tree, ctx, "OPT", opt_struc);

        let stx = sem.build_def_semtrex(&mut tree, opt_sym).unwrap();
        let zoe = tree.child(stx, 2);
        assert!(semeq(tree.symbol(zoe), SEMTREX_ZERO_OR_ONE));
    }

    // Maps to testGetSize (def_spec.h) — compound structures
    #[test]
    fn test_get_structure_size_compound() {
        use crate::base_defs::*;

        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        // Define two integer symbols
        let x_sym = sem.define_symbol(&mut tree, ctx, "X", INTEGER);
        let y_sym = sem.define_symbol(&mut tree, ctx, "Y", INTEGER);

        // Create compound structure: SEQUENCE(X, Y)
        let seq_def = tree.new_root(STRUCTURE_SEQUENCE);
        let ss1 = tree.new_child(seq_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss1) = crate::Surface::Symbol(x_sym);
        let ss2 = tree.new_child(seq_def, STRUCTURE_SYMBOL);
        *tree.surface_mut(ss2) = crate::Surface::Symbol(y_sym);

        let compound = sem.define_structure_with_def(&mut tree, ctx, "PAIR", seq_def);

        // Compound size = 4 (INT) + 4 (INT) = 8
        assert_eq!(sem.get_structure_size(&tree, compound), Some(8));

        // Symbol with this compound structure
        let pair_sym = sem.define_symbol(&mut tree, ctx, "MY_PAIR", compound);
        assert_eq!(sem.get_symbol_size_compound(&tree, pair_sym), Some(8));

        // Variable structure returns None
        assert_eq!(SemTable::get_sys_structure_size(CSTRING), None);
    }

    // Test compound structure with mixed types
    #[test]
    fn test_get_structure_size_mixed_compound() {
        use crate::base_defs::*;

        let mut sem = SemTable::new();
        let mut tree = Tree::new();
        let ctx = sem.new_context("TEST");

        // SEQUENCE(INT, INT64, FLOAT, CHAR)
        let a = sem.define_symbol(&mut tree, ctx, "A", INTEGER);
        let b = sem.define_symbol(&mut tree, ctx, "B", INTEGER64);
        let c = sem.define_symbol(&mut tree, ctx, "C", FLOAT);
        let d = sem.define_symbol(&mut tree, ctx, "D", CHAR);

        let seq_def = tree.new_root(STRUCTURE_SEQUENCE);
        for sym in [a, b, c, d] {
            let ss = tree.new_child(seq_def, STRUCTURE_SYMBOL);
            *tree.surface_mut(ss) = crate::Surface::Symbol(sym);
        }

        let compound = sem.define_structure_with_def(&mut tree, ctx, "QUAD", seq_def);
        // 4 + 8 + 4 + 1 = 17
        assert_eq!(sem.get_structure_size(&tree, compound), Some(17));
    }
}
