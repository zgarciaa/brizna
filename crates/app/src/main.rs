// Release builds are GUI-subsystem (no console window); debug builds keep
// the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "alloc-count")]
mod alloc_count;
mod app;
mod args;
mod blocks;
mod chrome;
mod clipboard;
mod cloak;
mod config_watch;
mod dock;
mod editor;
mod highlight;
mod history;
mod input;
mod keymap;
mod kitty;
mod links;
mod mouse;
mod notices;
mod palette;
mod panes;
mod quick;
mod scrollbar;
mod search;
mod session;
mod shell;
mod shells;
mod snapshot;
mod suggest;
mod system_theme;
mod tabs;
mod ui_sample;
mod win32key;

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::HSTRING;

fn main() {
    let start = std::time::Instant::now();
    brizna_trace::name_thread("ui");
    #[cfg(feature = "alloc-count")]
    alloc_count::track_this_thread();
    let (cwd, problems) = args::parse(std::env::args_os().skip(1));
    for p in problems {
        eprintln!("brizna: {p}");
    }
    if let Err(e) = app::run(start, cwd) {
        eprintln!("brizna: {e}");
        unsafe {
            MessageBoxW(None, &HSTRING::from(e.as_str()), &HSTRING::from("brizna"), MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }
}
