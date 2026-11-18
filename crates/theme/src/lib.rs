//! Theme color tokens. Colors are stored as packed RGBA
//! (`r | g << 8 | b << 16 | a << 24`), the layout the renderer consumes
//! (`R8G8B8A8_UNORM`).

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
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: &'static str,
    /// Terminal background.
    pub background: Rgba,
    pub foreground: Rgba,
    /// Raised surface (block cards, palette, active tab).
    pub surface: Rgba,
    pub border: Rgba,
    pub accent: Rgba,
    pub cursor: Rgba,
    pub selection: Rgba,
    /// Border of a block whose exit code is != 0.
    pub error: Rgba,
    /// 16 ANSI colors: 0-7 normal, 8-15 bright.
    pub ansi: [Rgba; 16],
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

/// Warp's "phenomenon" theme.
///
/// PROVISIONAL: Warp ships this theme compiled into its binary, so there is
/// no file to read the values from. These are neutral dark approximations;
/// Phase 2 replaces them with values sampled from Warp screenshots.
pub const PHENOMENON: Theme = Theme {
    name: "phenomenon",
    background: Rgba::hex(0x121214),
    foreground: Rgba::hex(0xe6e6e6),
    surface: Rgba::hex(0x1c1c20),
    border: Rgba::hex(0x2c2c32),
    accent: Rgba::hex(0x7aa2f7),
    cursor: Rgba::hex(0xe6e6e6),
    selection: Rgba::new(0x7a, 0xa2, 0xf7, 0x55),
    error: Rgba::hex(0xf7768e),
    ansi: [
        Rgba::hex(0x1c1c20), // black
        Rgba::hex(0xf7768e), // red
        Rgba::hex(0x9ece6a), // green
        Rgba::hex(0xe0af68), // yellow
        Rgba::hex(0x7aa2f7), // blue
        Rgba::hex(0xbb9af7), // magenta
        Rgba::hex(0x7dcfff), // cyan
        Rgba::hex(0xc0c0c8), // white
        Rgba::hex(0x5a5a66), // bright black
        Rgba::hex(0xff8fa3), // bright red
        Rgba::hex(0xb5e88a), // bright green
        Rgba::hex(0xf2c98a), // bright yellow
        Rgba::hex(0x9ab8ff), // bright blue
        Rgba::hex(0xcfb3ff), // bright magenta
        Rgba::hex(0xa4e0ff), // bright cyan
        Rgba::hex(0xf5f5f5), // bright white
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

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
        let t = &PHENOMENON;
        assert_eq!(t.indexed(16), Rgba::rgb(0, 0, 0));
        assert_eq!(t.indexed(231), Rgba::rgb(255, 255, 255));
        assert_eq!(t.indexed(196), Rgba::rgb(255, 0, 0));
        assert_eq!(t.indexed(232), Rgba::rgb(8, 8, 8));
        assert_eq!(t.indexed(255), Rgba::rgb(238, 238, 238));
    }
}
