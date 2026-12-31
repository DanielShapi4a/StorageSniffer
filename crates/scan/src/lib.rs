//! Reads what is on a drive and adds it up. Nothing in this crate writes to the scanned drive.
//!
//! Two ways to scan:
//! - [`mft`]: reads the NTFS file index from start to end. Fast, needs administrator rights.
//! - [`walk`]: lists every folder. Slower, needs no rights, works on any file system.

pub mod kind;
pub mod layout;
pub mod mft;
pub mod tree;
pub mod walk;
#[cfg(windows)]
pub mod win;

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;

pub use tree::{NodeId, ROOT as ROOT_ID, Tree};

/// Shared with the caller while a scan runs.
#[derive(Default)]
pub struct Progress {
    /// Files and folders seen so far.
    pub items: AtomicU64,
    /// Work done and expected, in the scan's own unit. `total` is 0 when it isn't known.
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Read the drive's file index.
    Index,
    /// Listed every folder.
    Walk,
}

pub struct Scan {
    pub tree: Tree,
    pub method: Method,
    pub elapsed: Duration,
    /// Bytes the drive itself says are in use, to compare the total with.
    pub used: Option<u64>,
    /// What couldn't be read. Never silently dropped.
    pub unreadable: Vec<String>,
    /// Why the fast method wasn't used, when it was tried first.
    pub fallback: Option<String>,
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    NotNtfs,
    Corrupt(&'static str),
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::NotNtfs => write!(f, "the drive isn't NTFS"),
            Error::Corrupt(what) => write!(f, "the drive's file index couldn't be read ({what})"),
            Error::Cancelled => write!(f, "cancelled"),
        }
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
