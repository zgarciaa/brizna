//! Theme color tokens. Colors are stored as packed RGBA
//! (`r | g << 8 | b << 16 | a << 24`), the layout the renderer consumes
//! (`R8G8B8A8_UNORM`).

use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Rgba(pub u32);

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::new(r, g, b, 0xff)
    }
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self(r as u32 | (g as u32) << 8 | (b as u32) << 16 | (a as u32) << 24)
    }
    pub const fn hex(v: u32) -> Self {
        Self::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    pub const fn r(self) -> u8 {
        self.0 as u8
    }
    pub const fn g(self) -> u8 {
        (self.0 >> 8) as u8
    }
    pub const fn b(self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn a(self) -> u8 {
        (self.0 >> 24) as u8
    }
    pub const fn with_alpha(self, a: u8) -> Self {
        Self((self.0 & 0x00ff_ffff) | (a as u32) << 24)
    }
    /// `self` drawn with its alpha over the opaque color `under`; the
    /// result is opaque.
    pub fn over(self, under: Rgba) -> Rgba {
        let a = self.a() as u32;
        let mix = |o: u8, u: u8| ((o as u32 * a + u as u32 * (255 - a) + 127) / 255) as u8;
        Rgba::rgb(mix(self.r(), under.r()), mix(self.g(), under.g()), mix(self.b(), under.b()))
    }
    pub fn to_f32(self) -> [f32; 4] {
        [self.r(), self.g(), self.b(), self.a()].map(|c| c as f32 / 255.0)
    }
    /// WCAG relative luminance of the color (alpha ignored).
    pub fn luminance(self) -> f64 {
        let lin = &*LINEAR;
        0.2126 * lin[self.r() as usize] + 0.7152 * lin[self.g() as usize] + 0.0722 * lin[self.b() as usize]
    }
}

/// The linear value of each sRGB channel value: `powf` for every channel is
/// most of the time of a contrast search (`readable`).
static LINEAR: LazyLock<[f64; 256]> = LazyLock::new(|| {
    std::array::from_fn(|c| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    })
});

/// WCAG contrast ratio between two opaque colors, from 1 to 21.
pub fn contrast(a: Rgba, b: Rgba) -> f64 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The least contrast the terminal keeps between text and a background
/// color an app chose (`readable`): WCAG AA for normal text. Blue on
/// green (`ls`'s `ow=34;42`) is 1.45:1 in the dark theme.
pub const MIN_CONTRAST: f64 = 4.5;

/// `fg` if it has `min` contrast with `bg`; else `fg` moved toward
/// whichever of `a` and `b` contrasts more with `bg` (the theme's
/// background and foreground), just far enough to reach `min`, so it keeps
/// its hue. If even that color does not reach it, that color.
pub fn readable(fg: Rgba, bg: Rgba, a: Rgba, b: Rgba, min: f64) -> Rgba {
    if contrast(fg, bg) >= min {
        return fg;
    }
    let target = if contrast(a, bg) >= contrast(b, bg) { a } else { b };
    if contrast(target, bg) < min {
        return target.with_alpha(fg.a());
    }
    let mix = |t: f32| {
        let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        Rgba::new(m(fg.r(), target.r()), m(fg.g(), target.g()), m(fg.b(), target.b()), fg.a())
    };
    // The least mix that reaches `min`.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..8 {
        let mid = (lo + hi) / 2.0;
        if contrast(mix(mid), bg) >= min {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(hi)
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: &'static str,
    /// Dark background: winit and DWM draw dark native frames for it.
    pub dark: bool,
    /// Terminal background.
    pub background: Rgba,
    pub foreground: Rgba,
    pub cursor: Rgba,
    /// Glyph color under a block cursor.
    pub cursor_text: Rgba,
    /// Translucent, blended over the cell background.
    pub selection: Rgba,
    /// 16 ANSI colors: 0-7 normal, 8-15 bright.
    pub ansi: [Rgba; 16],
    /// Shader contrast boost for glyph coverage (0 = linear).
    pub text_contrast: f32,

    // Window chrome.
    pub accent: Rgba,
    pub titlebar: Rgba,
    pub tab_active: Rgba,
    pub tab_hover: Rgba,
    pub tab_text: Rgba,
    pub tab_text_inactive: Rgba,
    /// Split dividers and the window border.
    pub divider: Rgba,
    /// Translucent, over the title bar.
    pub button_hover: Rgba,
    /// The close button under the pointer.
    pub close_hover: Rgba,
    /// Translucent scrollbar thumb, over the terminal background.
    pub scrollbar: Rgba,
    /// Translucent overlay on unfocused panes.
    pub pane_dim: Rgba,
    /// Block card headers and the input editor dock.
    pub block_header: Rgba,
    /// A finished command block's card behind its output: a step from
    /// `background`.
    pub block: Rgba,
    /// A card's duration text, and its stripe when the exit is unknown.
    pub block_meta: Rgba,
    /// The stripe of a block that exited 0.
    pub success: Rgba,
    /// The stripe and the exit code of a block that failed.
    pub error: Rgba,
    /// Translucent, over the cells of a scrollback search match.
    pub search_match: Rgba,
    /// Translucent, over the cells of the current match.
    pub search_current: Rgba,
    /// Quick select's labels and the underline of what they copy.
    pub label: Rgba,
    pub label_text: Rgba,
}

impl Theme {
    /// Color from the 256-entry xterm palette.
    pub fn indexed(&self, idx: u8) -> Rgba {
        match idx {
            0..=15 => self.ansi[idx as usize],
            16..=231 => {
                let i = idx - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Rgba::rgb(level(i / 36), level((i / 6) % 6), level(i % 6))
            }
            232..=255 => {
                let v = 8 + (idx - 232) * 10;
                Rgba::rgb(v, v, v)
            }
        }
    }
}

const DARK_BG: Rgba = Rgba::hex(0x141518);
const DARK_FG: Rgba = Rgba::hex(0xd8dce4);
const DARK_ACCENT: Rgba = Rgba::hex(0x6e9cf7);

/// brizna's dark theme (the default): a near-neutral, slightly cool gray
/// with a blue accent.
pub const DARK: Theme = Theme {
    name: "dark",
    dark: true,
    background: DARK_BG,
    foreground: DARK_FG,
    cursor: Rgba::hex(0x8fb0f7),
    cursor_text: DARK_BG,
    selection: DARK_ACCENT.with_alpha(0x50),
    ansi: [
        Rgba::hex(0x1e2026), // black
        Rgba::hex(0xef6b73), // red
        Rgba::hex(0x8ccf7e), // green
        Rgba::hex(0xe5c76b), // yellow
        Rgba::hex(0x6e9cf7), // blue
        Rgba::hex(0xc792ea), // magenta
        Rgba::hex(0x67cbe7), // cyan
        Rgba::hex(0xb9bec9), // white
        Rgba::hex(0x636a78), // bright black
        Rgba::hex(0xff8a92), // bright red
        Rgba::hex(0xa6e394), // bright green
        Rgba::hex(0xf2d88a), // bright yellow
        Rgba::hex(0x93b6fa), // bright blue
        Rgba::hex(0xdab0f5), // bright magenta
        Rgba::hex(0x8adcf0), // bright cyan
        Rgba::hex(0xeef0f4), // bright white
    ],
    text_contrast: 0.6,
    accent: DARK_ACCENT,
    titlebar: Rgba::hex(0x0f1013),
    tab_active: Rgba::hex(0x22252b),
    tab_hover: Rgba::hex(0x1b1d22),
    tab_text: DARK_FG,
    tab_text_inactive: Rgba::hex(0x8a909c),
    divider: Rgba::hex(0x363a43),
    button_hover: Rgba::new(0xff, 0xff, 0xff, 0x18),
    close_hover: Rgba::hex(0xc42b1c),
    scrollbar: DARK_FG.with_alpha(0x50),
    pane_dim: DARK_BG.with_alpha(0x66),
    block_header: Rgba::hex(0x1d1f24),
    block: Rgba::hex(0x18191d),
    block_meta: Rgba::hex(0x8a909c),
    success: Rgba::hex(0x8ccf7e),
    error: Rgba::hex(0xef6b73),
    search_match: Rgba::hex(0xe5c76b).with_alpha(0x38),
    search_current: Rgba::hex(0xf0a050).with_alpha(0x70),
    label: Rgba::hex(0xc792ea),
    label_text: DARK_BG,
};

const LIGHT_BG: Rgba = Rgba::hex(0xf7f8fa);
const LIGHT_FG: Rgba = Rgba::hex(0x24272e);
const LIGHT_ACCENT: Rgba = Rgba::hex(0x2f63c8);

/// brizna's light theme: the same cool gray and blue accent. The bright
/// colors are more saturated rather than lighter, so they stay readable as
/// text; white and bright white are light grays, used as backgrounds.
pub const LIGHT: Theme = Theme {
    name: "light",
    dark: false,
    background: LIGHT_BG,
    foreground: LIGHT_FG,
    cursor: LIGHT_ACCENT,
    cursor_text: LIGHT_BG,
    selection: LIGHT_ACCENT.with_alpha(0x50),
    ansi: [
        Rgba::hex(0x24272e), // black
        Rgba::hex(0xc4313b), // red
        Rgba::hex(0x2b7a2f), // green
        Rgba::hex(0x8a6200), // yellow
        Rgba::hex(0x2f63c8), // blue
        Rgba::hex(0x8e44ad), // magenta
        Rgba::hex(0x0f7487), // cyan
        Rgba::hex(0xd3d6dc), // white
        Rgba::hex(0x5f6672), // bright black
        Rgba::hex(0xb8303a), // bright red
        Rgba::hex(0x217a28), // bright green
        Rgba::hex(0x7d5c00), // bright yellow
        Rgba::hex(0x2a5bd8), // bright blue
        Rgba::hex(0x9a3cc0), // bright magenta
        Rgba::hex(0x0a7787), // bright cyan
        Rgba::hex(0xeceef2), // bright white
    ],
    text_contrast: 0.2,
    accent: LIGHT_ACCENT,
    titlebar: Rgba::hex(0xe8eaee),
    tab_active: LIGHT_BG,
    tab_hover: Rgba::hex(0xf0f1f4),
    tab_text: LIGHT_FG,
    tab_text_inactive: Rgba::hex(0x60666f),
    divider: Rgba::hex(0xc8ccd4),
    button_hover: Rgba::new(0, 0, 0, 0x12),
    close_hover: Rgba::hex(0xc42b1c),
    scrollbar: LIGHT_FG.with_alpha(0x50),
    pane_dim: LIGHT_BG.with_alpha(0x80),
    block_header: Rgba::hex(0xeceef2),
    block: Rgba::hex(0xf2f3f6),
    block_meta: Rgba::hex(0x60666f),
    success: Rgba::hex(0x2b7a2f),
    error: Rgba::hex(0xc4313b),
    search_match: Rgba::hex(0xf2c94c).with_alpha(0x80),
    search_current: Rgba::hex(0xf08c28).with_alpha(0xa0),
    label: Rgba::hex(0x8e44ad),
    label_text: LIGHT_BG,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_text_on_an_app_background() {
        for t in [&DARK, &LIGHT] {
            let (blue, green) = (t.indexed(4), t.indexed(2));
            let r = readable(blue, green, t.background, t.foreground, MIN_CONTRAST);
            assert!(contrast(r, green) >= MIN_CONTRAST, "{}: {r:?}", t.name);
            // Still blue: moved toward black or white, not to another hue.
            assert!(r.b() >= r.r() && r.b() >= r.g().saturating_sub(8), "{}: {r:?}", t.name);
            // Just enough: a smaller step would not do.
            assert!(contrast(r, green) < MIN_CONTRAST + 1.0, "{}: {r:?}", t.name);
            // Text that reads is left alone.
            assert_eq!(readable(t.foreground, t.background, t.background, t.foreground, MIN_CONTRAST), t.foreground);
        }
        // Alpha (dim) is kept.
        let dim = DARK.indexed(4).with_alpha(0x99);
        assert_eq!(readable(dim, DARK.indexed(2), DARK.background, DARK.foreground, MIN_CONTRAST).a(), 0x99);
    }

    #[test]
    fn packing() {
        let c = Rgba::hex(0x123456);
        assert_eq!((c.r(), c.g(), c.b(), c.a()), (0x12, 0x34, 0x56, 0xff));
    }

    #[test]
    fn blending() {
        let under = Rgba::hex(0x000000);
        assert_eq!(Rgba::hex(0xff8040).over(under), Rgba::hex(0xff8040));
        assert_eq!(Rgba::new(0xff, 0x80, 0x40, 0).over(Rgba::hex(0x123456)), Rgba::hex(0x123456));
        assert_eq!(Rgba::new(0xff, 0xff, 0xff, 0x80).over(under), Rgba::hex(0x808080));
    }

    #[test]
    fn palette_256() {
        for t in [&DARK, &LIGHT] {
            assert_eq!(t.indexed(16), Rgba::rgb(0, 0, 0));
            assert_eq!(t.indexed(231), Rgba::rgb(255, 255, 255));
            assert_eq!(t.indexed(196), Rgba::rgb(255, 0, 0));
            assert_eq!(t.indexed(232), Rgba::rgb(8, 8, 8));
            assert_eq!(t.indexed(255), Rgba::rgb(238, 238, 238));
        }
    }

    #[test]
    fn contrast_ratio() {
        assert!((contrast(Rgba::hex(0x000000), Rgba::hex(0xffffff)) - 21.0).abs() < 1e-9);
        assert!((contrast(Rgba::hex(0x777777), Rgba::hex(0x777777)) - 1.0).abs() < 1e-9);
        // Order does not matter.
        assert_eq!(
            contrast(Rgba::hex(0x336699), Rgba::hex(0xeeeeee)),
            contrast(Rgba::hex(0xeeeeee), Rgba::hex(0x336699))
        );
    }

    #[track_caller]
    fn at_least(t: &Theme, what: &str, a: Rgba, b: Rgba, min: f64) {
        let c = contrast(a, b);
        assert!(c >= min, "{}: {what} is {c:.2}:1, needs {min}:1", t.name);
    }

    #[test]
    fn terminal_contrast() {
        for t in [&DARK, &LIGHT] {
            let bg = t.background;
            at_least(t, "foreground", t.foreground, bg, 7.0);
            // The pair on the background's side is exempt: black and bright
            // black on a dark background, white and bright white on a light
            // one. Dark bright black still carries comments and parameters.
            // Output is drawn on the background and on a block's card.
            let exempt = if t.dark { [0, 8] } else { [7, 15] };
            for (under, name) in [(bg, "background"), (t.block, "block")] {
                for (i, &c) in t.ansi.iter().enumerate() {
                    if t.dark && i == 8 {
                        at_least(t, &format!("ansi 8 on {name}"), c, under, 3.0);
                    } else if !exempt.contains(&i) {
                        at_least(t, &format!("ansi {i} on {name}"), c, under, 4.5);
                    }
                }
            }
            at_least(t, "foreground on selection", t.foreground, t.selection.over(bg), 4.5);
            at_least(t, "cursor", t.cursor, bg, 3.0);
            at_least(t, "cursor_text", t.cursor_text, t.cursor, 4.5);
            // The editor dock draws text, the selection and the cursor on
            // block_header.
            let dock = t.block_header;
            at_least(t, "foreground on block_header", t.foreground, dock, 7.0);
            at_least(t, "foreground on selection over block_header", t.foreground, t.selection.over(dock), 4.5);
            at_least(t, "cursor on block_header", t.cursor, dock, 3.0);
            // The editor's token colors (PSReadLine's defaults) on it;
            // bright black, for parameters and operators, with the same
            // exception as on the background. The suggestion is block_meta.
            for i in [2, 6, 10, 11] {
                at_least(t, &format!("ansi {i} on block_header"), t.ansi[i], dock, 4.5);
            }
            at_least(t, "ansi 8 on block_header", t.ansi[8], dock, if t.dark { 3.0 } else { 4.5 });
            at_least(t, "block_meta on block_header", t.block_meta, dock, 4.5);
            at_least(t, "block_header against background", dock, t.background, 1.05);
        }
    }

    #[test]
    fn block_card_contrast() {
        for t in [&DARK, &LIGHT] {
            // Output on the card, the prompt and the command on its header.
            at_least(t, "foreground on block", t.foreground, t.block, 7.0);
            at_least(t, "foreground on selection over block", t.foreground, t.selection.over(t.block), 4.5);
            // The header's text: the duration and the exit code.
            at_least(t, "block_meta on block_header", t.block_meta, t.block_header, 4.5);
            at_least(t, "error on block_header", t.error, t.block_header, 4.5);
            // The stripes are graphics (3:1) against the card and the header.
            for (c, name) in
                [(t.success, "success"), (t.error, "error"), (t.block_meta, "block_meta"), (t.accent, "accent")]
            {
                at_least(t, &format!("{name} stripe on block"), c, t.block, 3.0);
                at_least(t, &format!("{name} stripe on block_header"), c, t.block_header, 3.0);
            }
            // A card is a visible step from the background, and its header
            // from the card.
            at_least(t, "block against background", t.block, t.background, 1.03);
            at_least(t, "block_header against block", t.block_header, t.block, 1.03);
        }
    }

    #[test]
    fn search_contrast() {
        for t in [&DARK, &LIGHT] {
            // Matches are blended over output on the background and on a
            // block's card; the text keeps its color.
            for (under, name) in [(t.background, "background"), (t.block, "block")] {
                let (m, c) = (t.search_match.over(under), t.search_current.over(under));
                at_least(t, &format!("foreground on search_match over {name}"), t.foreground, m, 4.5);
                at_least(t, &format!("foreground on search_current over {name}"), t.foreground, c, 4.5);
                at_least(t, &format!("search_match against {name}"), m, under, 1.2);
                at_least(t, &format!("search_current against search_match over {name}"), c, m, 1.2);
            }
        }
    }

    #[test]
    fn label_contrast() {
        for t in [&DARK, &LIGHT] {
            at_least(t, "label_text on label", t.label_text, t.label, 4.5);
            // The label and its underline are graphics over output.
            for (under, name) in [(t.background, "background"), (t.block, "block"), (t.block_header, "block_header")] {
                at_least(t, &format!("label on {name}"), t.label, under, 3.0);
            }
        }
    }

    #[test]
    fn palette_contrast() {
        for t in [&DARK, &LIGHT] {
            // The panel is tab_active, the selected row tab_hover; labels in
            // tab_text with the matched chars in the accent, keys and the
            // placeholder in tab_text_inactive.
            for (bg, name) in [(t.tab_active, "tab_active"), (t.tab_hover, "tab_hover")] {
                at_least(t, &format!("tab_text on {name}"), t.tab_text, bg, 4.5);
                at_least(t, &format!("tab_text_inactive on {name}"), t.tab_text_inactive, bg, 4.5);
                at_least(t, &format!("accent on {name}"), t.accent, bg, 4.5);
            }
            // The query: its text over its selection, and the caret.
            at_least(t, "foreground on selection over tab_active", t.foreground, t.selection.over(t.tab_active), 4.5);
            at_least(t, "cursor on tab_active", t.cursor, t.tab_active, 3.0);
            // The panel's border against the dimmed panes around it.
            at_least(t, "divider against pane_dim", t.divider, t.pane_dim.over(t.background), 1.5);
        }
    }

    #[test]
    fn chrome_contrast() {
        for t in [&DARK, &LIGHT] {
            at_least(t, "tab_text on tab_active", t.tab_text, t.tab_active, 4.5);
            at_least(t, "tab_text on titlebar", t.tab_text, t.titlebar, 4.5);
            at_least(t, "tab_text on tab_hover", t.tab_text, t.tab_hover, 4.5);
            at_least(t, "tab_text on button_hover", t.tab_text, t.button_hover.over(t.titlebar), 4.5);
            at_least(t, "tab_text_inactive", t.tab_text_inactive, t.titlebar, 3.0);
            // An unfocused window's active tab, and a hovered inactive tab.
            at_least(t, "tab_text_inactive on tab_active", t.tab_text_inactive, t.tab_active, 3.0);
            at_least(t, "tab_text_inactive on tab_hover", t.tab_text_inactive, t.tab_hover, 3.0);
            // The marks of the notices, graphics on a tab of any kind.
            for (mark, name) in [(t.accent, "accent"), (t.success, "success"), (t.error, "error")] {
                for (bg, on) in [(t.titlebar, "titlebar"), (t.tab_active, "tab_active"), (t.tab_hover, "tab_hover")] {
                    at_least(t, &format!("{name} mark on {on}"), mark, bg, 3.0);
                }
            }
            at_least(t, "divider", t.divider, t.background, 1.5);
            at_least(t, "scrollbar", t.scrollbar.over(t.background), t.background, 1.5);
            // The close icon turns white on the red hover, in both themes.
            at_least(t, "close icon", Rgba::hex(0xffffff), t.close_hover, 4.5);
        }
    }
}
