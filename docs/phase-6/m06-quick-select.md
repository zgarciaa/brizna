# Phase 6, milestone 6 — Quick select

[Phase 6](README.md) · Proposed 2026-12-27 · For 0.3.0

## Goal

Copy a link, a path or a hash that is on screen, without the mouse. Done when:
byte-level tests cover each kind of match, wrapped and next to punctuation;
opening it on a full screen takes less than a frame; its memory comes back on
close; and it works at a prompt and inside `less`.

## Design

### Using it

`quick_select`, by default `ctrl+shift+space`, also in the palette. Every match in
the focused pane gets a label over its first characters.

- The letter copies the text and closes.
- With Shift it copies it and pastes it too
  ([decision 5](README.md#decisions)), through the same path as Ctrl+V: into the
  editor at a prompt, into the program otherwise. It never presses Enter.
- Esc, or any key that is not a label, closes it. So do a click, the wheel, a
  resize, a tab switch and the palette. The key goes nowhere else.
- With nothing to label it does not open.

Opening a link stays with Ctrl+click. Hints that open links, left out in
[Phase 4](../phase-4/README.md#scope), stay out.

### What matches

| Kind | Rule |
|---|---|
| Link | an OSC 8 link; its address is copied, not its text |
| URL | `url.rs`, as for Ctrl+click |
| Path | `C:\…`, `\\server\…`, `/…`, `~/…`, `./…`, or relative with a separator and a letter in it; with its `:line:col` if it has one. `main.rs:12` counts too: an extension and a line |
| Hash | 7 to 64 hexadecimal digits, a whole word, at least one of them 0–9: a short commit up to a SHA-256 |

Where two overlap, the first of the table wins. A path with spaces matches only
between quotes. The trailing punctuation goes as in URLs.

The matchers are written by hand in a new `crates/term/src/hints.rs`, without a
regular expression crate. They read logical lines, as `link_at` does, so a match
that wraps is one. `Term::hints` fills a list that the caller reuses.

### Labels

26 letters, the easy ones first, from the bottom of the pane up: the last output
is what one usually wants. Over 26 matches every label has two letters. The same
text twice gets the same label. A match under the editor's dock or a pinned header
gets none.

They are drawn in `over`, as the search's matches are, with colors of their own
in both themes.

### The pane stands still

While it is open, the pane keeps the frame it had and counts as not drawn, as in
[milestone 2](m02-maximize-pane.md#panes-that-are-not-drawn): its terminal goes on
parsing, and its output goes to the background tick. A label never ends up over
other text, and what is copied is what was labelled: the texts are taken when it
opens. Closing marks the pane dirty.

The state lives in a new `crates/app/src/quick.rs`, created on open and dropped on
close, like the search bar's.

## Tests

- Byte level: each row of the table, at the start and the end of a line, between
  brackets and quotes, before `,` and `:`, across a wrap, with wide characters;
  what must not match: a date such as `2026/12/27`, `deadbeef`, a word.
- Unit: labels for 0, 1, 26, 27 and 700 matches, repeated texts, two letters typed
  with a wrong second one.
- `mem-bench --scenario quick-select`, new: a full screen of paths; the time to
  open, < 0.5 MB, back on close, 0 frames of its own under a flood.
- `alloc-count`: 0 allocations per frame while it is open.
- `cargo xtask screenshot --sample quick-select`, both themes.
- By hand: `git log`, a compiler's errors, `rg` with and without colors, `less`,
  vim; paste at a prompt and in vim; a Spanish keyboard.

## Checked and assumed

- Checked in the code: the chord is free, `space` is a key it accepts, and
  `link_at` follows a line across its rows.
- Assumed: that these rules find what people want without filling the screen. The
  captures of real output decide, and the rules can be tightened. Paths are the
  ones to watch: `and/or` is one.
- Known limit: a keyboard without Latin letters cannot type a label.
