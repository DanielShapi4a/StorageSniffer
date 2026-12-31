//! What an entry is, as far as this version can tell. It only marks what must be left alone;
//! it never says that something is safe to remove.

use crate::tree::{ROOT, SYNTHETIC, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// Not judged.
    Other = 0,
    /// Windows, installed programs and the drive's own files.
    Protected = 1,
    /// Deleted before, but still taking space.
    RecycleBin = 2,
}

/// Protected wherever they are.
const ALWAYS: &[&str] = &["system volume information", "pagefile.sys", "swapfile.sys"];
/// Protected on the drive Windows runs from.
const ON_SYSTEM: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "recovery",
    "boot",
    "efi",
    "bootmgr",
    "bootnxt",
    "hiberfil.sys",
    "dumpstack.log.tmp",
    "documents and settings",
    "$winreagent",
    "$sysreset",
];

/// The kind of everything at the top of the drive. What is inside a folder has the folder's kind.
pub fn top(tree: &Tree, id: u32) -> Kind {
    if tree.flags(id) & SYNTHETIC != 0 {
        return Kind::Protected;
    }
    let name = tree.name(id).to_lowercase();
    if name == "$recycle.bin" {
        return Kind::RecycleBin;
    }
    if ALWAYS.contains(&name.as_str()) {
        return Kind::Protected;
    }
    let system = tree.find(["Windows", "System32"]).is_some();
    if system && ON_SYSTEM.contains(&name.as_str()) {
        return Kind::Protected;
    }
    Kind::Other
}

pub fn of(tree: &Tree, id: u32) -> Kind {
    let mut at = id;
    while let Some(p) = tree.parent(at) {
        if p == ROOT {
            return top(tree, at);
        }
        at = p;
    }
    Kind::Other
}
