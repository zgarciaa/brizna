//! The Windows app mode (Settings > Personalization > Colors) for
//! `theme = "system"`.
//!
//! winit 0.30 only reports `ThemeChanged` for a window created without a
//! preferred theme, and such a window has its native frame reset to the
//! system theme by winit on every `WM_SETTINGCHANGE`, even when brizna forces
//! one. So the window is always created with a theme, which keeps winit out
//! of it, and this module watches the setting itself: a window subclass sees
//! `WM_SETTINGCHANGE` with `"ImmersiveColorSet"` and sends
//! `UserEvent::SystemTheme`; the mode is read from the registry.

use crate::app::UserEvent;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_SETTINGCHANGE};
use windows::core::{PCWSTR, w};
use winit::event_loop::EventLoopProxy;

const SUBCLASS_ID: usize = 0x6272_7a74; // "brzt"

/// Whether Windows asks apps for a light theme. Missing value (older
/// Windows, or never changed): dark is not set, so light.
pub fn apps_use_light() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `value` and `size` outlive the call, and `size` is its size.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    err.is_err() || value != 0
}

/// Sends `UserEvent::SystemTheme` whenever the app mode may have changed.
/// The subclass lives until the window is destroyed.
pub fn watch(hwnd: HWND, proxy: EventLoopProxy<UserEvent>) {
    let data = Box::into_raw(Box::new(proxy));
    // SAFETY: `hwnd` is a live window of this thread; `data` is freed in
    // `WM_NCDESTROY`, or right away if the subclass was not installed.
    unsafe {
        if !SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, data as usize).as_bool() {
            drop(Box::from_raw(data));
            eprintln!("theme: cannot watch the system theme");
        }
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let proxy = data as *mut EventLoopProxy<UserEvent>;
    match msg {
        WM_SETTINGCHANGE if lparam.0 != 0 => {
            // SAFETY: for this message `lparam` is null or a NUL-terminated
            // UTF-16 string naming the changed area.
            let area = PCWSTR(lparam.0 as *const u16);
            let area = unsafe { area.as_wide() };
            if area.iter().copied().eq("ImmersiveColorSet".encode_utf16()) {
                // SAFETY: `data` is the proxy boxed in `watch`, alive until
                // `WM_NCDESTROY`.
                let _ = unsafe { &*proxy }.send_event(UserEvent::SystemTheme);
            }
        }
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID);
            drop(Box::from_raw(proxy));
        },
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}
