//! Quick select: a label over every link, path and hash of a pane
//! (`Term::hints`); its letters copy the text, and with Shift paste it too.
//!
//! The frame that opens it collects the texts under the same lock as the
//! rows it draws, then writes the labels into the pane's `Frame`, which from
//! there on stands still: the pane counts as not drawn (`WindowState::drawn`)
//! until it closes. So a label is never over other text, and frames allocate
//! nothing. Closing drops all of it.

use crate::dock::Dock;
use crate::links;
use crate::tabs::{Pane, PaneId};
use brizna_render::{CellMetrics, Frame, FrameCell, Scene, cell_flags};
use brizna_term::{Hints, Term};
use brizna_theme::Theme;
use std::collections::HashMap;
use std::time::Instant;

/// The labels' letters, the easy ones first (WezTerm's order).
const LETTERS: &[u8; 26] = b"asdfqwerzxcvjklmiuopghtybn";

/// A label's letters; the second is 0 when it has one.
type Keys = [u8; 2];

/// The labels for `n` texts, in order: one letter each, or two when 26 are
/// not enough. The texts past the last pair get none.
fn keys(i: usize, n: usize) -> Option<Keys> {
    const N: usize = LETTERS.len();
    if n <= N {
        return LETTERS.get(i).map(|&a| [a, 0]);
    }
    Some([*LETTERS.get(i / N)?, LETTERS[i % N]])
}

/// Whether the last frame showed grid row `row`: not under the editor's dock,
/// a row it hides or a pinned header.
fn in_view(dock: &Dock, sticky: Option<u64>, row: usize) -> bool {
    !dock.hides(row) && !(row == 0 && sticky.is_some())
}

/// A label on one match.
struct Label {
    /// Index in `Hints::list`.
    hint: usize,
    keys: Keys,
    row: usize,
    col: usize,
    /// The frame's cells under it.
    under: [FrameCell; 2],
}

impl Label {
    fn len(&self) -> usize {
        1 + usize::from(self.keys[1] != 0)
    }

    fn shows(&self, typed: Option<u8>) -> bool {
        typed.is_none_or(|t| t == self.keys[0])
    }
}

/// What a letter did.
#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    /// It ends a label: this is its text.
    Chosen(String),
    /// It starts labels of two letters: only those show now.
    Started,
    /// No label has it.
    Nothing,
}

/// The quick select of one pane.
pub struct QuickSelect {
    pub pane: PaneId,
    hints: Hints,
    labels: Vec<Label>,
    /// The first letter of a label of two, once typed.
    typed: Option<u8>,
    /// The pane's frame has the labels and stands still.
    open: bool,
    /// When it was asked for.
    pub since: Instant,
}

impl QuickSelect {
    /// Asked for in `pane`: its next frame opens it (`freeze`).
    pub fn new(pane: PaneId) -> Self {
        let (hints, labels) = (Hints::default(), Vec::new());
        Self { pane, hints, labels, typed: None, open: false, since: Instant::now() }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn len(&self) -> usize {
        self.labels.len()
    }

    pub fn heap_bytes(&self) -> usize {
        self.hints.heap_bytes() + self.labels.capacity() * size_of::<Label>()
    }

    /// Labels what `term` has in the rows just copied into `frame`, under the
    /// same lock. `false` with nothing to label.
    pub fn freeze(
        &mut self,
        term: &mut Term,
        frame: &mut Frame,
        dock: &Dock,
        sticky: Option<u64>,
        theme: &Theme,
    ) -> bool {
        term.hints(&mut self.hints);
        self.hints.shrink();
        self.label(frame, |row| in_view(dock, sticky, row));
        self.write(frame, theme);
        self.open = !self.labels.is_empty();
        self.open
    }

    /// Gives a label to each match with a row that `shown` has, from the
    /// bottom up: the last output is what one usually wants.
    fn label(&mut self, frame: &Frame, shown: impl Fn(usize) -> bool) {
        let h = &self.hints;
        let first = |i: usize| h.spans(&h.list[i]).iter().find(|s| s.row < frame.rows && shown(s.row));
        let mut places: Vec<(usize, usize, usize)> =
            (0..h.list.len()).filter_map(|i| first(i).map(|s| (s.row, s.cols.start, i))).collect();
        places.sort_unstable_by_key(|&(row, col, _)| (std::cmp::Reverse(row), col));
        // The same text twice is one label.
        let mut texts = HashMap::with_capacity(places.len());
        for &(.., i) in &places {
            let next = texts.len();
            texts.entry(h.text(&h.list[i])).or_insert(next);
        }
        self.labels = places
            .iter()
            .filter_map(|&(row, col, hint)| {
                let keys = keys(texts[h.text(&h.list[hint])], texts.len())?;
                let mut l = Label { hint, keys, row, col, under: Default::default() };
                // Whole at the right edge too.
                l.col = col.min(frame.cols.saturating_sub(l.len()));
                Some(l)
            })
            .collect();
    }

    /// Writes the labels that show into `frame`, keeping what they cover.
    fn write(&mut self, frame: &mut Frame, theme: &Theme) {
        let typed = self.typed;
        for l in self.labels.iter_mut().filter(|l| l.shows(typed)) {
            let n = l.len();
            for (k, c) in frame.row_mut(l.row).iter_mut().skip(l.col).take(n).enumerate() {
                l.under[k] = *c;
                let (fg, bg) = (theme.label_text.0, theme.label.0);
                *c = FrameCell { ch: l.keys[k].into(), fg, bg, ul: fg, flags: cell_flags::BOLD };
            }
        }
    }

    /// Takes them away again, the last first: two may share a cell.
    fn erase(&mut self, frame: &mut Frame) {
        let typed = self.typed;
        for l in self.labels.iter().rev().filter(|l| l.shows(typed)) {
            let n = l.len();
            for (k, c) in frame.row_mut(l.row).iter_mut().skip(l.col).take(n).enumerate() {
                *c = l.under[k];
            }
        }
    }

    /// The letter `c` (either case), typed over `frame`.
    pub fn letter(&mut self, c: u8, frame: &mut Frame, theme: &Theme) -> Typed {
        let c = c.to_ascii_lowercase();
        let want = match self.typed {
            Some(first) => [first, c],
            None => [c, 0],
        };
        if let Some(l) = self.labels.iter().find(|l| l.keys == want) {
            return Typed::Chosen(self.hints.text(&self.hints.list[l.hint]).to_owned());
        }
        if self.typed.is_some() || !self.labels.iter().any(|l| l.keys[0] == c) {
            return Typed::Nothing;
        }
        self.erase(frame);
        self.typed = Some(c);
        self.write(frame, theme);
        Typed::Started
    }

    /// Underlines what each label that shows copies, in `pane`.
    pub fn underline(&self, scene: &mut Scene, pane: &Pane, cell: CellMetrics, theme: &Theme) {
        for l in self.labels.iter().filter(|l| l.shows(self.typed)) {
            let spans = self.hints.spans(&self.hints.list[l.hint]).iter();
            let spans = spans.filter(|s| in_view(&pane.dock, pane.sticky, s.row));
            links::underline(scene, spans, &pane.frame, cell, theme.label.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot;
    use brizna_config::CursorShape;
    use brizna_theme::DARK;

    /// Quick select over a terminal of `cols`×`rows` that printed `text`.
    fn quick(cols: usize, rows: usize, text: &str) -> (QuickSelect, Frame, bool) {
        let mut term = Term::new(cols, rows, 100);
        term.advance(text.as_bytes());
        let mut frame = Frame::default();
        snapshot::update(&mut frame, &mut term, &DARK, CursorShape::Bar, true, &mut Vec::new());
        let mut q = QuickSelect::new(PaneId(1));
        let open = q.freeze(&mut term, &mut frame, &Dock::default(), None, &DARK);
        (q, frame, open)
    }

    fn row(frame: &mut Frame, r: usize) -> String {
        let text: String = frame.row_mut(r).iter().map(|c| char::from_u32(c.ch.max(0x20)).unwrap()).collect();
        text.trim_end().to_owned()
    }

    fn chosen(s: &str) -> Typed {
        Typed::Chosen(s.into())
    }

    #[test]
    fn how_many_letters() {
        assert_eq!(keys(0, 1), Some([b'a', 0]));
        assert_eq!(keys(25, 26), Some([b'n', 0]));
        assert_eq!((keys(0, 27), keys(26, 27)), (Some(*b"aa"), Some(*b"sa")));
        assert_eq!((keys(675, 700), keys(676, 700)), (Some(*b"nn"), None));
        let mut all: Vec<_> = (0..676).map(|i| keys(i, 676).unwrap()).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 676);
    }

    #[test]
    fn labels_from_the_bottom_up() {
        let (mut q, mut f, open) = quick(30, 3, "src/a.rs src/b.rs\r\n\r\nsrc/c.rs");
        assert!(open && q.is_open());
        assert_eq!((row(&mut f, 0), row(&mut f, 2)), ("src/a.rs drc/b.rs".into(), "arc/c.rs".into()));
        assert_eq!(q.letter(b'a', &mut f, &DARK), chosen("src/c.rs"));
        assert_eq!(q.letter(b'S', &mut f, &DARK), chosen("src/a.rs"));
        assert_eq!(q.letter(b'd', &mut f, &DARK), chosen("src/b.rs"));
        assert_eq!(q.letter(b'f', &mut f, &DARK), Typed::Nothing);
    }

    #[test]
    fn nothing_to_label() {
        let (q, _, open) = quick(30, 3, "no paths here");
        assert!(!open && !q.is_open() && q.len() == 0);
    }

    #[test]
    fn the_same_text_has_the_same_label() {
        let (mut q, mut f, _) = quick(30, 3, "src/a.rs src/b.rs src/a.rs");
        assert_eq!(row(&mut f, 0), "arc/a.rs src/b.rs arc/a.rs");
        assert_eq!(q.letter(b'a', &mut f, &DARK), chosen("src/a.rs"));
    }

    #[test]
    fn two_letters_past_26() {
        let text: Vec<String> = (0..27).map(|i| format!("d/f{i}")).collect();
        let (mut q, mut f, _) = quick(20, 30, &text.join("\r\n"));
        // The last row is the first label.
        assert_eq!((row(&mut f, 26), row(&mut f, 0)), ("aaf26".into(), "saf0".into()));
        assert_eq!(q.letter(b's', &mut f, &DARK), Typed::Started);
        // Only the labels it starts stay.
        assert_eq!((row(&mut f, 26), row(&mut f, 0)), ("d/f26".into(), "saf0".into()));
        // A wrong second letter is no label.
        assert_eq!(q.letter(b's', &mut f, &DARK), Typed::Nothing);
        assert_eq!(q.letter(b'a', &mut f, &DARK), chosen("d/f0"));
    }

    #[test]
    fn labels_past_the_last_pair() {
        let text: Vec<String> = (0..700).map(|i| format!("d/f{i}")).collect();
        let (q, ..) = quick(10, 700, &text.join("\r\n"));
        assert_eq!(q.len(), 676);
    }

    #[test]
    fn a_label_fits_at_the_right_edge_and_over_another() {
        // One-cell links side by side, then many paths for two letters.
        let mut text = String::from("12345678\x1b]8;;http://a\x1b\\x\x1b]8;;http://b\x1b\\y\x1b]8;;\x1b\\\r\n");
        text.extend((0..26).map(|i| format!("d/f{i}\r\n")));
        let (mut q, mut f, _) = quick(10, 28, &text);
        assert_eq!(q.len(), 28);
        assert_eq!(f.row_mut(0).len(), 10);
        q.erase(&mut f);
        assert_eq!(row(&mut f, 0), "12345678xy");
    }

    #[test]
    fn rows_out_of_view_have_no_label() {
        let (mut q, f, _) = quick(20, 3, "src/a.rs\r\nsrc/b.rs");
        q.label(&f, |row| row != 1);
        assert_eq!(q.labels.iter().map(|l| l.row).collect::<Vec<_>>(), [0]);
        // A match whose first row is hidden has it on the next one.
        let (mut q, f, _) = quick(8, 3, "src/abcdef.rs");
        q.label(&f, |row| row != 0);
        assert_eq!(q.labels.iter().map(|l| (l.row, l.col)).collect::<Vec<_>>(), [(1, 0)]);
    }
}
