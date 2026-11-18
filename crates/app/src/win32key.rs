//! Console key events (win32-input-mode) from winit's `KeyEvent` plus the
//! raw key message, which winit does not expose.
//!
//! winit's message hook sees every `WM_(SYS)KEY{DOWN,UP}` before it is
//! dispatched; `hook` keeps the last one so the `KeyboardInput` event it
//! turns into can use its exact virtual-key code (a scan code cannot tell a
//! numpad digit under NumLock from Home and the like). The modifier and
//! lock state comes from `GetKeyState`, which reflects the message being
//! handled (winit emits key events while dispatching it).

use crate::input::{Win32Key, cs};
use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW, VIRTUAL_KEY, VK_CAPITAL, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_MENU, VK_NUMLOCK, VK_PACKET, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_SCROLL, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};
use winit::event::{ElementState, KeyEvent};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::platform::scancode::PhysicalKeyExtScancode;

/// The parts of a key message winit drops.
#[derive(Clone, Copy, Debug)]
pub struct KeyMsg {
    vk: u16,
    /// Scan code with 0xE0 in the high byte for extended keys (winit's form).
    scancode: u32,
}

pub type LastKeyMsg = Rc<Cell<Option<KeyMsg>>>;

/// Message hook for `EventLoopBuilderExtWindows::with_msg_hook`: records
/// key messages and never consumes one.
pub fn hook(last: LastKeyMsg) -> impl FnMut(*const c_void) -> bool + 'static {
    move |msg| {
        // SAFETY: winit passes a pointer to the `MSG` it just retrieved.
        let msg = unsafe { &*(msg as *const MSG) };
        if matches!(msg.message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
            let l = msg.lParam.0 as u32;
            let mut scancode = (l >> 16) & 0xff;
            if l & (1 << 24) != 0 {
                scancode |= 0xe000;
            }
            last.set(Some(KeyMsg { vk: msg.wParam.0 as u16, scancode }));
        }
        false
    }
}

/// Virtual-key code for a scan code under the current layout, with the
/// left/right variants folded the way key messages report them.
fn vk_from_scancode(scancode: u32) -> u16 {
    let vk = unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK_EX) } as u16;
    match VIRTUAL_KEY(vk) {
        VK_LSHIFT | VK_RSHIFT => VK_SHIFT.0,
        VK_LCONTROL | VK_RCONTROL => VK_CONTROL.0,
        VK_LMENU | VK_RMENU => VK_MENU.0,
        _ => vk,
    }
}

fn control_key_state(enhanced: bool) -> u32 {
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
    let on = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } & 1 != 0;
    let flags = [
        (down(VK_RMENU), cs::RIGHT_ALT),
        (down(VK_LMENU), cs::LEFT_ALT),
        (down(VK_RCONTROL), cs::RIGHT_CTRL),
        (down(VK_LCONTROL), cs::LEFT_CTRL),
        (down(VK_SHIFT), cs::SHIFT),
        (on(VK_NUMLOCK), cs::NUMLOCK),
        (on(VK_SCROLL), cs::SCROLLLOCK),
        (on(VK_CAPITAL), cs::CAPSLOCK),
        (enhanced, cs::ENHANCED),
    ];
    flags.iter().filter(|(set, _)| *set).fold(0, |acc, (_, f)| acc | f)
}

/// The console key event for `event`. `None` for keys without a scan code
/// (`VK_PACKET`: text from the emoji panel or an IME) and for presses that
/// produce more than one UTF-16 unit (a dead key followed by a key it does
/// not combine with); their text is sent as plain input instead.
pub fn key_event(event: &KeyEvent, msg: Option<KeyMsg>) -> Option<Win32Key> {
    let scancode = event.physical_key.to_scancode().filter(|&s| s & 0xff != 0)?;
    let vk = match msg {
        Some(m) if m.scancode == scancode => m.vk,
        _ => vk_from_scancode(scancode),
    };
    if vk == 0 || vk == VK_PACKET.0 {
        return None;
    }
    let down = event.state == ElementState::Pressed;
    let mut uc = 0;
    if down && let Some(text) = event.text_with_all_modifiers() {
        let mut units = text.encode_utf16();
        uc = units.next().unwrap_or(0);
        if units.next().is_some() {
            return None;
        }
    }
    let enhanced = scancode & 0xff00 == 0xe000;
    Some(Win32Key { vk, sc: (scancode & 0xff) as u16, uc, down, cs: control_key_state(enhanced) })
}
