//! Shows the app's screen in a browser, on a folder or an NTFS image. For working on the screen
//! without Windows: `cargo run --example serve -- <folder or image> [port]`

use serde_json::{Value, json};
use sniffer_scan::{Progress, mft, walk};
use sniffer_view::View;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

const BRIDGE: &str = "window.__TAURI__={core:{invoke:async(c,a)=>{const r=await fetch('/call/'+c,{method:'POST',body:JSON.stringify(a||{})});if(!r.ok)throw await r.text();return r.json()}}};";

fn main() {
    let mut args = std::env::args().skip(1);
    let target = args.next().expect("a folder or an image");
    let port = args.next().unwrap_or("8123".into());
    let run = || {
        let p = Progress::default();
        let path = Path::new(&target);
        let s = if path.is_file() {
            mft::scan(|| std::fs::File::open(path), "C:", &p)
        } else {
            walk::scan(path, "C:", &p)
        };
        View::new(s.expect("a scan"))
    };
    let mut view = run();
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/ui");
    let server = std::net::TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    println!("http://127.0.0.1:{port}");
    for stream in server.incoming().flatten() {
        let mut r = BufReader::new(stream);
        let (mut line, mut len) = (String::new(), 0);
        if r.read_line(&mut line).is_err() {
            continue;
        }
        let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                break;
            }
            if let Some(n) = h.to_lowercase().strip_prefix("content-length:") {
                len = n.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0; len];
        let _ = r.read_exact(&mut body);
        let (kind, out) = if path == "/bridge.js" {
            ("text/javascript", Some(BRIDGE.into()))
        } else if let Some(cmd) = path.strip_prefix("/call/") {
            let a: Value = serde_json::from_slice(&body).unwrap_or_default();
            let id = a["id"].as_u64().unwrap_or(0) as u32;
            let n = |k: &str| a[k].as_f64().unwrap_or(0.0) as f32;
            let v = match cmd {
                "drives" => {
                    let used = view.summary().used.unwrap_or(view.summary().disk);
                    json!([{"name": "C:", "label": "Test", "file_system": "NTFS", "total": used * 5 / 4, "free": used / 4}])
                }
                "scan" => {
                    view = run();
                    json!(view.summary())
                }
                "progress" => json!({"items": 0, "done": 0, "total": 0}),
                "folder" => json!(view.folder(id)),
                "details" => json!(view.details(id)),
                "map" => json!(view.map(id, n("w"), n("h"))),
                _ => Value::Null,
            };
            ("application/json", Some(v.to_string().into_bytes()))
        } else {
            let name = path.trim_start_matches('/');
            let name = if name.is_empty() { "index.html" } else { name };
            let kind = match name.rsplit('.').next() {
                Some("html") => "text/html",
                Some("js") => "text/javascript",
                Some("css") => "text/css",
                _ => "application/octet-stream",
            };
            let file = (!name.contains("..")).then(|| std::fs::read(ui.join(name)).ok());
            let file = file.flatten().map(|b| {
                if name == "index.html" {
                    let s = String::from_utf8_lossy(&b).into_owned();
                    s.replace("<script", "<script src=\"bridge.js\"></script><script")
                        .into_bytes()
                } else {
                    b
                }
            });
            (kind, file)
        };
        let status = if out.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        };
        let out = out.unwrap_or_default();
        let mut w = r.into_inner();
        let _ = write!(
            w,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            out.len()
        );
        let _ = w.write_all(&out);
    }
}
