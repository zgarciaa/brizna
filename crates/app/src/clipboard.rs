//! Win32 clipboard, Unicode text only (`CF_UNICODETEXT`), and whether it
//! holds an image.

use std::time::Duration;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};

/// `CF_UNICODETEXT` (lives in `Win32_System_Ole`, too big a feature for a
/// constant).
const CF_UNICODETEXT: u32 = 13;
/// `CF_BITMAP`, `CF_DIB` and `CF_DIBV5`: what a screenshot (Print Screen,
/// Win+Shift+S) or "Copy image" puts there.
const IMAGE_FORMATS: [u32; 3] = [2, 8, 17];

/// Whether the clipboard holds an image (it need not be opened for this).
pub fn has_image() -> bool {
    IMAGE_FORMATS.iter().any(|&f| unsafe { IsClipboardFormatAvailable(f) }.is_ok())
}

/// Opens the clipboard, retrying briefly: another process may hold it.
fn open(hwnd: HWND) -> Result<Clipboard, String> {
    let mut last = None;
    for _ in 0..10 {
        match unsafe { OpenClipboard(Some(hwnd)) } {
            Ok(()) => return Ok(Clipboard),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(format!("open clipboard: {}", last.map_or_else(String::new, |e| e.to_string())))
}

/// An open clipboard; closed on drop.
struct Clipboard;

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

pub fn set_text(hwnd: HWND, text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let _cb = open(hwnd)?;
    unsafe {
        EmptyClipboard().map_err(|e| format!("empty clipboard: {e}"))?;
        let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).map_err(|e| format!("clipboard alloc: {e}"))?;
        let dst = GlobalLock(mem) as *mut u16;
        if dst.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err("clipboard lock failed".into());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        // Reports an "error" once the lock count reaches zero.
        let _ = GlobalUnlock(mem);
        // On success the clipboard owns the memory.
        if let Err(e) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))) {
            let _ = GlobalFree(Some(mem));
            return Err(format!("set clipboard: {e}"));
        }
    }
    Ok(())
}

/// The clipboard's text, if it holds any.
pub fn get_text(hwnd: HWND) -> Option<String> {
    let _cb = open(hwnd).map_err(|e| eprintln!("{e}")).ok()?;
    unsafe {
        let h = GetClipboardData(CF_UNICODETEXT).ok()?;
        let mem = HGLOBAL(h.0);
        let src = GlobalLock(mem) as *const u16;
        if src.is_null() {
            return None;
        }
        // The text ends at its NUL, or at the block's end if it has none.
        let units = std::slice::from_raw_parts(src, GlobalSize(mem) / 2);
        let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..len]);
        let _ = GlobalUnlock(mem);
        Some(text)
    }
}
