//! Lists every folder, with several workers. The fallback when the file index can't be read.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use crate::tree::{DIR, LINK, MANY_NAMES, Names, ROOT, Raw, Tree};
use crate::{Error, Method, Progress, Scan};

/// One entry of a folder, as the system lists it.
pub(crate) struct Item {
    pub name: String,
    /// The name to open it with, when it can't be written as text.
    pub raw: std::ffi::OsString,
    pub size: u64,
    pub disk: u64,
    pub modified: i64,
    pub dir: bool,
    pub link: bool,
    /// Identifies the file, to notice one file under two names. 0 when unknown.
    pub id: u64,
}

struct Found {
    raw: Vec<Raw>,
    ids: Vec<u64>,
    names: Names,
    unreadable: Vec<String>,
}

pub fn scan(root: &Path, drive: &str, progress: &Progress) -> Result<Scan, Error> {
    let began = Instant::now();
    let mut names = Names::default();
    let first = Raw {
        name: names.push(drive),
        parent: ROOT,
        size: 0,
        disk: 0,
        modified: 0,
        flags: DIR,
    };
    // Fails here if the drive itself can't be listed; below that, failures are collected.
    let items = list(root)?;
    let found = Mutex::new(Found {
        raw: vec![first],
        ids: vec![0],
        names,
        unreadable: vec![],
    });
    // Listing waits on the drive more than on the processor, so use more workers than cores.
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads((cores * 2).clamp(4, 32))
        .build()
        .map_err(io::Error::other)?;
    pool.scope_fifo(|s| add(s, &found, progress, root.to_owned(), ROOT, items));
    if progress.cancel.load(Relaxed) {
        return Err(Error::Cancelled);
    }

    let Found {
        mut raw,
        ids,
        names,
        mut unreadable,
    } = found.into_inner().unwrap();
    // A file with two names is on the drive once, so it counts once.
    let mut seen = HashSet::with_capacity(ids.len());
    for (r, id) in raw.iter_mut().zip(ids) {
        if id != 0 && r.flags & DIR == 0 && !seen.insert(id) {
            r.size = 0;
            r.disk = 0;
            r.flags |= MANY_NAMES;
        }
    }
    unreadable.sort_unstable();
    Ok(Scan {
        tree: Tree::build(raw, names),
        method: Method::Walk,
        elapsed: began.elapsed(),
        used: None,
        unreadable,
        fallback: None,
    })
}

fn add<'s>(
    s: &rayon::ScopeFifo<'s>,
    found: &'s Mutex<Found>,
    progress: &'s Progress,
    folder: PathBuf,
    parent: u32,
    items: Vec<Item>,
) {
    progress.items.fetch_add(items.len() as u64, Relaxed);
    let start = {
        let mut f = found.lock().unwrap();
        let start = f.raw.len() as u32;
        for i in &items {
            let name = f.names.push(&i.name);
            f.raw.push(Raw {
                name,
                parent,
                size: i.size,
                disk: i.disk,
                modified: i.modified,
                flags: if i.dir { DIR } else { 0 } | if i.link { LINK } else { 0 },
            });
            f.ids.push(i.id);
        }
        start
    };
    for (n, i) in items.into_iter().enumerate() {
        if !i.dir || i.link {
            continue;
        }
        let path = folder.join(&i.raw);
        s.spawn_fifo(move |s| {
            if progress.cancel.load(Relaxed) {
                return;
            }
            match list(&path) {
                Ok(items) => add(s, found, progress, path, start + n as u32, items),
                Err(e) => found
                    .lock()
                    .unwrap()
                    .unreadable
                    .push(format!("{}: {e}", path.display())),
            }
        });
    }
}

#[cfg(windows)]
use crate::win::list;

#[cfg(not(windows))]
fn list(path: &Path) -> io::Result<Vec<Item>> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    for e in std::fs::read_dir(path)? {
        let e = e?;
        let Ok(m) = e.metadata() else { continue };
        out.push(Item {
            name: e.file_name().to_string_lossy().into_owned(),
            raw: e.file_name(),
            size: if m.is_dir() { 0 } else { m.len() },
            disk: m.blocks() * 512,
            modified: m.mtime(),
            dir: m.is_dir(),
            link: m.is_symlink(),
            id: if m.nlink() > 1 { m.ino() } else { 0 },
        });
    }
    Ok(out)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn counts_once_and_never_follows_links() {
        let d = std::env::temp_dir().join(format!("sniffer-walk-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/one"), vec![1; 10_000]).unwrap();
        std::fs::hard_link(d.join("a/b/one"), d.join("two")).unwrap();
        std::os::unix::fs::symlink(&d, d.join("a/loop")).unwrap();
        let s = scan(&d, "X:", &Progress::default()).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        let link = s.tree.find(["a", "loop"]).unwrap();
        let rest = s.tree.size(ROOT) - s.tree.size(link);
        assert_eq!(rest, 10_000);
        assert_eq!(s.tree.children(link).len(), 0);
        assert_eq!(s.tree.folders(ROOT), 2);
    }
}
