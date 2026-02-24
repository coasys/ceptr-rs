//! Accumulator: persistence layer for receptor instances.
//!
//! The accumulator manages the lifecycle of the VMHost's persistent
//! state: booting from a storage directory, serializing receptor
//! instances, and cleanly shutting down.
//!
//! ## Lifecycle
//!
//! 1. [`boot`] — restore VMHost from a storage path (or create fresh)
//! 2. (normal operation via VMHost)
//! 3. [`shut_down`] — serialize all receptor state and clean up
//!
//! ## Instance Persistence
//!
//! Receptor instances can be serialized to bytes and restored:
//! - [`serialize_instances`] — convert instance store to bytes
//! - [`unserialize_instances`] — restore from bytes
//!
//! ## Token Management
//!
//! Tokens provide capability-based access control for instances:
//! - [`TokenStore`] — manages tokens and their dependencies
//!
//! Maps from C: `accumulator.c` (`_a_boot`, `_a_shut_down`,
//! `_a_serialize_instances`, `_a_unserialize_instances`,
//! `_a_gen_token`, `_a_get_token_xaddr`, `_a_add_dependency`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::receptor::Xaddr;
use crate::vmhost::VMHost;

use ceptr_tree::SemanticID;

/// Boot the VMHost from a storage directory.
///
/// If the directory contains serialized receptor state, restores the
/// receptors from disk. Otherwise creates a fresh VMHost with
/// built-in receptors (system + clock).
///
/// Maps from `_a_boot` (accumulator.c:60).
pub fn boot(storage_path: Option<&Path>) -> VMHost {
    if let Some(path) = storage_path {
        let state_file = path.join("vmhost.state");
        if state_file.exists() {
            if let Ok(data) = std::fs::read(&state_file) {
                if data.starts_with(b"ceptr-vmhost-v2\n") && data.len() >= 20 {
                    let header_len = b"ceptr-vmhost-v2\n".len();
                    let count = u32::from_le_bytes([
                        data[header_len], data[header_len+1],
                        data[header_len+2], data[header_len+3],
                    ]) as usize;

                    // Try to restore each receptor
                    let mut vm = VMHost::new();

                    // Restore additional receptors (beyond sys + clock + shell which VMHost::new creates)
                    let builtin_count = vm.receptor_count();
                    for i in builtin_count..count {
                        let receptor_file = path.join(format!("receptor-{}.bin", i));
                        if let Ok(rdata) = std::fs::read(&receptor_file) {
                            // Read the route info from the routes file
                            let route_file = path.join(format!("route-{}.bin", i));
                            let sym = if let Ok(route_data) = std::fs::read(&route_file) {
                                if route_data.len() >= 8 {
                                    SemanticID::new(
                                        u32::from_le_bytes([route_data[0], route_data[1], route_data[2], route_data[3]]),
                                        u16::from_le_bytes([route_data[4], route_data[5]]),
                                        u16::from_le_bytes([route_data[6], route_data[7]]),
                                    )
                                } else {
                                    SemanticID::new(99, 2, i as u16)
                                }
                            } else {
                                SemanticID::new(99, 2, i as u16)
                            };

                            let r = crate::receptor::Receptor::deserialize(&rdata, sym);
                            let idx = vm.receptors.len();
                            vm.receptors.push(r);
                            vm.routes.push(crate::vmhost::Route {
                                address: sym,
                                receptor_idx: idx,
                            });
                        }
                    }

                    // GAP 2.11: Restore active receptor status
                    let active_file = path.join("active.bin");
                    if let Ok(active_data) = std::fs::read(&active_file) {
                        let mut offset = 0;
                        while offset + 4 <= active_data.len() {
                            let idx = u32::from_le_bytes([
                                active_data[offset], active_data[offset+1],
                                active_data[offset+2], active_data[offset+3],
                            ]) as usize;
                            vm.activate(idx);
                            offset += 4;
                        }
                    }

                    return vm;
                }
            }
        }
    }

    VMHost::new()
}

/// Shut down the VMHost, serializing state to disk.
///
/// Writes each receptor's serialized tree to a separate file,
/// along with route information and a vmhost.state header.
///
/// Maps from `_a_shut_down` (accumulator.c:134).
pub fn shut_down(vm: &mut VMHost, storage_path: Option<&Path>) {
    if let Some(path) = storage_path {
        let _ = std::fs::create_dir_all(path);

        // Serialize each receptor and its route info
        let count = vm.receptor_count();
        for i in 0..count {
            if let Some(r) = vm.receptor(i) {
                let data = r.serialize();
                let receptor_file = path.join(format!("receptor-{}.bin", i));
                let _ = std::fs::write(&receptor_file, &data);
            }
            // Save route info for this receptor
            if let Some(route) = vm.routes.get(i) {
                let mut route_data = Vec::with_capacity(8);
                route_data.extend_from_slice(&route.address.context.to_le_bytes());
                route_data.extend_from_slice(&route.address.semtype.to_le_bytes());
                route_data.extend_from_slice(&route.address.id.to_le_bytes());
                let route_file = path.join(format!("route-{}.bin", i));
                let _ = std::fs::write(&route_file, &route_data);
            }
        }

        // Write state header
        let mut header = b"ceptr-vmhost-v2\n".to_vec();
        header.extend_from_slice(&(count as u32).to_le_bytes());
        let state_file = path.join("vmhost.state");
        let _ = std::fs::write(&state_file, &header);

        // GAP 2.11: Save active receptor indices
        let mut active_data = Vec::new();
        for i in 0..count {
            if vm.is_active(i) {
                active_data.extend_from_slice(&(i as u32).to_le_bytes());
            }
        }
        let active_file = path.join("active.bin");
        let _ = std::fs::write(&active_file, &active_data);
    }

    vm.shutdown();
}

/// Serialize a receptor's instance store to bytes.
///
/// Format: [count: u32] [instance_0_data...] [instance_1_data...] ...
/// Each instance: [symbol: 8 bytes] [tree_data_len: u32] [tree_data...]
///
/// Maps from `_a_serialize_instances` (accumulator.c).
pub fn serialize_instances(vm: &VMHost, receptor_idx: usize) -> Vec<u8> {
    let mut data = Vec::new();

    if let Some(r) = vm.receptor(receptor_idx) {
        let count = r.instance_count() as u32;
        data.extend_from_slice(&count.to_le_bytes());

        // Serialize each instance by iterating over all symbol buckets
        for (symbol, bucket) in &r.instances {
            for entry in bucket.iter() {
                if let Some(node) = entry {
                    let tree_data = ceptr_tree::serialize::serialize(&r.tree, *node);
                    // Write xaddr symbol (context:4 + semtype:2 + id:2 = 8 bytes)
                    data.extend_from_slice(&symbol.context.to_le_bytes());
                    data.extend_from_slice(&symbol.semtype.to_le_bytes());
                    data.extend_from_slice(&symbol.id.to_le_bytes());
                    // Write tree data length + data
                    data.extend_from_slice(&(tree_data.len() as u32).to_le_bytes());
                    data.extend_from_slice(&tree_data);
                }
            }
        }
    }

    data
}

/// Deserialize instance count from bytes.
///
/// Returns the number of instances stored in the serialized data.
///
/// Maps from `_a_unserialize_instances` (accumulator.c).
pub fn unserialize_instances(data: &[u8]) -> u32 {
    if data.len() >= 4 {
        u32::from_le_bytes([data[0], data[1], data[2], data[3]])
    } else {
        0
    }
}

/// Fully deserialize instances from bytes into a receptor.
///
/// Reads the binary format written by `serialize_instances` and reconstructs
/// instance trees in the receptor.
///
/// Returns the number of instances restored.
pub fn unserialize_instances_into(data: &[u8], receptor: &mut crate::receptor::Receptor) -> u32 {
    if data.len() < 4 { return 0; }
    let count = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let mut pos = 4;
    let mut restored = 0;

    for _ in 0..count {
        if pos + 12 > data.len() { break; } // need at least symbol (8) + data_len (4)
        // Read symbol
        let ctx = u32::from_le_bytes([data[pos], data[pos+1], data[pos+2], data[pos+3]]);
        pos += 4;
        let semtype = u16::from_le_bytes([data[pos], data[pos+1]]);
        pos += 2;
        let id = u16::from_le_bytes([data[pos], data[pos+1]]);
        pos += 2;
        let symbol = SemanticID::new(ctx, semtype, id);

        // Read tree data length
        if pos + 4 > data.len() { break; }
        let tree_len = u32::from_le_bytes([data[pos], data[pos+1], data[pos+2], data[pos+3]]) as usize;
        pos += 4;

        if pos + tree_len > data.len() { break; }
        let tree_data = &data[pos..pos + tree_len];
        pos += tree_len;

        // Deserialize tree
        let node = ceptr_tree::serialize::deserialize(&mut receptor.tree, tree_data);
        receptor.new_instance(symbol, node);
        restored += 1;
    }

    restored
}

/// Serialize a tree to a file.
///
/// Maps from `__a_serializet` (accumulator.c).
pub fn serialize_tree_to_file(tree: &ceptr_tree::Tree, root: ceptr_tree::NodeId, path: &Path) -> std::io::Result<()> {
    let data = ceptr_tree::serialize::serialize(tree, root);
    std::fs::write(path, &data)
}

/// Deserialize a tree from a file.
///
/// Maps from `__a_unserializet` (accumulator.c).
pub fn deserialize_tree_from_file(tree: &mut ceptr_tree::Tree, path: &Path) -> std::io::Result<ceptr_tree::NodeId> {
    let data = std::fs::read(path)?;
    Ok(ceptr_tree::serialize::deserialize(tree, &data))
}

/// Get the default storage path for the ceptr runtime.
///
/// Maps from the default data directory used in C's accumulator.
pub fn default_storage_path() -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push("ceptr-data");
    path
}

// === Token Management ===

/// A unique token for capability-based instance access.
///
/// Maps from C's token management in accumulator.c.
pub type Token = u64;

/// Manages tokens and their dependencies for capability-based access control.
///
/// Each token maps to an Xaddr and can have dependent tokens that
/// are invalidated when the parent is deleted.
///
/// Maps from C: `_a_gen_token`, `_a_get_token_xaddr`, `_a_add_dependency`,
/// `_a_delete_dependency`, `_a_delete_token` (accumulator.c).
pub struct TokenStore {
    /// Token → (Xaddr, dependencies)
    tokens: HashMap<Token, TokenEntry>,
    /// Next token value
    next_token: Token,
}

struct TokenEntry {
    xaddr: Xaddr,
    dependencies: Vec<Token>,
}

impl TokenStore {
    /// Create a new empty token store.
    pub fn new() -> Self {
        TokenStore {
            tokens: HashMap::new(),
            next_token: 1,
        }
    }

    /// Generate a new token for an instance.
    ///
    /// Maps from `_a_gen_token` (accumulator.c).
    pub fn gen_token(&mut self, xaddr: Xaddr) -> Token {
        let token = self.next_token;
        self.next_token += 1;
        self.tokens.insert(token, TokenEntry {
            xaddr,
            dependencies: Vec::new(),
        });
        token
    }

    /// Get the Xaddr associated with a token.
    ///
    /// Maps from `_a_get_token_xaddr` (accumulator.c).
    pub fn get_xaddr(&self, token: Token) -> Option<Xaddr> {
        self.tokens.get(&token).map(|e| e.xaddr)
    }

    /// Add a dependency to a token.
    ///
    /// When the parent token is deleted, dependents are also invalidated.
    ///
    /// Maps from `_a_add_dependency` (accumulator.c).
    pub fn add_dependency(&mut self, token: Token, dependent: Token) -> bool {
        if let Some(entry) = self.tokens.get_mut(&token) {
            entry.dependencies.push(dependent);
            true
        } else {
            false
        }
    }

    /// Remove a dependency from a token.
    ///
    /// Maps from `_a_delete_dependency` (accumulator.c).
    pub fn delete_dependency(&mut self, token: Token, dependent: Token) -> bool {
        if let Some(entry) = self.tokens.get_mut(&token) {
            entry.dependencies.retain(|&d| d != dependent);
            true
        } else {
            false
        }
    }

    /// Delete a token and all its dependencies.
    ///
    /// Maps from `_a_delete_token` (accumulator.c).
    pub fn delete_token(&mut self, token: Token) -> bool {
        if let Some(entry) = self.tokens.remove(&token) {
            // Recursively delete dependencies
            for dep in entry.dependencies {
                self.delete_token(dep);
            }
            true
        } else {
            false
        }
    }

    /// Number of active tokens.
    pub fn count(&self) -> usize {
        self.tokens.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Maps to testAccBootStrap (accumulator_spec.h)
    #[test]
    fn test_acc_boot() {
        let vm = boot(None);
        // Fresh VMHost should have system + clock + shell receptors
        assert_eq!(vm.receptor_count(), 3);
        assert_eq!(vm.active_count(), 2);
    }

    #[test]
    fn test_acc_boot_shutdown_cycle() {
        let tmp = std::env::temp_dir().join("ceptr-test-acc-v2");
        let _ = std::fs::remove_dir_all(&tmp);

        let mut vm = boot(Some(&tmp));
        assert_eq!(vm.receptor_count(), 3);

        shut_down(&mut vm, Some(&tmp));
        assert_eq!(vm.active_count(), 0);

        // State file should exist with v2 header
        let state_file = tmp.join("vmhost.state");
        assert!(state_file.exists());
        let data = std::fs::read(&state_file).unwrap();
        assert!(data.starts_with(b"ceptr-vmhost-v2\n"));

        // Receptor files should exist
        assert!(tmp.join("receptor-0.bin").exists());
        assert!(tmp.join("receptor-1.bin").exists());

        // Boot again from the same path
        let vm2 = boot(Some(&tmp));
        assert_eq!(vm2.receptor_count(), 3);

        // Cleanup
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // Maps to testAccInstances (accumulator_spec.h)
    #[test]
    fn test_acc_serialize_instances() {
        let vm = boot(None);

        let data = serialize_instances(&vm, 0);
        assert!(!data.is_empty());

        let count = unserialize_instances(&data);
        assert_eq!(count, 0); // system receptor has no instances initially
    }

    #[test]
    fn test_acc_default_storage() {
        let path = default_storage_path();
        assert!(path.to_str().unwrap().contains("ceptr-data"));
    }

    #[test]
    fn test_acc_serialize_tree_file() {
        let tmp = std::env::temp_dir().join("ceptr-test-tree-file");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);

        let mut tree = ceptr_tree::Tree::new();
        let root = tree.new_root(ceptr_tree::base_defs::TEST_INT_SYMBOL);
        *tree.surface_mut(root) = ceptr_tree::Surface::Integer(42);

        let file_path = tmp.join("test.bin");
        serialize_tree_to_file(&tree, root, &file_path).unwrap();
        assert!(file_path.exists());

        let mut tree2 = ceptr_tree::Tree::new();
        let root2 = deserialize_tree_from_file(&mut tree2, &file_path).unwrap();
        assert_eq!(*tree2.surface(root2), ceptr_tree::Surface::Integer(42));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    // Token management tests
    #[test]
    fn test_acc_token_crud() {
        use ceptr_tree::semantic::SEM_TYPE_SYMBOL;

        let mut store = TokenStore::new();
        let data_sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
        let xaddr = Xaddr { symbol: data_sym, addr: 1 };

        // Generate token
        let token = store.gen_token(xaddr);
        assert_eq!(store.count(), 1);
        assert_eq!(store.get_xaddr(token), Some(xaddr));

        // Delete token
        assert!(store.delete_token(token));
        assert_eq!(store.count(), 0);
        assert_eq!(store.get_xaddr(token), None);
    }

    #[test]
    fn test_acc_token_dependencies() {
        use ceptr_tree::semantic::SEM_TYPE_SYMBOL;

        let mut store = TokenStore::new();
        let sym = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);

        let x1 = Xaddr { symbol: sym, addr: 1 };
        let x2 = Xaddr { symbol: sym, addr: 2 };
        let x3 = Xaddr { symbol: sym, addr: 3 };

        let t1 = store.gen_token(x1);
        let t2 = store.gen_token(x2);
        let t3 = store.gen_token(x3);

        // Add t2 and t3 as dependencies of t1
        assert!(store.add_dependency(t1, t2));
        assert!(store.add_dependency(t1, t3));
        assert_eq!(store.count(), 3);

        // Remove dependency
        assert!(store.delete_dependency(t1, t3));

        // Delete t1 should cascade to t2
        assert!(store.delete_token(t1));
        assert_eq!(store.count(), 1); // only t3 remains
        assert_eq!(store.get_xaddr(t3), Some(x3));
    }
}
