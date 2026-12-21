//! Copies the damaged rows of a `Term` into a render `Frame`, resolving
//! style ids to final colors. Runs under the terminal lock, so it must stay
//! cheap and allocation-free.

use brizna_config::CursorShape as CfgCursor;
use brizna_render::{CursorShape, Frame, FrameCell, FrameCursor, cell_flags, emoji};
use brizna_term::{Attrs, Cell, Color, CursorStyle, SearchHit, Tables, Term};
use brizna_theme::{MIN_CONTRAST, Rgba, Theme, readable};
use std::cell::Cell as StdCell;

/// Chars drawn as shapes, whose color is part of the drawing (box drawing,
/// blocks, braille, sextants, Powerline and Nerd Font icons in the Private
/// Use Area): `readable` leaves them as the app set them, so a Powerline
/// arrow keeps the color of the segment it closes.
fn is_graphic(ch: u32) -> bool {
    matches!(ch, 0x2500..=0x259f | 0x2800..=0x28ff | 0xe000..=0xf8ff | 0x1fb00..=0x1fbff | 0xf0000..)
}

/// Answers of `readable` kept at once (a power of two).
const READABLE_SLOTS: usize = 256;

/// The last `readable` answers, `(fg, bg, result)` in the slot their colors
/// hash to: a screen where every cell has its own colors would otherwise
/// search each one's contrast on each frame, under the terminal lock.
struct Readable {
    /// The theme's background and foreground the answers are for.
    theme: StdCell<(u32, u32)>,
    slots: [StdCell<(u32, u32, u32)>; READABLE_SLOTS],
}

thread_local! {
    static READABLE: Readable = const {
        Readable { theme: StdCell::new((0, 0)), slots: [const { StdCell::new((0, 0, 0)) }; READABLE_SLOTS] }
    };
}

/// `fg` made readable on `bg` (`brizna_theme::readable`), remembered.
fn readable_fg(fg: Rgba, bg: Rgba, theme: &Theme) -> Rgba {
    READABLE.with(|memo| {
        let colors = (theme.background.0, theme.foreground.0);
        if memo.theme.replace(colors) != colors {
            memo.slots.iter().for_each(|s| s.set((0, 0, 0)));
        }
        let hash = (fg.0 ^ bg.0.rotate_left(13)).wrapping_mul(0x9e37_79b1);
        let slot = &memo.slots[hash as usize >> (32 - READABLE_SLOTS.ilog2())];
        let (f, b, r) = slot.get();
        if (f, b) == (fg.0, bg.0) && r != 0 {
            return Rgba(r);
        }
        let out = readable(fg, bg, theme.background, theme.foreground, MIN_CONTRAST);
        slot.set((fg.0, bg.0, out.0));
        out
    })
}

fn resolve(color: Color, default: Rgba, theme: &Theme) -> Rgba {
    match color {
        Color::Default => default,
        Color::Indexed(i) => theme.indexed(i),
        Color::Rgb(r, g, b) => Rgba::rgb(r, g, b),
    }
}

#[inline]
pub(crate) fn frame_cell(cell: Cell, tables: Tables<'_>, theme: &Theme, reverse_screen: bool) -> FrameCell {
    let st = tables.style(cell);
    let a = st.attrs;
    let mut fg = resolve(st.fg, theme.foreground, theme);
    let mut bg = resolve(st.bg, theme.background, theme);
    // DECSCNM inverts every cell, so SGR 7 cells come out normal (xterm and
    // Windows Terminal both XOR the two).
    if a.has(Attrs::INVERSE) != reverse_screen {
        std::mem::swap(&mut fg, &mut bg);
    }
    // Text on a background the app chose stays readable (`ls`'s blue on
    // green); text on the terminal's own background is left as set, dim
    // hints included, and so are hidden text (fg = bg) and drawings.
    let ch = if a.has(Attrs::HIDDEN) { 0 } else { tables.base(cell) };
    if bg != theme.background && fg != bg && ch > 0x20 && !is_graphic(ch) {
        fg = readable_fg(fg, bg, theme);
    }
    // An explicit underline color (SGR 58) is not swapped by SGR 7 or
    // DECSCNM; the default one is the final foreground.
    let mut ul = match st.underline_color {
        Color::Default => fg,
        c => resolve(c, theme.foreground, theme),
    };
    if a.has(Attrs::DIM) {
        fg = fg.with_alpha(0x99);
        ul = ul.with_alpha(0x99);
    }
    let mut flags = 0;
    if a.has(Attrs::BOLD) {
        flags |= cell_flags::BOLD;
    }
    if a.has(Attrs::ITALIC) {
        flags |= cell_flags::ITALIC;
    }
    // `Term` keeps at most one underline style set.
    flags |= if a.has(Attrs::DOUBLE_UNDERLINE) {
        cell_flags::DOUBLE_UNDERLINE
    } else if a.has(Attrs::CURLY_UNDERLINE) {
        cell_flags::CURLY
    } else if a.has(Attrs::DOTTED_UNDERLINE) {
        cell_flags::DOTTED
    } else if a.has(Attrs::DASHED_UNDERLINE) {
        cell_flags::DASHED
    } else if a.has(Attrs::UNDERLINE) {
        cell_flags::UNDERLINE
    } else {
        0
    };
    if a.has(Attrs::STRIKE) {
        flags |= cell_flags::STRIKE;
    }
    if cell.is_wide() {
        flags |= cell_flags::WIDE;
    }
    if cell.is_spacer() {
        flags |= cell_flags::SPACER;
    }
    // Grapheme clusters draw their base char until complex shaping lands
    // (`ch` above), in the presentation a variation selector asks for.
    if cell.is_grapheme() {
        flags |= emoji::vs_flags(tables.cluster(cell));
    }
    FrameCell { ch, fg: fg.0, bg: bg.0, ul: ul.0, flags }
}

/// Copies the damaged rows into `frame`, with the search matches in view
/// (copied into `hits`, reused) and the selection blended over them.
pub fn update(
    frame: &mut Frame,
    term: &mut Term,
    theme: &Theme,
    cursor_cfg: CfgCursor,
    focused: bool,
    hits: &mut Vec<SearchHit>,
) {
    // Toggling DECSCNM damages the whole view in `Term`, so every row is
    // refilled below with the new colors.
    let reverse = term.modes().reverse_screen;
    frame.default_bg = if reverse { theme.foreground.0 } else { theme.background.0 };
    // A size change always comes with full damage in `Term` (resize marks
    // everything dirty), so every row gets refilled below.
    frame.resize(term.cols(), term.lines());
    let empty = frame_cell(Cell::EMPTY, term.tables(), theme, reverse);
    // Any change to the selection damages the whole view, so redrawn rows
    // are the only ones whose highlight can change.
    let selection = term.selection_view();
    // So does any change to the search's matches.
    term.search_hits(hits);
    let hits = &*hits;
    term.for_each_dirty_row(|r, cells, tables| {
        let row = frame.row_mut(r);
        for (i, out) in row.iter_mut().enumerate() {
            *out = match cells.get(i) {
                Some(&c) => frame_cell(c, tables, theme, reverse),
                None => empty,
            };
        }
        let first = hits.partition_point(|h| h.row < r);
        for h in hits[first..].iter().take_while(|h| h.row == r) {
            let color = if h.current { theme.search_current } else { theme.search_match };
            for c in row.iter_mut().take(h.end).skip(h.start) {
                c.bg = color.over(Rgba(c.bg)).0;
            }
        }
        if let Some((a, b)) = selection.and_then(|s| s.cols(r)) {
            for c in row.iter_mut().take(b + 1).skip(a) {
                c.bg = theme.selection.over(Rgba(c.bg)).0;
            }
        }
    });

    frame.cursor = term.cursor().map(|(row, col)| {
        let shape = if !focused {
            CursorShape::HollowBlock
        } else {
            match term.cursor_style() {
                CursorStyle::Block => CursorShape::Block,
                CursorStyle::Underline => CursorShape::Underline,
                CursorStyle::Bar => CursorShape::Bar,
                CursorStyle::Default => match cursor_cfg {
                    CfgCursor::Bar => CursorShape::Bar,
                    CfgCursor::Block => CursorShape::Block,
                    CfgCursor::Underline => CursorShape::Underline,
                },
            }
        };
        // On a reversed screen the cursor takes the background color, so it
        // stays visible over the light screen.
        let (color, text_color) =
            if reverse { (theme.background, theme.foreground) } else { (theme.cursor, theme.cursor_text) };
        FrameCursor { row, col, shape, color: color.0, text_color: text_color.0 }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use brizna_theme::DARK;

    /// The first row of a frame after feeding `bytes` to a fresh `Term`.
    fn row(bytes: &[u8]) -> Vec<FrameCell> {
        let mut term = Term::new(20, 2, 0);
        term.advance(bytes);
        let mut frame = Frame::default();
        update(&mut frame, &mut term, &DARK, CfgCursor::Bar, true, &mut Vec::new());
        frame.row_mut(0).to_vec()
    }

    #[test]
    fn text_on_an_app_background_stays_readable() {
        use brizna_theme::contrast;
        let green = DARK.indexed(2);
        // `ls`'s other-writable directory: blue on green.
        let r = row(b"\x1b[34;42mapi\x1b[0m");
        let fg = Rgba(r[0].fg);
        assert_eq!(r[0].bg, green.0);
        assert!(contrast(fg, green) >= MIN_CONTRAST, "{fg:?}");
        // The underline follows the readable color.
        let r = row(b"\x1b[4;34;42mx");
        assert_eq!(r[0].ul, r[0].fg);
        // On the terminal's background, hidden (fg = bg) and drawings: as set.
        assert_eq!(row(b"\x1b[90mx")[0].fg, DARK.indexed(8).0);
        assert_eq!(row(b"\x1b[32;42mx")[0].fg, green.0);
        assert_eq!(
            row("\x1b[34;42m\u{e0b0}\u{2588}".as_bytes())[..2].iter().map(|c| c.fg).collect::<Vec<_>>(),
            [DARK.indexed(4).0; 2]
        );
    }

    #[test]
    fn remembered_colors_are_those_of_the_theme_in_use() {
        // Two rounds over more pairs than slots, and a theme change between.
        for theme in [&DARK, &brizna_theme::LIGHT, &DARK] {
            for i in (0..2000u32).chain(0..2000) {
                let c = |k: u32| Rgba::rgb((i * k) as u8, ((i * k) >> 3) as u8, ((i * k) >> 6) as u8);
                let (fg, bg) = (c(7), c(31));
                let want = readable(fg, bg, theme.background, theme.foreground, MIN_CONTRAST);
                assert_eq!(readable_fg(fg, bg, theme), want, "{fg:?} on {bg:?}");
            }
        }
    }

    #[test]
    fn underline_styles_set_their_flags() {
        let r = row(b"\x1b[4:3ma\x1b[4:4mb\x1b[4:5mc\x1b[4md\x1b[21me\x1b[24mf");
        let style = |c: &FrameCell| {
            c.flags
                & (cell_flags::UNDERLINE
                    | cell_flags::DOUBLE_UNDERLINE
                    | cell_flags::CURLY
                    | cell_flags::DOTTED
                    | cell_flags::DASHED)
        };
        let want = [
            cell_flags::CURLY,
            cell_flags::DOTTED,
            cell_flags::DASHED,
            cell_flags::UNDERLINE,
            cell_flags::DOUBLE_UNDERLINE,
            0,
        ];
        assert_eq!(r[..6].iter().map(style).collect::<Vec<_>>(), want);
    }

    #[test]
    fn underline_color() {
        let r = row(b"\x1b[4ma\x1b[58;5;1mb\x1b[58;2;1;2;3mc\x1b[59md\
              \x1b[0;4;7;58;5;2me\x1b[0;4;7mf\x1b[0;2;4;58;5;3mg");
        let fg = DARK.foreground.0;
        // Default: the foreground.
        assert_eq!(r[0].ul, fg);
        // SGR 58, indexed and RGB.
        assert_eq!(r[1].ul, DARK.indexed(1).0);
        assert_eq!(r[2].ul, Rgba::rgb(1, 2, 3).0);
        // SGR 59 goes back to the foreground.
        assert_eq!(r[3].ul, fg);
        // SGR 7 swaps the text colors but not an explicit underline color;
        // the default one follows the (swapped) foreground.
        assert_eq!(r[4].fg, DARK.background.0);
        assert_eq!(r[4].ul, DARK.indexed(2).0);
        assert_eq!(r[5].ul, DARK.background.0);
        // Dim lowers the underline's alpha like the text's.
        assert_eq!(r[6].ul, DARK.indexed(3).with_alpha(0x99).0);
        assert_eq!(r[6].fg, DARK.foreground.with_alpha(0x99).0);
    }

    #[test]
    fn variation_selectors_set_the_presentation() {
        // ❤ alone, ❤ U+FE0F, 😀 U+FE0E (wide: cells 2–3), é: a base char
        // and its flags.
        let r = row("\u{2764}\u{2764}\u{fe0f}😀\u{fe0e}e\u{301}".as_bytes());
        let vs = |c: &FrameCell| c.flags & (cell_flags::EMOJI_VS | cell_flags::TEXT_VS);
        assert_eq!((r[0].ch, vs(&r[0])), (0x2764, 0));
        assert_eq!((r[1].ch, vs(&r[1])), (0x2764, cell_flags::EMOJI_VS));
        assert_eq!((r[2].ch, vs(&r[2])), ('😀' as u32, cell_flags::TEXT_VS));
        assert!(r[2].flags & cell_flags::WIDE != 0 && r[3].flags & cell_flags::SPACER != 0);
        assert_eq!((r[4].ch, vs(&r[4])), ('e' as u32, 0));
    }
}
