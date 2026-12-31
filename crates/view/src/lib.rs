//! Turns a finished scan into what the screen shows. Kept apart from the app window so it can be
//! tested, and tried in a browser, without one.

use serde::Serialize;
use sniffer_scan::kind::{self, Kind};
use sniffer_scan::{Method, NodeId, ROOT_ID, Scan, layout, tree};

/// The most rows sent for one folder. The rest are summed up in one line.
const ROWS: usize = 200;

#[derive(Serialize)]
pub struct Summary {
    pub drive: String,
    pub files: u32,
    pub folders: u32,
    pub disk: u64,
    pub protected: u64,
    pub bin: u64,
    pub seconds: f64,
    /// Whether the fast scan was used, and why not.
    pub fast: bool,
    pub fallback: Option<String>,
    pub used: Option<u64>,
    pub unreadable: Vec<String>,
    pub unreadable_count: usize,
}

#[derive(Serialize)]
pub struct Row {
    pub id: NodeId,
    pub name: String,
    pub disk: u64,
    pub size: u64,
    pub files: u32,
    pub folders: u32,
    pub modified: i64,
    pub dir: bool,
    pub link: bool,
    pub many_names: bool,
    /// Made by the scan, so there is nothing to open in File Explorer.
    pub made_up: bool,
    pub kind: u8,
    /// Has something inside to show.
    pub opens: bool,
}

#[derive(Serialize)]
pub struct Folder {
    pub rows: Vec<Row>,
    pub more: usize,
    pub more_disk: u64,
}

#[derive(Serialize)]
pub struct Details {
    #[serde(flatten)]
    pub row: Row,
    pub path: Option<String>,
    /// From the drive down to this entry's folder.
    pub above: Vec<(NodeId, String)>,
}

#[derive(Serialize)]
pub struct Block {
    pub id: NodeId,
    pub name: String,
    pub disk: u64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub depth: u8,
    pub kind: u8,
    pub open: bool,
    pub dir: bool,
}

pub struct View {
    scan: Scan,
}

impl View {
    pub fn new(scan: Scan) -> View {
        View { scan }
    }

    pub fn summary(&self) -> Summary {
        let (s, t) = (&self.scan, &self.scan.tree);
        let of = |k: Kind| {
            t.children(ROOT_ID)
                .iter()
                .filter(|&&c| kind::top(t, c) == k)
                .map(|&c| t.disk(c))
                .sum()
        };
        Summary {
            drive: t.name(ROOT_ID).into(),
            files: t.files(ROOT_ID),
            folders: t.folders(ROOT_ID),
            disk: t.disk(ROOT_ID),
            protected: of(Kind::Protected),
            bin: of(Kind::RecycleBin),
            seconds: s.elapsed.as_secs_f64(),
            fast: s.method == Method::Index,
            fallback: s.fallback.clone(),
            used: s.used,
            unreadable: s.unreadable.iter().take(1000).cloned().collect(),
            unreadable_count: s.unreadable.len(),
        }
    }

    fn row(&self, id: NodeId) -> Row {
        let t = &self.scan.tree;
        let flags = t.flags(id);
        Row {
            id,
            name: t.name(id).into(),
            disk: t.disk(id),
            size: t.size(id),
            files: t.files(id),
            folders: t.folders(id),
            modified: t.modified(id),
            dir: t.is_dir(id),
            link: flags & tree::LINK != 0,
            many_names: flags & tree::MANY_NAMES != 0,
            made_up: t.path(id).is_none(),
            kind: kind::of(t, id) as u8,
            opens: !t.children(id).is_empty(),
        }
    }

    pub fn folder(&self, id: NodeId) -> Option<Folder> {
        let t = &self.scan.tree;
        if !t.contains(id) {
            return None;
        }
        let kids = t.children(id);
        let (show, rest) = kids.split_at(kids.len().min(ROWS));
        Some(Folder {
            rows: show.iter().map(|&k| self.row(k)).collect(),
            more: rest.len(),
            more_disk: rest.iter().map(|&k| t.disk(k)).sum(),
        })
    }

    /// The entry's full Windows path, or `None` if it isn't a real file or folder.
    pub fn path(&self, id: NodeId) -> Option<String> {
        let t = &self.scan.tree;
        if !t.contains(id) {
            return None;
        }
        Some(format!("{}\\{}", t.name(ROOT_ID), t.path(id)?.join("\\")))
    }

    pub fn details(&self, id: NodeId) -> Option<Details> {
        let t = &self.scan.tree;
        if !t.contains(id) {
            return None;
        }
        let mut above = Vec::new();
        let mut at = id;
        while let Some(p) = t.parent(at) {
            above.push((p, t.name(p).to_owned()));
            at = p;
        }
        above.reverse();
        Some(Details {
            row: self.row(id),
            path: self.path(id),
            above,
        })
    }

    pub fn map(&self, id: NodeId, w: f32, h: f32) -> Option<Vec<Block>> {
        let t = &self.scan.tree;
        let fits = |v: f32| (1.0..=20_000.0).contains(&v);
        if !t.contains(id) || !fits(w) || !fits(h) {
            return None;
        }
        let blocks = layout::blocks(t, id, w, h, 24);
        Some(
            blocks
                .into_iter()
                .map(|b| Block {
                    id: b.id,
                    // Names of blocks too small to carry one are looked up when pointed at.
                    name: if b.w >= 30.0 && b.h >= 16.0 {
                        t.name(b.id).into()
                    } else {
                        String::new()
                    },
                    disk: t.disk(b.id),
                    x: b.x,
                    y: b.y,
                    w: b.w,
                    h: b.h,
                    depth: b.depth,
                    kind: b.kind as u8,
                    open: b.open,
                    dir: t.is_dir(b.id),
                })
                .collect(),
        )
    }
}
