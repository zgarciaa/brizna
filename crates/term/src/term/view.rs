//! Which absolute line each view row shows.
//!
//! Without a shift the view is a window of `rows` consecutive lines that
//! ends at the screen's last row, moved up by the display offset. A view
//! anchored at the bottom (`Term::anchor_view`) draws the screen's empty
//! bottom rows above its first row instead: the lines a shell wrote sit
//! just above the pane's bottom (the editor's dock) and new ones push them
//! up, the way a chat stacks messages. The view then reads, top to bottom,
//! `[scrollback][shift blank rows][screen rows]`, which is as long as
//! without a shift, so scrolling and its range do not change; the blank
//! rows show no line. A cleared screen (`clear`, Ctrl+L) stays blank above
//! the prompt instead of showing older scrollback there.

use super::State;
use crate::cell::trimmed_len;

/// The map from view rows to absolute lines, for the current view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewMap {
    /// The absolute line of the screen's first row.
    pub screen: u64,
    /// Rows scrolled back into the scrollback.
    pub offset: usize,
    /// Blank rows between the scrollback and the screen.
    pub shift: usize,
    pub rows: usize,
}

impl ViewMap {
    /// The view row of absolute line `line`, negative above the view and
    /// `rows` or more below it.
    pub fn row(&self, line: u64) -> i64 {
        if line >= self.screen {
            (line - self.screen) as i64 + (self.offset + self.shift) as i64
        } else {
            self.offset as i64 - (self.screen - line) as i64
        }
    }

    /// The view row of `line` if it is in view.
    pub fn row_in(&self, line: u64) -> Option<usize> {
        (self.first()..self.end()).contains(&line).then(|| self.row(line) as usize)
    }

    /// The absolute line shown at view row `row`, `None` on a blank row.
    pub fn line(&self, row: usize) -> Option<u64> {
        let k = row as i64 - self.offset as i64;
        if k < 0 {
            Some(self.screen - k.unsigned_abs())
        } else if (k as usize) < self.shift {
            None
        } else {
            Some(self.screen + (k as usize - self.shift) as u64)
        }
    }

    /// The first line in view (at row 0 when scrolled back, below the
    /// blank rows when not).
    pub fn first(&self) -> u64 {
        self.screen - self.offset as u64
    }

    /// The line after the last one in view.
    pub fn end(&self) -> u64 {
        if self.offset >= self.rows {
            self.first() + self.rows as u64
        } else if self.offset + self.shift >= self.rows {
            self.screen
        } else {
            self.screen + (self.rows - self.offset - self.shift) as u64
        }
    }
}

impl State {
    /// The current view's map.
    pub(super) fn view_map(&self) -> ViewMap {
        let shift = if self.alt { 0 } else { self.view_shift.min(self.lines - 1) };
        ViewMap { screen: self.top_line, offset: self.view_offset(), shift, rows: self.lines }
    }

    /// The blank rows a bottom-anchored view puts above the screen: the
    /// screen's rows below its last used one (the cursor's or the last
    /// with text, whichever is lower), less `reserve` rows kept free at
    /// the bottom.
    fn bottom_shift(&self, reserve: usize) -> usize {
        let scr = &self.screens[0];
        let mut last = self.cursor.row;
        for r in (self.cursor.row + 1..self.lines).rev() {
            if trimmed_len(&scr.rows[r].cells) > 0 {
                last = r;
                break;
            }
        }
        (self.lines - 1).saturating_sub(reserve).saturating_sub(last)
    }
}

impl super::Term {
    /// The map from view rows to absolute lines.
    pub fn view(&self) -> ViewMap {
        self.s.view_map()
    }

    /// The absolute line of the cursor's row (of the current screen).
    pub fn cursor_line(&self) -> u64 {
        self.s.top_line + self.s.cursor.row as u64
    }

    /// Anchors the primary screen's lines at the bottom of the view
    /// (`Some`, with `reserve` rows kept free below them) or at its top
    /// (`None`, as a terminal does). Called before each frame, it follows
    /// the screen's content: the view shows what the last call computed,
    /// and a change damages all rows. The shift is 0 once the screen is
    /// full and on the alternate screen.
    pub fn anchor_view(&mut self, reserve: Option<usize>) {
        let s = &mut self.s;
        let shift = match reserve {
            Some(r) if !s.alt => s.bottom_shift(r),
            _ => 0,
        };
        if shift != s.view_shift {
            s.view_shift = shift;
            s.full_damage = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::term::{LinkHit, SearchHit, SelectionKind, Side, Term};
    use std::time::Duration;

    /// Every view row's text, top to bottom (a full redraw).
    fn rows(t: &mut Term) -> Vec<String> {
        t.mark_all_dirty();
        let mut out = vec![String::new(); t.lines()];
        t.for_each_dirty_row(|r, cells, _| {
            let text: String = cells.iter().map(|c| if c.ch() == '\0' { ' ' } else { c.ch() }).collect();
            out[r] = text.trim_end().to_string();
        });
        out
    }

    #[test]
    fn a_bottom_anchored_view_stacks_lines_above_the_bottom() {
        let mut t = Term::new(10, 6, 100);
        t.advance(b"a\r\nb\r\n$ ");
        t.anchor_view(Some(0));
        // The cursor's row is the last one; the empty rows went above.
        assert_eq!(rows(&mut t), ["", "", "", "a", "b", "$"]);
        assert_eq!(t.cursor(), Some((5, 2)));
        assert_eq!((t.view_row(0), t.view_row(2), t.view_row(3)), (Some(3), Some(5), None));
        // A new line pushes them up, damaging every row.
        t.clear_damage();
        t.advance(b"c\r\n$ ");
        t.anchor_view(Some(0));
        let mut dirty = 0;
        t.for_each_dirty_row(|_, _, _| dirty += 1);
        assert_eq!(dirty, 6);
        assert_eq!(rows(&mut t), ["", "", "a", "b", "$ c", "$"]);
        // Once the screen is full nothing moves: as top-anchored.
        t.advance(b"1\r\n2\r\n3\r\n4\r\n$ ");
        t.anchor_view(Some(0));
        assert_eq!(t.view().shift, 0);
        assert_eq!(t.cursor(), Some((5, 2)));
        // Back to the top.
        t.advance(b"\x1b[2J\x1b[Hx");
        t.anchor_view(Some(0));
        assert_eq!(t.view().shift, 5);
        t.anchor_view(None);
        assert_eq!((t.view().shift, t.cursor()), (0, Some((0, 1))));
    }

    #[test]
    fn text_below_the_cursor_and_the_reserve_stay_in_view() {
        let mut t = Term::new(10, 6, 0);
        // A list written below the line, the cursor back up on it.
        t.advance(b"$ ls\r\none\r\ntwo\x1b[1;5H");
        t.anchor_view(Some(0));
        assert_eq!(rows(&mut t), ["", "", "", "$ ls", "one", "two"]);
        assert_eq!(t.cursor(), Some((3, 4)));
        // Two rows kept free below (a taller dock).
        t.anchor_view(Some(2));
        assert_eq!(rows(&mut t), ["", "$ ls", "one", "two", "", ""]);
        // A reserve larger than the room left: no shift.
        t.anchor_view(Some(9));
        assert_eq!(t.view().shift, 0);
    }

    #[test]
    fn a_cleared_screen_stays_blank_above_and_the_scrollback_beyond() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        assert_eq!(t.scrollback_len(), 2);
        // Ctrl+L: the screen is erased, the scrollback kept.
        t.advance(b"\x1b[H\x1b[2J$ ");
        t.anchor_view(Some(0));
        assert_eq!(rows(&mut t), ["", "", "", "$"]);
        let v = t.view();
        assert_eq!((v.first(), v.end(), v.line(0), v.line(3)), (2, 3, None, Some(2)));
        // Scrolling back shows the scrollback above the blank rows; the
        // range is the same as without the shift.
        t.scroll_display(1);
        assert_eq!(rows(&mut t), ["2", "", "", ""]);
        assert_eq!((t.cursor(), t.view_row(1), t.view_row(2)), (None, Some(0), None));
        t.scroll_display(10);
        assert_eq!(t.display_offset(), 2);
        assert_eq!(rows(&mut t), ["1", "2", "", ""]);
        let v = t.view();
        assert_eq!((v.first(), v.end(), v.row(2), v.row_in(2)), (0, 2, 5, None));
        // Rows and lines map back and forth.
        t.scroll_display(-1);
        let v = t.view();
        for row in 0..4 {
            if let Some(line) = v.line(row) {
                assert_eq!(v.row_in(line), Some(row));
            }
        }
        assert_eq!(v.line(1), None);
    }

    #[test]
    fn the_alternate_screen_is_never_shifted() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"$ vim");
        t.anchor_view(Some(0));
        assert_eq!(t.view().shift, 3);
        t.advance(b"\x1b[?1049h\x1b[Hfull");
        assert_eq!((t.view().shift, t.cursor()), (0, Some((0, 4))));
        t.anchor_view(Some(0));
        assert_eq!(rows(&mut t), ["full", "", "", ""]);
        t.advance(b"\x1b[?1049l");
        t.anchor_view(Some(0));
        assert_eq!(rows(&mut t), ["", "", "", "$ vim"]);
    }

    #[test]
    fn a_resize_waits_for_the_next_anchor() {
        let mut t = Term::new(10, 4, 100);
        t.advance(b"$ ");
        t.anchor_view(Some(0));
        t.resize(10, 6);
        assert_eq!(t.view().shift, 0);
        t.anchor_view(Some(0));
        assert_eq!((t.view().shift, t.cursor()), (5, Some((5, 2))));
    }

    #[test]
    fn selection_search_and_links_use_the_shifted_rows() {
        let mut t = Term::new(30, 6, 100);
        t.advance(b"see http://x.io now\r\n$ ");
        t.anchor_view(Some(0));
        // Row 4 shows line 0.
        t.start_selection(4, 0, Side::Left, SelectionKind::Line);
        assert_eq!(t.selection_text().as_deref(), Some("see http://x.io now"));
        let sel = t.selection_view().unwrap();
        assert_eq!((sel.cols(3), sel.cols(4).is_some(), sel.cols(5)), (None, true, None));
        // From a blank row: the screen's first row.
        t.start_selection(1, 7, Side::Left, SelectionKind::Simple);
        t.extend_selection(4, 2, Side::Right);
        assert_eq!(t.selection_text().as_deref(), Some("see"));
        t.clear_selection();
        let mut hit = LinkHit::default();
        assert!(t.link_at(4, 6, &mut hit));
        assert_eq!((hit.uri.as_str(), hit.spans[0].row), ("http://x.io", 4));
        assert!(!t.link_at(0, 6, &mut hit));
        t.search_start("now", false);
        while t.search_pending() {
            t.search_step(Duration::from_millis(100));
        }
        let mut hits = Vec::new();
        t.search_hits(&mut hits);
        assert_eq!(hits, [SearchHit { row: 4, start: 16, end: 19, current: true }]);
    }
}
