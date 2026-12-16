//! MFT slots are already numbered. Keep a dense table and one UTF-8 name buffer.
//! Only the current directory needs a ranked list of children.
use super::{MAX_CELLS, ROOT};
use winrust_common::mft::Record;

const NONE: u32 = u32::MAX; // slot 0 is $MFT, a real file
const BAD_CLUS: u32 = 8;
pub const PREVIEW_SLOTS: usize = 32_768;

#[derive(Clone, Default)]
struct Node {
    size: u64,
    parent: u32,
    offset: u32,
    len: u16,
    dir: bool,
    next: u32,
}

pub struct Tree {
    nodes: Vec<Node>,
    names: String,
    first: Vec<u32>,
}

fn out_of_memory() -> String {
    std::io::Error::from(std::io::ErrorKind::OutOfMemory).to_string()
}

impl Tree {
    // Roll up a small copy. The original stays unaggregated until the last
    // extension segment has been merged. Only names read so far are copied.
    pub fn prefix(&self, count: usize) -> Result<Self, String> {
        let mut tree = Self {
            nodes: self.nodes[..count].to_vec(),
            first: Vec::with_capacity(count),
            names: self.names.clone(),
        };
        tree.finish()?;
        Ok(tree)
    }

    // Preview indices and even MFT slots from an earlier scan are not identities.
    // Follow names from the root, stopping at the closest surviving directory.
    pub fn restore(&self, old: &Self, mut id: u32) -> u32 {
        let mut parts = Vec::new();
        while id != ROOT {
            parts.push(old.name(id));
            id = old.parent(id);
        }
        for name in parts.into_iter().rev() {
            let Some(mut child) = self.first.get(id as usize).copied() else { break };
            while child != NONE && !(self.is_dir(child) && self.name(child) == name) {
                child = self.nodes[child as usize].next;
            }
            if child == NONE {
                break;
            }
            id = child;
        }
        id
    }

    pub fn new(slots: usize) -> Result<Self, String> {
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(slots).map_err(|_| out_of_memory())?;
        // Reserve the whole table, but only touch the prefix before the first map.
        nodes.resize(slots.min(PREVIEW_SLOTS), Node::default());
        let mut first = Vec::new();
        first.try_reserve_exact(slots).map_err(|_| out_of_memory())?;
        let mut names = String::new();
        names.try_reserve_exact(slots.saturating_mul(32)).map_err(|_| out_of_memory())?;
        Ok(Self { nodes, first, names })
    }

    pub fn ensure_slots(&mut self, n: usize) {
        if self.nodes.len() < n { self.nodes.resize(n, Node::default()); }
    }

    pub fn insert(&mut self, id: u32, r: Record<'_>) -> Result<(), String> {
        // An extension record can precede its base in a later batch.
        self.ensure_slots(id as usize + 1);
        let n = &mut self.nodes[id as usize];
        if n.len == 0 {
            let pos = self.names.len();
            n.offset = u32::try_from(pos).map_err(|_| out_of_memory())?;
            r.append_name(&mut self.names);
            n.len = (self.names.len() - pos) as u16; // at most 255 UTF-16 units
            n.parent = r.parent;
        }
        n.dir |= r.dir;
        if id != ROOT && id != BAD_CLUS {
            n.size = n.size.saturating_add(r.alloc);
        }
        Ok(())
    }

    // Count child edges, then roll up from leaves. Each child contributes once.
    // Orphaned records and cycles never acquire a path to the root.
    pub fn finish(&mut self) -> Result<(), String> {
        self.first.resize(self.nodes.len(), NONE);
        let mut pending = Vec::new();
        pending.try_reserve_exact(self.nodes.len()).map_err(|_| out_of_memory())?;
        pending.resize(self.nodes.len(), 0u32);
        for (id, n) in self.nodes.iter().enumerate() {
            if id != ROOT as usize
                && n.len != 0
                && let Some(p) = pending.get_mut(n.parent as usize)
            {
                *p += 1;
            }
        }
        for start in 0..self.nodes.len() {
            let mut id = start;
            while id != ROOT as usize && pending[id] == 0 && self.nodes[id].len != 0 {
                pending[id] = NONE;
                let parent = self.nodes[id].parent as usize;
                if parent >= self.nodes.len() {
                    break;
                }
                let size = self.nodes[id].size;
                if size != 0 {
                    self.nodes[parent].size = self.nodes[parent].size.saturating_add(size);
                    self.nodes[id].next = std::mem::replace(&mut self.first[parent], id as u32);
                }
                pending[parent] -= 1;
                id = parent;
            }
        }
        Ok(())
    }

    pub fn items(&self, dir: u32) -> Vec<(u32, u64)> {
        let mut id = self.first[dir as usize];
        let mut items = Vec::new();
        while id != NONE {
            items.push((id, self.size(id)));
            id = self.nodes[id as usize].next;
        }
        let key = |&(id, size): &(u32, u64)| (std::cmp::Reverse(size), id);
        if items.len() > MAX_CELLS {
            items.select_nth_unstable_by_key(MAX_CELLS, key);
            items.truncate(MAX_CELLS);
        }
        items.sort_unstable_by_key(key);
        items
    }

    pub fn name(&self, id: u32) -> &str {
        let n = &self.nodes[id as usize];
        let start = n.offset as usize;
        &self.names[start..start + n.len as usize]
    }

    pub fn size(&self, id: u32) -> u64 {
        self.nodes[id as usize].size
    }

    pub fn is_dir(&self, id: u32) -> bool {
        self.nodes[id as usize].dir
    }

    pub fn parent(&self, id: u32) -> u32 {
        self.nodes[id as usize].parent
    }

    pub fn path(&self, mut id: u32, drive: char) -> String {
        let mut parts = Vec::new();
        while id != ROOT && parts.len() < 128 {
            parts.push(self.name(id));
            id = self.parent(id);
        }
        parts.reverse();
        format!("{drive}:\\{}", parts.join("\\"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(t: &mut Tree, id: u32, parent: u32, name: &str, size: u64) {
        let offset = t.names.len() as u32;
        t.names.push_str(name);
        t.nodes[id as usize] = Node { size, parent, offset, len: name.len() as u16, ..Default::default() };
    }

    #[test]
    fn growing_the_slot_table_keeps_early_records_and_never_shrinks_it() {
        let mut t = Tree::new(PREVIEW_SLOTS * 3).unwrap();
        assert_eq!(t.nodes.len(), PREVIEW_SLOTS);
        add(&mut t, 7, ROOT, "early", 4);
        t.ensure_slots(PREVIEW_SLOTS * 3);
        t.ensure_slots(PREVIEW_SLOTS * 2);
        assert_eq!(t.nodes.len(), PREVIEW_SLOTS * 3);
        assert_eq!(t.size(7), 4);
    }

    #[test]
    fn replacing_a_preview_follows_the_active_path_even_when_ids_change() {
        let mut old = Tree::new(20).unwrap();
        add(&mut old, 7, ROOT, "users", 0);
        add(&mut old, 9, 7, "nested", 0);
        let mut next = Tree::new(20).unwrap();
        add(&mut next, 7, ROOT, "unrelated", 2);
        add(&mut next, 8, ROOT, "users", 0);
        add(&mut next, 10, 8, "nested", 4);
        next.nodes[8].dir = true;
        next.nodes[10].dir = true;
        next.finish().unwrap();
        assert_eq!(next.restore(&old, ROOT), ROOT);
        assert_eq!(next.restore(&old, 9), 10);
        next.nodes[10].dir = false;
        assert_eq!(next.restore(&old, 9), 8);
        assert_eq!(old.restore(&next, 8), ROOT);
    }

    #[test]
    fn partial_totals_do_not_modify_the_full_tree() {
        let mut tree = Tree::new(20).unwrap();
        add(&mut tree, 7, ROOT, "folder", 0);
        add(&mut tree, 8, 7, "early", 4);
        add(&mut tree, 9, 15, "missing parent", 20);
        let preview = tree.prefix(10).unwrap();
        assert_eq!(preview.size(ROOT), 4);
        assert_eq!(tree.size(ROOT), 0);
        add(&mut tree, 15, ROOT, "late", 2);
        tree.finish().unwrap();
        assert_eq!(tree.size(ROOT), 26);
    }

    #[test]
    fn rollup_visits_every_edge_once_and_handles_missing_parents_and_cycles() {
        let mut t = Tree::new(24).unwrap();
        add(&mut t, ROOT, ROOT, ".", 0);
        add(&mut t, 0, ROOT, "$MFT", 2);
        add(&mut t, 6, 7, "leaf", 10);
        add(&mut t, 7, ROOT, "子", 1);
        add(&mut t, 9, 7, "empty", 0);
        add(&mut t, 10, 11, "cycle", 8);
        add(&mut t, 11, 10, "cycle", 9);
        add(&mut t, 12, u32::MAX, "orphan", 10);
        add(&mut t, 13, 7, "other", 6);
        t.finish().unwrap();
        assert_eq!(t.size(ROOT), 19);
        assert_eq!(t.items(ROOT), [(7, 17), (0, 2)]);
        assert_eq!(t.items(7), [(6, 10), (13, 6)]);
        assert_eq!(t.path(6, 'X'), r"X:\子\leaf");
    }

    #[test]
    fn visible_limit_does_not_truncate_the_directory_total() {
        let mut t = Tree::new(1024).unwrap();
        for i in 10..1024 {
            add(&mut t, i, ROOT, "file", i as u64);
        }
        t.finish().unwrap();
        let items = t.items(ROOT);
        assert_eq!(items.len(), MAX_CELLS);
        assert_eq!(items[0], (1023, 1023));
        assert_eq!(items[MAX_CELLS - 1], (724, 724));
        assert_eq!(t.size(ROOT), (10..1024u64).sum());
    }

    #[test]
    #[ignore = "set WINRUST_TEST_DRIVE to the letter of a large NTFS drive, run elevated"]
    fn live_preview_and_cancellation() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let drive = std::env::var("WINRUST_TEST_DRIVE").unwrap().parse::<char>().unwrap();
        assert!(drive.is_ascii_alphabetic());
        let mut early = None;
        let mut t = crate::records::read_tree(drive, || false, |_| {}, Some(|tree| early = Some(tree))).unwrap();
        let early = early.unwrap();
        assert!(!early.items(ROOT).is_empty());
        // Independently sum allocations before rollup. Directories can own data streams too.
        let mut sum = 0u64;
        let mut directory_bytes = 0;
        let mut connected = 0;
        for node in &t.nodes {
            if node.len == 0 || node.size == 0 {
                continue;
            }
            let mut parent = node.parent;
            for _ in 0..t.nodes.len() {
                if parent == ROOT {
                    sum += node.size;
                    if node.dir {
                        directory_bytes += node.size;
                    }
                    connected += 1;
                    break;
                }
                let Some(p) = t.nodes.get(parent as usize) else { break };
                if p.len == 0 || !p.dir {
                    break;
                }
                parent = p.parent;
            }
        }
        eprintln!("{connected} connected records with allocation, {directory_bytes} bytes owned by directories");
        t.finish().unwrap();
        assert!(t.size(ROOT) >= early.size(ROOT));
        assert_eq!(sum, t.size(ROOT));
        let stop = AtomicBool::new(false);
        let cancelled = crate::records::scan(drive, || stop.load(Relaxed), |n| stop.store(n >= 2, Relaxed), None::<fn(Tree)>);
        assert!(cancelled.is_err());
    }

    #[test]
    #[ignore = "set WINRUST_TEST_DRIVE to the letter of a quiescent NTFS test volume, run elevated"]
    fn compare_with_console_reader() {
        use winrust_common::mft::{scan, totals};
        let drive = std::env::var("WINRUST_TEST_DRIVE").unwrap().parse::<char>().unwrap();
        assert!(drive.is_ascii_alphabetic());
        let old = scan(drive).unwrap();
        let expected = totals(&old, false);
        let t = crate::records::scan(drive, || false, |_| {}, None::<fn(Tree)>).unwrap();
        assert_eq!(old.len(), t.nodes.iter().filter(|n| n.len > 0).count());
        for (&id, r) in &old {
            assert!(t.name(id) == r.name, "name at {id}");
            assert_eq!(t.parent(id), r.parent);
            assert_eq!(t.is_dir(id), r.dir);
            assert_eq!(t.size(id), expected.get(&id).copied().unwrap_or_default(), "size at {id}");
        }
        assert!(crate::records::scan(drive, || true, |_| {}, None::<fn(Tree)>).is_err());
    }
}
