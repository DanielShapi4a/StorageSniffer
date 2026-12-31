//! The Windows side: opening drives and listing folders. Everything is opened for reading only.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::*;

use crate::walk::{self, Item};
use crate::{Error, Progress, Scan, mft};

pub struct Drive {
    /// Such as `C:`.
    pub name: String,
    pub label: String,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn text(b: &[u16]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..end])
}

/// Built-in and removable drives that have something in them. Network drives are left out.
pub fn drives() -> Vec<Drive> {
    // SAFETY: takes no arguments.
    let present = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| present & (1 << i) != 0)
        .filter_map(|i| drive((b'A' + i) as char))
        .collect()
}

pub fn drive(letter: char) -> Option<Drive> {
    let root = wide(format!("{letter}:\\"));
    let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: `root` ends with a zero, and every buffer is passed with its own length.
    unsafe {
        // 2 is removable, 3 is built in.
        if !matches!(GetDriveTypeW(root.as_ptr()), 2 | 3) {
            return None;
        }
        if GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        ) == 0
        {
            return None;
        }
        if GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) == 0 {
            return None;
        }
    }
    Some(Drive {
        name: format!("{letter}:"),
        label: text(&label),
        file_system: text(&fs),
        total,
        free,
    })
}

/// Reads the file index if it can, and lists the folders if it can't.
pub fn scan(letter: char, progress: &Progress) -> Result<Scan, Error> {
    match scan_index(letter, progress) {
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(e) => {
            let why = match &e {
                Error::Io(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    "it needs administrator permission".into()
                }
                e => e.to_string(),
            };
            progress
                .items
                .store(0, std::sync::atomic::Ordering::Relaxed);
            progress
                .total
                .store(0, std::sync::atomic::Ordering::Relaxed);
            let mut s = scan_walk(letter, progress)?;
            s.fallback = Some(why);
            Ok(s)
        }
        ok => ok,
    }
}

pub fn scan_index(letter: char, progress: &Progress) -> Result<Scan, Error> {
    let path = format!(r"\\.\{letter}:");
    let open = || {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&path)
    };
    mft::scan(open, &format!("{letter}:"), progress)
}

pub fn scan_walk(letter: char, progress: &Progress) -> Result<Scan, Error> {
    // This form of the path has no length limit.
    let root = format!(r"\\?\{letter}:\");
    let mut s = walk::scan(Path::new(&root), &format!("{letter}:"), progress)?;
    s.used = drive(letter).map(|d| d.total - d.free);
    for u in &mut s.unreadable {
        *u = u.trim_start_matches(r"\\?\").to_owned();
    }
    Ok(s)
}

#[repr(C, align(8))]
struct Buffer([u8; 64 << 10]);

/// Lists a folder with sizes on disk and file numbers, which the standard library doesn't give.
pub(crate) fn list(path: &Path) -> io::Result<Vec<Item>> {
    let name = wide(path);
    // SAFETY: `name` ends with a zero; the handle is checked before it is owned.
    let dir = unsafe {
        let h = CreateFileW(
            name.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(h)
    };
    let mut buf = Box::new(Buffer([0; 64 << 10]));
    let mut out = Vec::new();
    loop {
        // SAFETY: the buffer is aligned and its length is given.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                dir.as_raw_handle(),
                FileIdBothDirectoryInfo,
                buf.0.as_mut_ptr().cast(),
                buf.0.len() as u32,
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                return Ok(out);
            }
            return Err(e);
        }
        let mut at = 0;
        loop {
            // SAFETY: Windows filled the buffer with entries of this type, each starting at the
            // previous entry's `NextEntryOffset`, aligned to 8, with the name right behind it.
            let (e, units) = unsafe {
                let p = buf.0.as_ptr().add(at).cast::<FILE_ID_BOTH_DIR_INFO>();
                let units = std::slice::from_raw_parts(
                    std::ptr::addr_of!((*p).FileName).cast::<u16>(),
                    (*p).FileNameLength as usize / 2,
                );
                (&*p, units)
            };
            if units != [46] && units != [46, 46] {
                out.push(item(path, e, units));
            }
            if e.NextEntryOffset == 0 {
                break;
            }
            at += e.NextEntryOffset as usize;
        }
    }
}

fn item(folder: &Path, e: &FILE_ID_BOTH_DIR_INFO, units: &[u16]) -> Item {
    let raw = OsString::from_wide(units);
    let has = |bit| e.FileAttributes & bit != 0;
    let dir = has(FILE_ATTRIBUTE_DIRECTORY);
    // For these entries the field holds the kind of link. Bit 29: a stand-in for another path.
    let link = has(FILE_ATTRIBUTE_REPARSE_POINT) && e.EaSize & 0x2000_0000 != 0;
    let mut disk = e.AllocationSize as u64;
    // Files packed with `compact /exe` have no attribute for it, and the listing leaves out their
    // packed contents. Files that are only in the cloud really take nothing.
    let packed = disk < e.EndOfFile as u64 && !has(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS);
    if !dir && (packed || has(FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE)) {
        let name = wide(folder.join(&raw));
        let mut high = 0;
        // SAFETY: `name` ends with a zero.
        let low = unsafe { GetCompressedFileSizeW(name.as_ptr(), &mut high) };
        if low != u32::MAX || io::Error::last_os_error().raw_os_error() == Some(0) {
            disk = (high as u64) << 32 | low as u64;
        }
    }
    Item {
        name: raw.to_string_lossy().into_owned(),
        raw,
        size: if dir { 0 } else { e.EndOfFile as u64 },
        disk: if dir { 0 } else { disk },
        modified: (e.LastWriteTime / 10_000_000 - 11_644_473_600).max(0),
        dir,
        link,
        id: e.FileId as u64,
    }
}
