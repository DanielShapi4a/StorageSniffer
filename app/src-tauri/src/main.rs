#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! The app window. It scans and shows; there is no command that changes anything on a drive.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use sniffer_scan::Progress;
use sniffer_view::{Block, Details, Folder, Summary, View};
use tauri::State;

#[derive(Default)]
struct App {
    view: Mutex<Option<Arc<View>>>,
    /// The scan that is running, if any.
    progress: Mutex<Option<Arc<Progress>>>,
}

impl App {
    fn view(&self) -> Result<Arc<View>, String> {
        let view = self.view.lock().unwrap().clone();
        view.ok_or_else(|| "Nothing has been scanned yet".into())
    }
}

const GONE: &str = "That item isn't in the last scan";

#[derive(Serialize)]
struct Drive {
    name: String,
    label: String,
    file_system: String,
    total: u64,
    free: u64,
}

#[derive(Serialize)]
struct Status {
    items: u64,
    done: u64,
    total: u64,
}

#[tauri::command(async)]
fn drives() -> Vec<Drive> {
    #[cfg(windows)]
    return sniffer_scan::win::drives()
        .into_iter()
        .map(|d| Drive {
            name: d.name,
            label: d.label,
            file_system: d.file_system,
            total: d.total,
            free: d.free,
        })
        .collect();
    #[cfg(not(windows))]
    vec![]
}

#[tauri::command(async)]
fn scan(drive: String, app: State<App>) -> Result<Summary, String> {
    let letter = match drive.as_bytes() {
        [l @ b'A'..=b'Z', b':'] => *l as char,
        _ => return Err("That isn't a drive".into()),
    };
    let progress = Arc::new(Progress::default());
    {
        let mut running = app.progress.lock().unwrap();
        if running.is_some() {
            return Err("A scan is already running".into());
        }
        *running = Some(progress.clone());
    }
    // Two scans of a large drive needn't be in memory together.
    *app.view.lock().unwrap() = None;
    let result = run(letter, &progress);
    *app.progress.lock().unwrap() = None;
    let view = View::new(result.map_err(|e| e.to_string())?);
    let summary = view.summary();
    *app.view.lock().unwrap() = Some(Arc::new(view));
    Ok(summary)
}

#[cfg(windows)]
use sniffer_scan::win::scan as run;
#[cfg(not(windows))]
fn run(_: char, _: &Progress) -> Result<sniffer_scan::Scan, sniffer_scan::Error> {
    Err(sniffer_scan::Error::NotNtfs)
}

#[tauri::command]
fn progress(app: State<App>) -> Option<Status> {
    let running = app.progress.lock().unwrap();
    running.as_ref().map(|p| Status {
        items: p.items.load(Relaxed),
        done: p.done.load(Relaxed),
        total: p.total.load(Relaxed),
    })
}

#[tauri::command]
fn cancel(app: State<App>) {
    if let Some(p) = app.progress.lock().unwrap().as_ref() {
        p.cancel.store(true, Relaxed);
    }
}

#[tauri::command(async)]
fn folder(id: u32, app: State<App>) -> Result<Folder, String> {
    app.view()?.folder(id).ok_or_else(|| GONE.into())
}

#[tauri::command(async)]
fn details(id: u32, app: State<App>) -> Result<Details, String> {
    app.view()?.details(id).ok_or_else(|| GONE.into())
}

#[tauri::command(async)]
fn map(id: u32, w: f32, h: f32, app: State<App>) -> Result<Vec<Block>, String> {
    app.view()?.map(id, w, h).ok_or_else(|| GONE.into())
}

/// Shows an entry in File Explorer. Takes an entry of the scan, never a path from the screen.
#[tauri::command(async)]
fn reveal(id: u32, app: State<App>) -> Result<(), String> {
    let path = app.view()?.path(id).ok_or(GONE)?;
    if !std::path::Path::new(&path).exists() {
        return Err("It isn't there anymore. Scan again to update".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // File names can't contain quotes, so the path can't end the argument early.
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            drives, scan, progress, cancel, folder, details, map, reveal
        ])
        .run(tauri::generate_context!())
        .expect("the app window opens");
}
