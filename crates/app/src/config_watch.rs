//! The `config-watch` thread (one per process): waits for changes to
//! `config.toml` with `ReadDirectoryChangesW` on its directory, lets a
//! burst of writes settle, reparses the file and hands the result to the UI
//! as `UserEvent::ConfigChanged`.
//!
//! Editors that save through a temporary file and a rename show up as a
//! rename to `config.toml`. One save can still produce several
//! notifications; the UI ignores a reload equal to the current config.

use crate::app::UserEvent;
use std::ffi::c_void;
use std::path::Path;
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows::core::HSTRING;
use winit::event_loop::EventLoopProxy;

const THREAD_STACK: usize = 256 * 1024;
/// Time for a save to finish before the file is read.
const DEBOUNCE: Duration = Duration::from_millis(100);
const FILE_NAME: &str = "config.toml";

/// Starts watching the config directory, creating it if needed so a config
/// written later is picked up. Failures are logged; the app runs without
/// hot reload.
pub fn spawn(proxy: EventLoopProxy<UserEvent>) {
    let Some(dir) = brizna_config::config_path().and_then(|p| p.parent().map(Path::to_path_buf)) else {
        return;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("config watch: {}: {e}", dir.display());
        return;
    }
    let spawned = std::thread::Builder::new().name("config-watch".into()).stack_size(THREAD_STACK).spawn(move || {
        if let Err(e) = watch(&dir, &proxy) {
            eprintln!("config watch: {}: {e}", dir.display());
        }
    });
    if let Err(e) = spawned {
        eprintln!("config watch: {e}");
    }
}

fn watch(dir: &Path, proxy: &EventLoopProxy<UserEvent>) -> windows::core::Result<()> {
    let dir: HSTRING = dir.into();
    // The handle lives as long as the process (the thread never returns
    // while the directory exists).
    let handle: HANDLE = unsafe {
        CreateFileW(
            &dir,
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )?
    };
    // DWORD-aligned, as `FILE_NOTIFY_INFORMATION` records require.
    let mut buf = [0u32; 1024];
    loop {
        let mut len = 0u32;
        unsafe {
            ReadDirectoryChangesW(
                handle,
                buf.as_mut_ptr() as *mut c_void,
                size_of_val(&buf) as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE,
                Some(&mut len),
                None,
                None,
            )?
        };
        // `len == 0`: more changes than fit in the buffer; reload anyway.
        if len == 0 || names_config(&buf, len as usize) {
            std::thread::sleep(DEBOUNCE);
            if proxy.send_event(UserEvent::ConfigChanged(Box::new(brizna_config::reload()))).is_err() {
                return Ok(()); // The event loop is gone.
            }
        }
    }
}

/// Whether any `FILE_NOTIFY_INFORMATION` record in the first `len` bytes of
/// `buf` names `config.toml` (case-insensitively, as NTFS does).
fn names_config(buf: &[u32], len: usize) -> bool {
    // SAFETY: the same memory seen as UTF-16 units; u32 alignment covers u16.
    let units = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u16, buf.len() * 2) };
    let mut off = 0;
    while off + 12 <= len {
        let (next, name_bytes) = (buf[off / 4] as usize, buf[off / 4 + 2] as usize);
        let start = (off + 12) / 2;
        if let Some(name) = units.get(start..start + name_bytes / 2)
            && name.len() == FILE_NAME.len()
            && name.iter().zip(FILE_NAME.bytes()).all(|(&c, n)| c < 128 && (c as u8).to_ascii_lowercase() == n)
        {
            return true;
        }
        if next == 0 {
            break;
        }
        off += next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds the records ReadDirectoryChangesW would return for `names`.
    fn records(names: &[&str]) -> (Vec<u32>, usize) {
        let mut buf = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let units: Vec<u16> = name.encode_utf16().collect();
            let size = (12 + units.len() * 2).div_ceil(4) * 4;
            let next = if i + 1 == names.len() { 0 } else { size as u32 };
            buf.extend([next, 3, (units.len() * 2) as u32]);
            let mut words = units.chunks(2).map(|c| c[0] as u32 | (*c.get(1).unwrap_or(&0) as u32) << 16);
            buf.extend(words.by_ref());
        }
        let len = buf.len() * 4;
        (buf, len)
    }

    #[test]
    fn finds_the_config_among_records() {
        let (buf, len) = records(&["config.toml"]);
        assert!(names_config(&buf, len));
        let (buf, len) = records(&["config.toml~", "notes.txt", "Config.TOML"]);
        assert!(names_config(&buf, len));
        let (buf, len) = records(&["config.toml.tmp", "brizna.log"]);
        assert!(!names_config(&buf, len));
        let (buf, len) = records(&["ñconfig.tom"]);
        assert!(!names_config(&buf, len));
    }
}
