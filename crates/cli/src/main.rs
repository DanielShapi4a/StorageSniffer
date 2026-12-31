//! `sniffer-cli <drive, folder or NTFS image> [--index | --walk] [--list] [--depth N]`
//!
//! Prints totals, then the largest entries. `--list` prints every file and folder as
//! `path<TAB>size<TAB>size on disk`, for comparing with another tool.

use sniffer_scan::{Error, Method, Progress, ROOT_ID, Scan, Tree, mft, walk};
use std::io::Write;
use std::path::Path;

fn scan(target: &str, method: Option<Method>, p: &Progress) -> Result<Scan, Error> {
    #[cfg(windows)]
    if let [letter @ (b'a'..=b'z' | b'A'..=b'Z'), b':'] = target.as_bytes() {
        let letter = letter.to_ascii_uppercase() as char;
        return match method {
            Some(Method::Index) => sniffer_scan::win::scan_index(letter, p),
            Some(Method::Walk) => sniffer_scan::win::scan_walk(letter, p),
            None => sniffer_scan::win::scan(letter, p),
        };
    }
    if method == Some(Method::Index) || Path::new(target).is_file() {
        return mft::scan(|| std::fs::File::open(target), "Image", p);
    }
    walk::scan(Path::new(target), target, p)
}

fn show(t: &Tree, id: u32, depth: usize, most: usize) {
    for &c in t.children(id).iter().take(if depth == 0 { 40 } else { 8 }) {
        println!(
            "{:indent$}{:>9.2} GB  {}",
            "",
            t.disk(c) as f64 / (1u64 << 30) as f64,
            t.name(c),
            indent = depth * 4
        );
        if depth + 1 < most {
            show(t, c, depth + 1, most);
        }
    }
}

fn main() {
    let mut target = None;
    let (mut method, mut list, mut depth) = (None, false, 1);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--index" => method = Some(Method::Index),
            "--walk" => method = Some(Method::Walk),
            "--list" => list = true,
            "--depth" => depth = args.next().and_then(|d| d.parse().ok()).unwrap_or(1),
            _ => target = Some(a),
        }
    }
    let Some(target) = target else {
        eprintln!("usage: sniffer-cli <drive or image> [--index | --walk] [--list] [--depth N]");
        std::process::exit(2);
    };
    let s = match scan(&target, method, &Progress::default()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Couldn't scan {target}: {e}");
            std::process::exit(1);
        }
    };
    let t = &s.tree;
    if list {
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        for id in 1..t.len() as u32 {
            if let Some(p) = t.path(id) {
                let _ = writeln!(out, "{}\t{}\t{}", p.join("/"), t.size(id), t.disk(id));
            }
        }
        return;
    }
    println!("method      {:?}", s.method);
    if let Some(f) = &s.fallback {
        println!("fallback    {f}");
    }
    println!("time        {:.2} s", s.elapsed.as_secs_f64());
    println!("files       {}", t.files(ROOT_ID));
    println!("folders     {}", t.folders(ROOT_ID));
    println!("size        {}", t.size(ROOT_ID));
    println!("on disk     {}", t.disk(ROOT_ID));
    if let Some(u) = s.used {
        println!("drive used  {u}");
        println!(
            "accounted   {:.3} %",
            t.disk(ROOT_ID) as f64 / u.max(1) as f64 * 100.0
        );
    }
    println!("unreadable  {}", s.unreadable.len());
    for u in s.unreadable.iter().take(20) {
        println!("  {u}");
    }
    show(t, ROOT_ID, 0, depth);
}
