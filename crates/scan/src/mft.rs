//! Reads the NTFS file index (the master file table) from start to end.
//!
//! Every file and folder has a record of a fixed size in one table, so the whole drive can be
//! read in one pass without opening a single folder. The space a file takes is added up from the
//! clusters its records list, which is exact for compressed, sparse and linked files.

use std::collections::HashMap;
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use crate::tree::{DIR, LINK, MANY_NAMES, Names, ROOT, Raw, SYNTHETIC, Tree};
use crate::{Error, Method, Progress, Scan};

/// Reads at a position, all or nothing.
pub trait ReadAt: Send {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl ReadAt for std::fs::File {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        #[cfg(unix)]
        return std::os::unix::fs::FileExt::read_exact_at(self, buf, at);
        #[cfg(windows)]
        {
            let mut done = 0;
            while done < buf.len() {
                let n = std::os::windows::fs::FileExt::seek_read(
                    self,
                    &mut buf[done..],
                    at + done as u64,
                )?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                done += n;
            }
            Ok(())
        }
    }
}

const ROOT_RECORD: u64 = 5;
/// Records below this belong to the file system itself.
const FIRST_USER_RECORD: u64 = 24;
const CHUNK: u64 = 4 << 20;
const IN_USE: u16 = 1;
const IS_DIR: u16 = 2;
const RECORD_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
const NO_ENTRY: u32 = u32::MAX;

const STANDARD_INFORMATION: u32 = 0x10;
const ATTRIBUTE_LIST: u32 = 0x20;
const FILE_NAME: u32 = 0x30;
const DATA: u32 = 0x80;
const REPARSE_POINT: u32 = 0xC0;
const END: u32 = 0xFFFF_FFFF;

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

struct Boot {
    cluster: u64,
    record: u64,
    mft_at: u64,
    volume: u64,
}

fn boot(b: &[u8]) -> Result<Boot, Error> {
    if b.get(3..11) != Some(b"NTFS    ") {
        return Err(Error::NotNtfs);
    }
    let bad = Error::Corrupt("boot sector");
    let sector = u16_at(b, 0x0B).unwrap_or(0) as u64;
    let per_cluster = match b[0x0D] {
        n @ 0..=0x80 => n as u64,
        n => 1u64.checked_shl(256 - n as u32).unwrap_or(0),
    };
    let cluster = sector * per_cluster;
    let record = match b[0x40] as i8 {
        n if n > 0 => n as u64 * cluster,
        n => 1u64.checked_shl(n.unsigned_abs() as u32).unwrap_or(0),
    };
    if !sector.is_power_of_two()
        || !cluster.is_power_of_two()
        || cluster > 2 << 20
        || !record.is_power_of_two()
        || !(512..=65536).contains(&record)
    {
        return Err(bad);
    }
    let sectors = u64_at(b, 0x28).unwrap_or(0);
    let mft_at = u64_at(b, 0x30).and_then(|c| c.checked_mul(cluster));
    match (mft_at, sectors.checked_mul(sector)) {
        (Some(mft_at), Some(volume)) if mft_at < volume => Ok(Boot {
            cluster,
            record,
            mft_at,
            volume,
        }),
        _ => Err(bad),
    }
}

/// Restores the last two bytes of each 512 byte block, which NTFS replaces to notice half
/// written records. False when the record isn't usable.
fn repair(r: &mut [u8]) -> bool {
    if r.get(..4) != Some(b"FILE") {
        return false;
    }
    let (Some(at), Some(n)) = (u16_at(r, 4), u16_at(r, 6)) else {
        return false;
    };
    let (at, n) = (at as usize, n as usize);
    if n != r.len() / 512 + 1 || at + n * 2 > 510 {
        return false;
    }
    let check = [r[at], r[at + 1]];
    for i in 1..n {
        let end = i * 512 - 2;
        if r[end..end + 2] != check {
            return false;
        }
        r[end] = r[at + i * 2];
        r[end + 1] = r[at + i * 2 + 1];
    }
    true
}

struct Attribute<'a> {
    kind: u32,
    body: &'a [u8],
    resident: bool,
    named: bool,
}

impl<'a> Attribute<'a> {
    fn value(&self) -> Option<&'a [u8]> {
        if !self.resident {
            return None;
        }
        let len = u32_at(self.body, 0x10)? as usize;
        let at = u16_at(self.body, 0x14)? as usize;
        self.body.get(at..at + len)
    }
    /// The first cluster number this part describes. A large attribute is split over records.
    fn first_vcn(&self) -> u64 {
        u64_at(self.body, 0x10).unwrap_or(0)
    }
    /// The data's length. Only the first part has it.
    fn length(&self) -> Option<u64> {
        if self.resident {
            return u32_at(self.body, 0x10).map(u64::from);
        }
        (self.first_vcn() == 0).then(|| u64_at(self.body, 0x30))?
    }
    fn runs(&self) -> Runs<'a> {
        let at = u16_at(self.body, 0x20).unwrap_or(0) as usize;
        Runs {
            b: if self.resident {
                &[]
            } else {
                self.body.get(at..).unwrap_or(&[])
            },
            lcn: 0,
        }
    }
    /// Clusters this part really uses. Holes in sparse and compressed files use none.
    fn clusters(&self) -> u64 {
        self.runs()
            .filter(|r| r.lcn.is_some())
            .fold(0, |a, r| a.saturating_add(r.len))
    }
}

struct Run {
    lcn: Option<u64>,
    len: u64,
}
struct Runs<'a> {
    b: &'a [u8],
    lcn: i64,
}
impl Iterator for Runs<'_> {
    type Item = Run;
    fn next(&mut self) -> Option<Run> {
        let (&head, rest) = self.b.split_first()?;
        let (n, o) = ((head & 15) as usize, (head >> 4) as usize);
        if n == 0 || n > 8 || o > 8 || rest.len() < n + o {
            self.b = &[];
            return None;
        }
        let mut len = [0u8; 8];
        len[..n].copy_from_slice(&rest[..n]);
        let len = u64::from_le_bytes(len);
        let lcn = if o == 0 {
            None
        } else {
            let sign = if rest[n + o - 1] & 0x80 != 0 { 0xFF } else { 0 };
            let mut d = [sign; 8];
            d[..o].copy_from_slice(&rest[n..n + o]);
            self.lcn = self.lcn.wrapping_add(i64::from_le_bytes(d));
            Some(self.lcn as u64)
        };
        self.b = &rest[n + o..];
        Some(Run { lcn, len })
    }
}

fn attributes(r: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
    let mut at = u16_at(r, 0x14).unwrap_or(0) as usize;
    let used = (u32_at(r, 0x18).unwrap_or(0) as usize).min(r.len());
    std::iter::from_fn(move || {
        let b = r.get(at..used)?;
        let kind = u32_at(b, 0)?;
        let len = u32_at(b, 4)? as usize;
        if kind == END || len < 0x18 || len > b.len() {
            return None;
        }
        at += len;
        let body = &b[..len];
        Some(Attribute {
            kind,
            body,
            resident: body[8] == 0,
            named: body[9] != 0,
        })
    })
}

/// Where the table itself is on the drive: (position, length) in bytes, in order.
struct Table {
    parts: Vec<(u64, u64)>,
    len: u64,
}

impl Table {
    fn read(&self, dev: &dyn ReadAt, mut at: u64, mut buf: &mut [u8]) -> io::Result<()> {
        for &(pos, len) in &self.parts {
            if at >= len {
                at -= len;
                continue;
            }
            let n = ((len - at) as usize).min(buf.len());
            let (now, later) = buf.split_at_mut(n);
            dev.read_at(pos + at, now)?;
            buf = later;
            at = 0;
            if buf.is_empty() {
                return Ok(());
            }
        }
        Err(io::ErrorKind::UnexpectedEof.into())
    }

    fn add(&mut self, a: &Attribute, boot: &Boot) -> Result<(), Error> {
        for r in a.runs() {
            let pos = r.lcn.and_then(|l| l.checked_mul(boot.cluster));
            match (pos, r.len.checked_mul(boot.cluster)) {
                (Some(p), Some(l)) if p.checked_add(l).is_some_and(|e| e <= boot.volume) => {
                    self.parts.push((p, l))
                }
                _ => return Err(Error::Corrupt("table location")),
            }
        }
        Ok(())
    }

    /// The table describes itself in its own first record. On a drive where it is in many
    /// pieces, that record points to more records, which the pieces found so far contain.
    fn open(dev: &dyn ReadAt, boot: &Boot) -> Result<Table, Error> {
        // Raw drive reads must cover whole sectors, and a sector can be larger than a record.
        let mut first = vec![0u8; boot.record.max(4096) as usize];
        dev.read_at(boot.mft_at, &mut first)?;
        let first = &mut first[..boot.record as usize];
        if !repair(first) {
            return Err(Error::Corrupt("first record"));
        }
        let mut t = Table {
            parts: vec![],
            len: 0,
        };
        let mut list = Vec::new();
        for a in attributes(first) {
            if a.kind == DATA && !a.named {
                t.len = a.length().unwrap_or(t.len);
                t.add(&a, boot)?;
            } else if a.kind == ATTRIBUTE_LIST {
                list = match a.value() {
                    Some(v) => v.to_vec(),
                    None => read_all(dev, &a, boot)?,
                };
            }
        }
        let mut more = Vec::new();
        let mut l = list.as_slice();
        while let (Some(kind), Some(size)) = (u32_at(l, 0), u16_at(l, 4)) {
            let size = size as usize;
            if size < 0x1A || size > l.len() {
                break;
            }
            if let (DATA, 0, Some(vcn), Some(file)) = (kind, l[6], u64_at(l, 8), u64_at(l, 0x10))
                && file & RECORD_MASK != 0
            {
                more.push((vcn, file & RECORD_MASK));
            }
            l = &l[size..];
        }
        more.sort_unstable();
        more.dedup();
        for (vcn, number) in more {
            let per_read = boot.record.max(4096);
            let at = number * boot.record;
            let mut buf = vec![0u8; per_read as usize];
            let start = at / per_read * per_read;
            t.read(dev, start, &mut buf)?;
            let r = &mut buf[(at - start) as usize..][..boot.record as usize];
            if !repair(r) {
                return Err(Error::Corrupt("table continuation"));
            }
            for a in attributes(r) {
                if a.kind == DATA && !a.named && !a.resident && a.first_vcn() == vcn {
                    t.add(&a, boot)?;
                }
            }
        }
        let have: u64 = t.parts.iter().map(|p| p.1).sum();
        if t.len == 0 || have < t.len {
            return Err(Error::Corrupt("table is incomplete"));
        }
        Ok(t)
    }
}

/// The whole content of a non-resident attribute that fits in one record's run list.
fn read_all(dev: &dyn ReadAt, a: &Attribute, boot: &Boot) -> Result<Vec<u8>, Error> {
    let len = a.length().unwrap_or(0);
    if len > 256 << 20 {
        return Err(Error::Corrupt("attribute too large"));
    }
    let mut out = Vec::new();
    for r in a.runs() {
        let n = (r.len.saturating_mul(boot.cluster)).min((256 << 20) + boot.cluster) as usize;
        let at = out.len();
        out.resize(at + n, 0);
        if let Some(l) = r.lcn {
            dev.read_at(l.saturating_mul(boot.cluster), &mut out[at..])?;
        }
        if out.len() as u64 >= len {
            break;
        }
    }
    out.truncate(len as usize);
    Ok(out)
}

/// What one record says. A file with many parts has one base record and several extra ones.
struct Entry {
    record: u32,
    sequence: u16,
    /// Record and sequence of the folder it is in.
    parent: u64,
    name: (u32, u16),
    size: u64,
    disk: u64,
    modified: i64,
    flags: u8,
    names: u8,
}
struct Extra {
    base: u64,
    entry: Entry,
}

#[derive(Default)]
struct Part {
    entries: Vec<Entry>,
    extras: Vec<Extra>,
    names: Names,
    damaged: u64,
}

fn parse(part: &mut Part, number: u64, r: &mut [u8], cluster: u64, text: &mut String) {
    if r[..4] == [0; 4] {
        return;
    }
    // Checked before the repair: the flags and the sequence sit in front of the first check.
    let flags = u16_at(r, 0x16).unwrap_or(0);
    if !repair(r) {
        part.damaged += (flags & IN_USE != 0) as u64;
        return;
    }
    if flags & IN_USE == 0 {
        return;
    }
    let mut e = Entry {
        record: number as u32,
        sequence: u16_at(r, 0x10).unwrap_or(0),
        parent: 0,
        name: (0, 0),
        size: 0,
        disk: 0,
        modified: 0,
        flags: if flags & IS_DIR != 0 { DIR } else { 0 },
        names: 0,
    };
    for a in attributes(r) {
        if !a.resident {
            e.disk = e.disk.saturating_add(a.clusters().saturating_mul(cluster));
        }
        match a.kind {
            STANDARD_INFORMATION => {
                // 100 ns steps since 1601.
                let t = a.value().and_then(|v| u64_at(v, 8)).unwrap_or(0);
                e.modified = (t / 10_000_000) as i64 - 11_644_473_600;
                e.modified = e.modified.max(0);
            }
            FILE_NAME => {
                let Some(v) = a.value() else { continue };
                let (Some(parent), Some(&len), Some(&space)) =
                    (u64_at(v, 0), v.get(0x40), v.get(0x41))
                else {
                    continue;
                };
                // 2 is the short 8.3 alias of a name that is also here in full.
                let Some(name) = v.get(0x42..0x42 + len as usize * 2) else {
                    continue;
                };
                if space == 2 {
                    continue;
                }
                e.names = e.names.saturating_add(1);
                if e.names == 1 {
                    text.clear();
                    let units = name
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&c| u16::from_le_bytes(c));
                    text.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')));
                    e.name = part.names.push(text);
                    e.parent = parent;
                }
            }
            DATA if !a.named => e.size = e.size.saturating_add(a.length().unwrap_or(0)),
            REPARSE_POINT => {
                // Bit 29 marks a stand-in for another path. OneDrive and compressed files use
                // other tags, and are real files.
                let tag = a.value().and_then(|v| u32_at(v, 0)).unwrap_or(0);
                if tag & 0x2000_0000 != 0 {
                    e.flags |= LINK;
                }
            }
            _ => {}
        }
    }
    match u64_at(r, 0x20).unwrap_or(0) {
        0 => part.entries.push(e),
        base => part.extras.push(Extra { base, entry: e }),
    }
}

fn merge(parts: Vec<Part>, records: u64, drive: &str) -> Tree {
    let mut names = Names::default();
    let count = parts.iter().map(|p| p.entries.len()).sum::<usize>();
    let mut entries: Vec<Entry> = Vec::with_capacity(count);
    let mut extras = Vec::new();
    let mut slot = vec![NO_ENTRY; records as usize];
    for p in parts {
        let moved = names.append(&p.names);
        for mut e in p.entries {
            e.name.0 += moved;
            slot[e.record as usize] = entries.len() as u32;
            entries.push(e);
        }
        extras.extend(p.extras.into_iter().map(|mut x| {
            x.entry.name.0 += moved;
            x
        }));
    }
    let lookup = |reference: u64, entries: &[Entry]| -> Option<usize> {
        let i = *slot.get((reference & RECORD_MASK) as usize)?;
        let e = entries.get(i as usize)?;
        (e.sequence == (reference >> 48) as u16).then_some(i as usize)
    };
    for Extra { base, entry: x } in extras {
        let Some(i) = lookup(base, &entries) else {
            continue;
        };
        let e = &mut entries[i];
        e.disk += x.disk;
        e.size += x.size;
        e.flags |= x.flags & LINK;
        if e.names == 0 && x.names > 0 {
            e.name = x.name;
            e.parent = x.parent;
        }
        e.names = e.names.saturating_add(x.names);
    }

    // 0: the drive. 1: the file system's own files. Then every entry, two places on.
    let mut raw = Vec::with_capacity(entries.len() + 2);
    let made = |name, flags| Raw {
        name,
        parent: ROOT,
        size: 0,
        disk: 0,
        modified: 0,
        flags,
    };
    raw.push(made(names.push(drive), DIR));
    raw.push(made(names.push("Drive index and logs"), DIR | SYNTHETIC));
    let unnamed = names.push("Unnamed file");
    for e in &entries {
        let parent = match e.record as u64 {
            ROOT_RECORD => ROOT,
            r if r < FIRST_USER_RECORD => 1,
            _ if e.names == 0 => NO_ENTRY,
            _ => match lookup(e.parent, &entries) {
                Some(p) if entries[p].record as u64 == ROOT_RECORD => ROOT,
                Some(p) => p as u32 + 2,
                None => NO_ENTRY,
            },
        };
        raw.push(Raw {
            name: if e.names == 0 { unnamed } else { e.name },
            parent,
            size: e.size,
            disk: e.disk,
            modified: e.modified,
            flags: e.flags | if e.names > 1 { MANY_NAMES } else { 0 },
        });
    }
    // The root folder's own record is the drive entry; what it takes belongs to the index.
    if let Some(&i) = slot.get(ROOT_RECORD as usize)
        && i != NO_ENTRY
    {
        let own = &mut raw[i as usize + 2];
        own.parent = 1;
        own.name = names.push("$RootFolder");
        own.flags = 0;
    }
    Tree::build(raw, names)
}

/// Bytes in use according to the drive's own list of used clusters.
fn used(dev: &dyn ReadAt, table: &Table, boot: &Boot) -> Option<u64> {
    let per_read = boot.record.max(4096);
    let at = 6 * boot.record;
    let start = at / per_read * per_read;
    let mut buf = vec![0u8; per_read as usize];
    table.read(dev, start, &mut buf).ok()?;
    let r = &mut buf[(at - start) as usize..][..boot.record as usize];
    if !repair(r) {
        return None;
    }
    let a = attributes(r).find(|a| a.kind == DATA && !a.named)?;
    let bits = read_all(dev, &a, boot).ok()?;
    let clusters = boot.volume / boot.cluster;
    let whole = (clusters / 8) as usize;
    let mut n: u64 = bits
        .get(..whole)?
        .iter()
        .map(|b| b.count_ones() as u64)
        .sum();
    if !clusters.is_multiple_of(8) {
        n += (bits.get(whole)? & ((1 << (clusters % 8)) - 1)).count_ones() as u64;
    }
    Some(n * boot.cluster)
}

/// Scans an NTFS drive or drive image. `open` is called once per worker.
pub fn scan<R: ReadAt>(
    open: impl Fn() -> io::Result<R> + Sync,
    drive: &str,
    progress: &Progress,
) -> Result<Scan, Error> {
    let began = Instant::now();
    let dev = open()?;
    let mut sector = vec![0u8; 4096];
    dev.read_at(0, &mut sector)?;
    let boot = boot(&sector)?;
    let table = Table::open(&dev, &boot)?;
    let records = table.len / boot.record;
    if records >= NO_ENTRY as u64 - 2 {
        return Err(Error::Corrupt("too many records"));
    }
    let bytes = records * boot.record;
    let chunks = bytes.div_ceil(CHUNK) as usize;
    progress.total.store(records, Relaxed);

    // Workers take the next chunk in order, so a hard disk still reads mostly forwards.
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let next = AtomicUsize::new(0);
    let done: Mutex<HashMap<usize, Part>> = Mutex::default();
    let failed: Mutex<Option<Error>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..workers.min(chunks.max(1)) {
            s.spawn(|| {
                let work = || -> Result<(), Error> {
                    let dev = open()?;
                    let mut buf = vec![0u8; CHUNK as usize];
                    let mut text = String::new();
                    loop {
                        let i = next.fetch_add(1, Relaxed);
                        if i >= chunks || failed.lock().unwrap().is_some() {
                            return Ok(());
                        }
                        if progress.cancel.load(Relaxed) {
                            return Err(Error::Cancelled);
                        }
                        let at = i as u64 * CHUNK;
                        let want = (bytes - at).min(CHUNK);
                        // Read whole sectors, but only parse whole records.
                        let len = want.next_multiple_of(4096).min(CHUNK) as usize;
                        let have: u64 = table.parts.iter().map(|p| p.1).sum();
                        let len = (len as u64).min(have - at) as usize;
                        table.read(&dev, at, &mut buf[..len])?;
                        let mut part = Part::default();
                        let first = at / boot.record;
                        for (n, r) in buf[..want as usize]
                            .chunks_exact_mut(boot.record as usize)
                            .enumerate()
                        {
                            parse(&mut part, first + n as u64, r, boot.cluster, &mut text);
                        }
                        progress.done.fetch_add(want / boot.record, Relaxed);
                        progress.items.fetch_add(part.entries.len() as u64, Relaxed);
                        done.lock().unwrap().insert(i, part);
                    }
                };
                if let Err(e) = work() {
                    failed.lock().unwrap().get_or_insert(e);
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    let mut parts: Vec<_> = done.into_inner().unwrap().into_iter().collect();
    parts.sort_unstable_by_key(|p| p.0);
    let parts: Vec<Part> = parts.into_iter().map(|p| p.1).collect();
    let damaged: u64 = parts.iter().map(|p| p.damaged).sum();
    let used = used(&dev, &table, &boot);
    let tree = merge(parts, records, drive);
    Ok(Scan {
        tree,
        method: Method::Index,
        elapsed: began.elapsed(),
        used,
        unreadable: if damaged > 0 {
            vec![format!(
                "{damaged} damaged entries in the drive's file index"
            )]
        } else {
            vec![]
        },
        fallback: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_runs() {
        // 0x18 clusters at 0x5634, a hole of 0x10, then 0x20 clusters 0x10 before the first.
        let b = [0x21, 0x18, 0x34, 0x56, 0x01, 0x10, 0x11, 0x20, 0xF0, 0x00];
        let r: Vec<_> = Runs { b: &b, lcn: 0 }.map(|r| (r.lcn, r.len)).collect();
        assert_eq!(
            r,
            [(Some(0x5634), 0x18), (None, 0x10), (Some(0x5624), 0x20)]
        );
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut byte = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        };
        for round in 0..20_000 {
            let mut r: Vec<u8> = (0..1024).map(|_| byte()).collect();
            r[..4].copy_from_slice(b"FILE");
            r[4..8].copy_from_slice(&[0x30, 0, 3, 0]);
            r[0x14..0x18].copy_from_slice(&[0x38, 0, 1, 0]);
            r[0x18..0x1C].copy_from_slice(&1024u32.to_le_bytes());
            let kind = [0x10u8, 0x20, 0x30, 0x80, 0xC0][round % 5];
            r[0x38..0x42].copy_from_slice(&[kind, 0, 0, 0, 0x80, 1, 0, 0, (round % 2) as u8, 0]);
            let check = [r[0x30], r[0x31]];
            r[510..512].copy_from_slice(&check);
            r[1022..1024].copy_from_slice(&check);
            let mut p = Part::default();
            parse(&mut p, 30, &mut r, 4096, &mut String::new());
            merge(vec![p], 64, "X:");
        }
    }
}
