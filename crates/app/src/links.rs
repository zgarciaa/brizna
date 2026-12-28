//! Links under the pointer: with Ctrl held over a pane, the link under it
//! (an OSC 8 link or a plain URL, found by `Term::link_at`) is underlined
//! in the accent color and the pointer becomes a hand; Ctrl+click opens
//! it. The hover is looked up again at every frame while Ctrl is held, so
//! output and scrolling under a still pointer keep it right; its buffers
//! are kept, so that allocates nothing.

use crate::tabs::PaneId;
use brizna_render::{CellMetrics, Frame, Prim, Rect, Scene};
use brizna_term::{LinkHit, LinkSpan};

/// The link the pointer is over, in one window.
#[derive(Default)]
pub struct Hover {
    /// The pane it is in; `None` with nothing hovered.
    pub pane: Option<PaneId>,
    pub hit: LinkHit,
    /// `BRIZNA_BENCH` only: a view cell of the focused pane hovered as if
    /// Ctrl were held over it (`bench:hover <row> <col>`).
    pub forced: Option<(usize, usize)>,
}

impl Hover {
    pub fn clear(&mut self) {
        self.pane = None;
        self.hit.clear();
    }

    pub fn active(&self) -> bool {
        self.pane.is_some() && !self.hit.is_empty()
    }
}

/// Pushes the underline of the cells `spans` in `frame` (its pane) into
/// `scene`: at the font's underline position, at least 1 px thick.
pub fn underline<'a>(
    scene: &mut Scene,
    spans: impl IntoIterator<Item = &'a LinkSpan>,
    frame: &Frame,
    cell: CellMetrics,
    color: u32,
) {
    let (cw, ch) = (cell.width as f32, cell.height as f32);
    let x0 = frame.rect.x + frame.padding[0];
    let y0 = frame.rect.y + frame.padding[1];
    let h = cell.underline_thickness.max(1) as f32;
    for s in spans {
        let cols = s.cols.start.min(frame.cols)..s.cols.end.min(frame.cols);
        if s.row >= frame.rows || cols.is_empty() {
            continue;
        }
        let x = x0 + cols.start as f32 * cw;
        let y = y0 + s.row as f32 * ch + cell.underline_pos as f32;
        scene.over.push(Prim::Rect { rect: Rect::new(x, y, cols.len() as f32 * cw, h), color });
    }
}

/// Why a link is not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not `http`, `https` or `file`.
    Scheme,
    /// A `file` URI on another machine (only this one and WSL's
    /// `wsl.localhost` / `wsl$` shares are opened).
    Host,
}

/// Whether `uri` may be opened: `http` and `https`, and `file` with no
/// host, `localhost` or a WSL share host.
pub fn openable(uri: &str) -> Result<(), Refused> {
    let (scheme, rest) = uri.split_once(':').ok_or(Refused::Scheme)?;
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        return Ok(());
    }
    if !scheme.eq_ignore_ascii_case("file") {
        return Err(Refused::Scheme);
    }
    let host = rest.strip_prefix("//").map_or("", |r| r.split('/').next().unwrap_or(""));
    if ["", "localhost", "wsl.localhost", "wsl$"].iter().any(|h| host.eq_ignore_ascii_case(h)) {
        Ok(())
    } else {
        Err(Refused::Host)
    }
}

/// Opens `uri` in its default app (`ShellExecuteW`, as the palette opens
/// the config), if `openable`.
pub fn open(uri: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};
    openable(uri).map_err(|r| format!("not opened ({r:?}): {uri}"))?;
    let target = HSTRING::from(uri);
    let r = unsafe { ShellExecuteW(None, w!("open"), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // > 32 on success (`ShellExecuteW`'s documented contract).
    if r.0 as usize > 32 { Ok(()) } else { Err(format!("could not open {uri} (ShellExecute {})", r.0 as usize)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_links_open() {
        assert_eq!(openable("https://example.com/a"), Ok(()));
        assert_eq!(openable("HTTP://x"), Ok(()));
        assert_eq!(openable("file:///C:/Users/x/a.txt"), Ok(()));
        assert_eq!(openable("file://localhost/C:/a"), Ok(()));
        assert_eq!(openable("file://wsl.localhost/Ubuntu/home/a"), Ok(()));
        assert_eq!(openable("file://wsl$/Ubuntu/home/a"), Ok(()));
        assert_eq!(openable("file://build-box/home/a"), Err(Refused::Host));
        assert_eq!(openable("ms-settings:display"), Err(Refused::Scheme));
        assert_eq!(openable("javascript:alert(1)"), Err(Refused::Scheme));
        assert_eq!(openable("no scheme"), Err(Refused::Scheme));
    }
}
