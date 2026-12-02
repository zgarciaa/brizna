//! Copies the damaged rows of a `Term` into a render `Frame`, resolving
//! style ids to final colors. Runs under the terminal lock, so it must stay
//! cheap and allocation-free.

use brizna_config::CursorShape as CfgCursor;
use brizna_render::{CursorShape, Frame, FrameCell, FrameCursor, cell_flags};
use brizna_term::{Attrs, Cell, Color, CursorStyle, SearchHit, Tables, Term};
use brizna_theme::{Rgba, Theme};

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
    // Grapheme clusters draw their base char until complex shaping lands.
    let ch = if a.has(Attrs::HIDDEN) { 0 } else { tables.base(cell) };
    FrameCell { ch, fg: fg.0, bg: bg.0, ul: ul.0, flags }
}

/// Copies the damaged rows into `frame`, with the search matches in view
/// (copied into `hits`, reused) and the selection blended over them.
pub fn update(frame: &mut Frame, term: &mut Term, theme: &Theme, cursor_cfg: CfgCursor, focused: bool, hits: &mut Vec<SearchHit>) {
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
        let r = row(
            b"\x1b[4ma\x1b[58;5;1mb\x1b[58;2;1;2;3mc\x1b[59md\
              \x1b[0;4;7;58;5;2me\x1b[0;4;7mf\x1b[0;2;4;58;5;3mg",
        );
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
}
