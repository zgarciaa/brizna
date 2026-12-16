//! Which chars are drawn as color emoji: the Unicode `Emoji_Presentation`
//! property, overridden per cell by a variation selector (U+FE0F asks for
//! the emoji form, U+FE0E for the text form; `cell_flags::EMOJI_VS`,
//! `cell_flags::TEXT_VS`).

use crate::cell_flags;

/// `Emoji_Presentation` from `emoji-data.txt` of Unicode 18.0.0 (the
/// version `unicode-width` 0.2.3 follows), adjacent ranges merged: the
/// lines `<range> ; Emoji_Presentation` of
/// <https://www.unicode.org/Public/18.0.0/ucd/emoji/emoji-data.txt>.
#[rustfmt::skip]
static EMOJI_PRESENTATION: [(u32, u32); 80] = [
    (0x231a, 0x231b), (0x23e9, 0x23ec), (0x23f0, 0x23f0), (0x23f3, 0x23f3),
    (0x25fd, 0x25fe), (0x2614, 0x2615), (0x2648, 0x2653), (0x267f, 0x267f),
    (0x2693, 0x2693), (0x26a1, 0x26a1), (0x26aa, 0x26ab), (0x26bd, 0x26be),
    (0x26c4, 0x26c5), (0x26ce, 0x26ce), (0x26d4, 0x26d4), (0x26ea, 0x26ea),
    (0x26f2, 0x26f3), (0x26f5, 0x26f5), (0x26fa, 0x26fa), (0x26fd, 0x26fd),
    (0x2705, 0x2705), (0x270a, 0x270b), (0x2728, 0x2728), (0x274c, 0x274c),
    (0x274e, 0x274e), (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27b0, 0x27b0), (0x27bf, 0x27bf), (0x2b1b, 0x2b1c), (0x2b50, 0x2b50),
    (0x2b55, 0x2b55), (0x1f004, 0x1f004), (0x1f0cf, 0x1f0cf), (0x1f18e, 0x1f18e),
    (0x1f191, 0x1f19a), (0x1f1e6, 0x1f1ff), (0x1f201, 0x1f201), (0x1f21a, 0x1f21a),
    (0x1f22f, 0x1f22f), (0x1f232, 0x1f236), (0x1f238, 0x1f23a), (0x1f250, 0x1f251),
    (0x1f300, 0x1f320), (0x1f32d, 0x1f335), (0x1f337, 0x1f37c), (0x1f37e, 0x1f393),
    (0x1f3a0, 0x1f3ca), (0x1f3cf, 0x1f3d3), (0x1f3e0, 0x1f3f0), (0x1f3f4, 0x1f3f4),
    (0x1f3f8, 0x1f43e), (0x1f440, 0x1f440), (0x1f442, 0x1f4fc), (0x1f4ff, 0x1f53d),
    (0x1f54b, 0x1f54e), (0x1f550, 0x1f567), (0x1f57a, 0x1f57a), (0x1f595, 0x1f596),
    (0x1f5a4, 0x1f5a4), (0x1f5fb, 0x1f64f), (0x1f680, 0x1f6c5), (0x1f6cc, 0x1f6cc),
    (0x1f6d0, 0x1f6d2), (0x1f6d5, 0x1f6d9), (0x1f6dc, 0x1f6df), (0x1f6eb, 0x1f6ec),
    (0x1f6f4, 0x1f6fc), (0x1f7e0, 0x1f7eb), (0x1f7f0, 0x1f7f0), (0x1f90c, 0x1f93a),
    (0x1f93c, 0x1f945), (0x1f947, 0x1f9ff), (0x1fa70, 0x1fa7c), (0x1fa80, 0x1fac6),
    (0x1fac8, 0x1fac8), (0x1facc, 0x1fadd), (0x1fadf, 0x1faeb), (0x1faef, 0x1fafa),
];

/// Whether `ch` is an emoji by default (`Emoji_Presentation`).
pub fn is_emoji_presentation(ch: u32) -> bool {
    // Every range starts at U+231A or later: text never pays the search.
    if ch < EMOJI_PRESENTATION[0].0 {
        return false;
    }
    EMOJI_PRESENTATION
        .binary_search_by(|&(lo, hi)| {
            if hi < ch {
                std::cmp::Ordering::Less
            } else if lo > ch {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// The presentation flags of a grapheme cluster: `EMOJI_VS` when its base
/// char is followed by U+FE0F, `TEXT_VS` by U+FE0E, else 0. A selector
/// applies to the char just before it (UTS #51).
pub fn vs_flags(cluster: &str) -> u16 {
    let mut chars = cluster.chars();
    chars.next();
    match chars.next() {
        Some('\u{fe0f}') => cell_flags::EMOJI_VS,
        Some('\u{fe0e}') => cell_flags::TEXT_VS,
        _ => 0,
    }
}

/// Whether a cell with `ch` and `flags` asks for the emoji form: an emoji
/// by default without U+FE0E, or any char past ASCII followed by U+FE0F.
/// ASCII stays text even then: the keycap bases (`#`, `*`, digits) are
/// Hack's, and their keycaps need shaping.
pub fn wants_color(ch: u32, flags: u16) -> bool {
    if ch < 0x80 {
        return false;
    }
    if flags & cell_flags::EMOJI_VS != 0 {
        return true;
    }
    flags & cell_flags::TEXT_VS == 0 && is_emoji_presentation(ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthChar;

    #[test]
    fn ranges_are_sorted_and_apart() {
        for w in EMOJI_PRESENTATION.windows(2) {
            assert!(w[0].0 <= w[0].1, "{:x?}", w[0]);
            // Merged: never adjacent, never overlapping.
            assert!(w[0].1 + 1 < w[1].0, "{:x?} {:x?}", w[0], w[1]);
        }
    }

    #[test]
    fn default_emoji_and_text_symbols() {
        for ch in ['😀', '🚀', '✅', '⌚', '⭐', '❌', '🦀', '\u{1f1e6}'] {
            assert!(is_emoji_presentation(ch as u32), "{ch:?}");
        }
        // Text by default: they have an emoji form only with U+FE0F.
        for ch in ['❤', '⚠', '☀', '✔', '✳', '#', '1', '©', 'A', '─', 'あ', '\u{e0b0}'] {
            assert!(!is_emoji_presentation(ch as u32), "{ch:?}");
        }
    }

    #[test]
    fn the_selector_after_the_base_char_counts() {
        assert_eq!(vs_flags("\u{2764}\u{fe0f}"), cell_flags::EMOJI_VS);
        assert_eq!(vs_flags("😀\u{fe0e}"), cell_flags::TEXT_VS);
        // A ZWJ sequence with U+FE0F after its base (❤️‍🔥).
        assert_eq!(vs_flags("\u{2764}\u{fe0f}\u{200d}\u{1f525}"), cell_flags::EMOJI_VS);
        // Not right after the base: a selector of a later char.
        assert_eq!(vs_flags("👩\u{200d}\u{2764}\u{fe0f}"), 0);
        assert_eq!(vs_flags("e\u{301}"), 0);
        assert_eq!(vs_flags("a"), 0);
        assert_eq!(vs_flags(""), 0);
    }

    #[test]
    fn variation_selectors_override_the_default() {
        assert!(wants_color('😀' as u32, 0));
        assert!(!wants_color('😀' as u32, cell_flags::TEXT_VS));
        assert!(!wants_color('❤' as u32, 0));
        assert!(wants_color('❤' as u32, cell_flags::EMOJI_VS));
        // ASCII keycap bases stay Hack's.
        assert!(!wants_color('1' as u32, cell_flags::EMOJI_VS));
        assert!(!wants_color('#' as u32, cell_flags::EMOJI_VS));
    }

    #[test]
    fn default_emoji_are_wide() {
        // `brizna-term` gives them two cells (East Asian Width W), so the
        // color glyph has two cells to fill. The regional indicators are
        // the exception: one cell each (a flag is two of them), and their
        // glyph is fitted into it.
        let regional = 0x1f1e6..=0x1f1ff;
        for &(lo, hi) in &EMOJI_PRESENTATION {
            for cp in lo..=hi {
                let ch = char::from_u32(cp).unwrap();
                let cols = if regional.contains(&cp) { 1 } else { 2 };
                assert_eq!(ch.width(), Some(cols), "U+{cp:04X}");
            }
        }
    }
}
