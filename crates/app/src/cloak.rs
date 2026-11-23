//! Cloaked windows (`DWMWA_CLOAKED`): a window on another virtual desktop
//! is cloaked by the shell. It is not visible, but `Present` keeps
//! returning `S_OK` (milestone 3), so nothing else tells brizna to stop
//! drawing.
//!
//! An out-of-context WinEvent hook on `EVENT_OBJECT_CLOAKED` /
//! `EVENT_OBJECT_UNCLOAKED` reports the changes without polling: its
//! callback runs from this thread's message loop and sends
//! `UserEvent::Cloaked` with the event's window. The hook is installed once
//! per process, for all its windows; a WinEvent callback has no user data,
//! so the proxy lives in a thread local.

use crate::app::{UserEvent, WinKey};
use std::cell::RefCell;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DWMWA_CLOAKED, DwmGetWindowAttribute, DwmSetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
};
use windows::core::BOOL;
use winit::event_loop::EventLoopProxy;

thread_local! {
    static PROXY: RefCell<Option<EventLoopProxy<UserEvent>>> = const { RefCell::new(None) };
}

/// Sends `UserEvent::Cloaked` whenever a window of this process is cloaked
/// or uncloaked (the app ignores the ones it does not own). Installed once;
/// the hook lives as long as the process.
pub fn watch(proxy: EventLoopProxy<UserEvent>) {
    if PROXY.with(|p| p.borrow_mut().replace(proxy).is_some()) {
        return;
    }
    // SAFETY: the callback is a plain function; out of context, it runs on
    // this thread.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            None,
            Some(on_event),
            GetCurrentProcessId(),
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if hook.is_invalid() {
        eprintln!("cloak: cannot watch the window's cloaking");
    }
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    PROXY.with(|p| {
        if let Some(proxy) = p.borrow().as_ref() {
            let _ = proxy.send_event(UserEvent::Cloaked(WinKey::of(hwnd), event == EVENT_OBJECT_CLOAKED));
        }
    });
}

/// Whether the window is cloaked now, for any reason.
pub fn is_cloaked(hwnd: HWND) -> bool {
    let mut v = 0u32;
    // SAFETY: `v` is the `DWORD` the attribute is read into.
    let r = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut v).cast(), size_of::<u32>() as u32) };
    r.is_ok() && v != 0
}

/// Cloaks or uncloaks the window from inside the app (`DWM_CLOAKED_APP`),
/// for `mem-bench`: another process cannot cloak brizna's window.
pub fn set_cloaked(hwnd: HWND, cloak: bool) {
    let v = BOOL::from(cloak);
    // SAFETY: `v` is the `BOOL` the attribute takes.
    let r = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const v).cast(), size_of::<BOOL>() as u32) };
    if let Err(e) = r {
        eprintln!("cloak: {e}");
    }
}
