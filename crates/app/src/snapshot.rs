//! Copies the damaged rows of a `Term` into a render `Frame`, resolving
//! style ids to final colors. Runs under the terminal lock, so it must stay
//! cheap and allocation-free.

use brizna_config::CursorShape as CfgCursor;
use brizna_render::{CursorShape, Frame, FrameCell, FrameCursor, cell_flags};
use brizna_term::{Attrs, Cell, Color, CursorStyle, Tables, Term};
use brizna_theme::{Rgba, Theme};

fn resolve(color: Color, default: Rgba, theme: &Theme) -> Rgba {
    match color {
        Color::Default => default,
        Color::Indexed(i) => theme.indexed(i),
        Color::Rgb(r, g, b) => Rgba::rgb(r, g, b),
    }
}

#[inline]
fn frame_cell(cell: Cell, tables: Tables<'_>, theme: &Theme) -> FrameCell {
    let st = tables.style(cell);
    let a = st.attrs;
    let mut fg = resolve(st.fg, theme.foreground, theme);
    let mut bg = resolve(st.bg, theme.background, theme);
    if a.has(Attrs::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if a.has(Attrs::DIM) {
        fg = fg.with_alpha(0x99);
    }
    let mut flags = 0;
    if a.has(Attrs::BOLD) {
        flags |= cell_flags::BOLD;
    }
    if a.has(Attrs::ITALIC) {
        flags |= cell_flags::ITALIC;
    }
    if a.has(Attrs::DOUBLE_UNDERLINE) {
        flags |= cell_flags::DOUBLE_UNDERLINE;
    } else if a.has(Attrs::ANY_UNDERLINE) {
        // Curly/dotted/dashed are drawn as single until Phase 2.
        flags |= cell_flags::UNDERLINE;
    }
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
    FrameCell { ch, fg: fg.0, bg: bg.0, flags }
}

pub fn update(frame: &mut Frame, term: &mut Term, theme: &Theme, cursor_cfg: CfgCursor, focused: bool) {
    frame.default_bg = theme.background.0;
    // A size change always comes with full damage in `Term` (resize marks
    // everything dirty), so every row gets refilled below.
    frame.resize(term.cols(), term.lines());
    let empty = frame_cell(Cell::EMPTY, term.tables(), theme);
    // Any change to the selection damages the whole view, so redrawn rows
    // are the only ones whose highlight can change.
    let selection = term.selection_view();
    term.for_each_dirty_row(|r, cells, tables| {
        let row = frame.row_mut(r);
        for (i, out) in row.iter_mut().enumerate() {
            *out = match cells.get(i) {
                Some(&c) => frame_cell(c, tables, theme),
                None => empty,
            };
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
        FrameCursor { row, col, shape, color: theme.cursor.0, text_color: theme.background.0 }
    });
}
