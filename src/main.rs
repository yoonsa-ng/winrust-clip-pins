//! ClipPins: a Win+V clipboard panel for WinRust with no limit on pinned items.
//! - Pins are saved encrypted for this Windows user. Recent copies stay in memory only.
//! - Copies that apps mark as private (password managers) are not kept.
//! - No network access, no admin rights.
//!   ClipPins.exe           stay in the background and answer Win+V
//!   ClipPins.exe --show    open or close the panel
//!   ClipPins.exe --quit    end the running one
#![windows_subsystem = "windows"]
#![allow(unsafe_op_in_unsafe_fn)]
mod panel;
mod picture;
mod selftest;
mod store;

use std::{io::Write, mem::zeroed, path::{Path, PathBuf}, ptr::{null, null_mut}, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
    System::{SystemInformation::GetLocalTime, Threading::CreateMutexW},
    UI::{HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2}, WindowsAndMessaging::*},
};

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

/// One line in log.txt. Never what was copied.
pub fn log(s: &str) {
    let mut t = unsafe { zeroed() };
    unsafe { GetLocalTime(&mut t) };
    if let Some(mut f) = DIR.get().and_then(|d| std::fs::OpenOptions::new().create(true).append(true).open(d.join("log.txt")).ok()) {
        let _ = write!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {s}\r\n", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    }
}

fn main() { std::process::exit(unsafe { run() }) }

unsafe fn run() -> i32 {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    std::panic::set_hook(Box::new(|p| log(&format!("error at {}", p.location().map_or_else(String::new, |l| l.to_string())))));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = args.first().map_or("", |s| s.as_str());
    picture::start();
    if let (true, Some(folder)) = (arg.starts_with("--selftest") || arg == "--resave", args.get(1)) {
        let _ = DIR.set(folder.into());
        return if arg == "--resave" { selftest::resave(Path::new(folder)) } else { selftest::run(Path::new(folder)) };
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = DIR.get_or_init(|| exe.parent().unwrap_or(Path::new(".")).into());
    if arg == "--show" || arg == "--quit" {
        let h = FindWindowW(null(), wide(panel::TITLE).as_ptr());
        if !h.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            AllowSetForegroundWindow(pid);
            PostMessageW(h, if arg == "--quit" { panel::QUIT } else { panel::SHOW }, 0, 0);
            return 0;
        }
        if arg == "--quit" { return 0; }
    }
    let one = CreateMutexW(null(), 1, wide(r"Local\WinRustClipPins").as_ptr());
    if one.is_null() || GetLastError() == ERROR_ALREADY_EXISTS { return 0; } // already running
    let mut store = store::Store::new(dir);
    let ready = store.load().and_then(|found| {
        if !found {
            let n = store.import_windows_pins();
            store.save()?;
            log(&format!("first start: {n} Windows pins added"));
        }
        Ok(())
    });
    if let Err(e) = ready {
        // never overwrite pins that could not be read
        log(&format!("pins not loaded: {e}"));
        let t = format!("The saved pins could not be read, so the clipboard panel did not start. Nothing was overwritten.\n\n{}", store.pin_file().display());
        MessageBoxW(null_mut(), wide(&t).as_ptr(), wide("WinRust clipboard").as_ptr(), MB_ICONWARNING);
        return 2;
    }
    panel::install(store);
    let h = panel::create();
    if h.is_null() { log("the panel's window could not be made"); return 3; }
    log(&format!("started (Rust), Win+V {}", if panel::has_hotkey() { "ready" } else { "still held by another program" }));
    if arg == "--show" { PostMessageW(h, panel::SHOW, 0, 0); }
    let mut m: MSG = zeroed();
    while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
        if panel::key(h, &m) { continue; }
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    0
}
