//! The folder tree: every file and folder with its size, and each folder's total.

pub type NodeId = u32;
pub const ROOT: NodeId = 0;
const NONE: u32 = u32::MAX;

pub const DIR: u8 = 1;
/// A shortcut to somewhere else (junction, symbolic link). Its target isn't counted here.
pub const LINK: u8 = 2;
/// The file has more than one name on the drive. Its size is counted once, under this one.
pub const MANY_NAMES: u8 = 4;
/// Made by the scan to group things that have no folder of their own.
pub const SYNTHETIC: u8 = 8;

/// One file or folder as a scan found it. `size` is the file's length, `disk` the space it takes.
#[derive(Clone, Copy, Debug)]
pub struct Raw {
    pub name: (u32, u16),
    pub parent: u32,
    pub size: u64,
    pub disk: u64,
    /// Seconds since 1970, or 0 when unknown.
    pub modified: i64,
    pub flags: u8,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    name: (u32, u16),
    flags: u8,
    parent: u32,
    size: u64,
    disk: u64,
    files: u32,
    folders: u32,
    modified: i64,
    first: u32,
    count: u32,
}

/// Names are kept in one buffer; a million small strings would cost far more memory.
#[derive(Default)]
pub struct Names(Vec<u8>);

impl Names {
    pub fn push(&mut self, name: &str) -> (u32, u16) {
        let at = self.0.len() as u32;
        self.0.extend_from_slice(name.as_bytes());
        (at, name.len() as u16)
    }
    /// Appends another buffer and returns how far its offsets moved.
    pub fn append(&mut self, other: &Names) -> u32 {
        let at = self.0.len() as u32;
        self.0.extend_from_slice(&other.0);
        at
    }
    fn get(&self, (at, len): (u32, u16)) -> &str {
        std::str::from_utf8(&self.0[at as usize..at as usize + len as usize]).unwrap_or("?")
    }
}

pub struct Tree {
    nodes: Vec<Node>,
    children: Vec<u32>,
    names: Names,
}

impl Tree {
    /// `raw[0]` is the drive. Anything whose parent is missing, or that sits in a loop, is
    /// grouped under a visible "Unknown folder" entry, so the total still includes it.
    pub fn build(mut raw: Vec<Raw>, mut names: Names) -> Tree {
        assert!(!raw.is_empty());
        raw[0].parent = NONE;
        let known = raw.len() as u32;
        let mut lost = NONE;
        let mut adopt = |raw: &mut Vec<Raw>, i: usize| {
            if lost == NONE {
                lost = raw.len() as u32;
                raw.push(Raw {
                    name: names.push("Unknown folder"),
                    parent: ROOT,
                    size: 0,
                    disk: 0,
                    modified: 0,
                    flags: DIR | SYNTHETIC,
                });
            }
            raw[i].parent = lost;
        };
        for i in 1..raw.len() {
            let p = raw[i].parent;
            if p >= known || p == i as u32 || raw[p as usize].flags & DIR == 0 {
                adopt(&mut raw, i);
            }
        }
        // Break loops: walk up from every node, remembering which walk marked what.
        let mut mark = vec![0u32; raw.len() + 1];
        mark[0] = NONE;
        for i in 1..raw.len() {
            let walk = i as u32;
            let mut at = i;
            while mark[at] == 0 {
                mark[at] = walk;
                at = raw[at].parent as usize;
            }
            if mark[at] == walk && at != 0 {
                adopt(&mut raw, at);
            }
            let mut at = i;
            while mark[at] == walk {
                mark[at] = NONE;
                at = raw[at].parent as usize;
            }
        }

        let mut nodes: Vec<Node> = raw
            .iter()
            .map(|r| Node {
                name: r.name,
                flags: r.flags,
                parent: r.parent,
                size: r.size,
                disk: r.disk,
                files: (r.flags & DIR == 0) as u32,
                folders: 0,
                modified: r.modified,
                first: 0,
                count: 0,
            })
            .collect();
        drop(raw);

        for i in 1..nodes.len() {
            let p = nodes[i].parent as usize;
            nodes[p].count += 1;
        }
        let mut at = 0;
        for n in &mut nodes {
            n.first = at;
            at += n.count;
        }
        let mut children = vec![0u32; at as usize];
        let mut next: Vec<u32> = nodes.iter().map(|n| n.first).collect();
        for (i, n) in nodes.iter().enumerate().skip(1) {
            let slot = &mut next[n.parent as usize];
            children[*slot as usize] = i as u32;
            *slot += 1;
        }

        // Parents before children, then add up from the end.
        let mut order = Vec::with_capacity(nodes.len());
        order.push(ROOT);
        let mut seen = 0;
        while seen < order.len() {
            let n = &nodes[order[seen] as usize];
            order.extend_from_slice(&children[n.first as usize..(n.first + n.count) as usize]);
            seen += 1;
        }
        debug_assert_eq!(order.len(), nodes.len());
        for &i in order.iter().skip(1).rev() {
            let n = nodes[i as usize];
            let p = &mut nodes[n.parent as usize];
            p.size = p.size.saturating_add(n.size);
            p.disk = p.disk.saturating_add(n.disk);
            p.files += n.files;
            p.folders += n.folders + (n.flags & DIR != 0) as u32;
            p.modified = p.modified.max(n.modified);
        }
        use rayon::prelude::*;
        let mut rest = children.as_mut_slice();
        let mut groups = Vec::new();
        for n in &nodes {
            let (group, tail) = rest.split_at_mut(n.count as usize);
            rest = tail;
            if group.len() > 1 {
                groups.push(group);
            }
        }
        groups.into_par_iter().for_each(|g| {
            g.sort_unstable_by_key(|&c| {
                let n = &nodes[c as usize];
                (std::cmp::Reverse((n.disk, n.size)), c)
            })
        });
        Tree {
            nodes,
            children,
            names,
        }
    }

    fn at(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    pub fn contains(&self, id: NodeId) -> bool {
        (id as usize) < self.nodes.len()
    }
    pub fn name(&self, id: NodeId) -> &str {
        self.names.get(self.at(id).name)
    }
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        Some(self.at(id).parent).filter(|&p| p != NONE)
    }
    /// Largest first.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        let n = self.at(id);
        &self.children[n.first as usize..(n.first + n.count) as usize]
    }
    /// Length of the files, as Windows shows under "Size".
    pub fn size(&self, id: NodeId) -> u64 {
        self.at(id).size
    }
    /// Space taken on the drive, as Windows shows under "Size on disk".
    pub fn disk(&self, id: NodeId) -> u64 {
        self.at(id).disk
    }
    pub fn files(&self, id: NodeId) -> u32 {
        self.at(id).files
    }
    pub fn folders(&self, id: NodeId) -> u32 {
        self.at(id).folders
    }
    /// For a folder, the newest change to anything inside it.
    pub fn modified(&self, id: NodeId) -> i64 {
        self.at(id).modified
    }
    pub fn flags(&self, id: NodeId) -> u8 {
        self.at(id).flags
    }
    pub fn is_dir(&self, id: NodeId) -> bool {
        self.flags(id) & DIR != 0
    }

    /// From the drive down to `id`, without the drive itself. `None` for entries the scan made
    /// up, which exist nowhere on the drive.
    pub fn path(&self, id: NodeId) -> Option<Vec<&str>> {
        let mut out = Vec::new();
        let mut at = id;
        while at != ROOT {
            if self.flags(at) & SYNTHETIC != 0 {
                return None;
            }
            out.push(self.name(at));
            at = self.at(at).parent;
        }
        out.reverse();
        Some(out)
    }

    /// Finds an entry by its path below the drive, ignoring case as Windows does.
    pub fn find<'a>(&self, path: impl IntoIterator<Item = &'a str>) -> Option<NodeId> {
        let mut at = ROOT;
        for part in path {
            let part = part.to_lowercase();
            at = *self
                .children(at)
                .iter()
                .find(|&&c| self.name(c).to_lowercase() == part)?;
        }
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(names: &mut Names, name: &str, parent: u32, disk: u64, flags: u8) -> Raw {
        Raw {
            name: names.push(name),
            parent,
            size: disk,
            disk,
            modified: disk as i64,
            flags,
        }
    }

    #[test]
    fn adds_up_and_sorts() {
        let mut n = Names::default();
        let r = vec![
            raw(&mut n, "C:", 0, 0, DIR),
            raw(&mut n, "small", 2, 1, 0),
            raw(&mut n, "dir", 0, 10, DIR),
            raw(&mut n, "big", 2, 100, 0),
            raw(&mut n, "top", 0, 7, 0),
        ];
        let t = Tree::build(r, n);
        assert_eq!((t.disk(ROOT), t.files(ROOT), t.folders(ROOT)), (118, 3, 1));
        let d = t.find(["DIR"]).unwrap();
        assert_eq!(t.disk(d), 111);
        assert_eq!(t.modified(d), 100);
        let kids: Vec<_> = t.children(d).iter().map(|&c| t.name(c)).collect();
        assert_eq!(kids, ["big", "small"]);
        assert_eq!(t.path(t.children(d)[0]).unwrap(), ["dir", "big"]);
    }

    #[test]
    fn keeps_what_has_no_folder() {
        let mut n = Names::default();
        let r = vec![
            raw(&mut n, "C:", 0, 0, DIR),
            raw(&mut n, "orphan", 99, 5, 0),
            raw(&mut n, "a", 3, 1, DIR),
            raw(&mut n, "b", 2, 2, DIR),
            raw(&mut n, "in loop", 3, 4, 0),
            raw(&mut n, "under a file", 1, 8, 0),
            raw(&mut n, "own parent", 6, 16, DIR),
        ];
        let t = Tree::build(r, n);
        assert_eq!(t.disk(ROOT), 36);
        let lost = t.find(["Unknown folder"]).unwrap();
        assert_eq!(t.disk(lost), 36);
        assert_eq!(t.path(t.children(lost)[0]), None);
    }
}
