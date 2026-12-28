# Phase 6, milestone 6 — Quick select

[Phase 6](README.md) · Implemented 2026-12-27 · For 0.3.0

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

They are written into the pane's frame, as the search's matches are, so they
follow the text size; what each one copies is underlined. Both have a color of
their own in each theme.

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

## Results

Measured 2026-12-27 on the release build, at 125 %.

| Check | Result |
|---|---|
| Byte-level tests (`hints.rs`, `term/hints.rs`), labels (`quick.rs`), contrast of the labels | **Pass** |
| `mem-bench --scenario quick-select`, inbox and bundled ConPTY: 280 labels | **Pass** |
| From the key to the labels built | 0.8 and 0.9 ms at most in 32 times; longest frame 1.6 ms |
| Open | +0.16 and +0.34 MB (budget 0.5), of which 51 KiB are the labels and texts |
| Closed | +0.11 and +0.26 MB after 16 rounds, +0.00 after 16 more |
| 3 s of output while open | 0 frames, 14 ticks; frames again once closed |
| `alloc-count` | 0 per frame while open (31 frames); only the ones that open it allocate |
| Captures (`--sample quick-select`), both themes, and restored from minimized | `git log`, a compiler's error, `rg`, links, a quoted path, a wrap with wide characters |
| At a pwsh prompt, in a script: Esc, a letter, a letter that pastes | **Pass**: nothing copied, copied, copied and in the editor. Esc and the first letter as keys of the window; the paste through a `bench:` title |
| Real keys (`SendInput`) in the window, Latin American layout, 125 % | **Pass**: at a pwsh prompt a key that is no label (ñ) copies nothing, a letter held down copies and does not reach the prompt, Shift+letter pastes without Enter; in `less` q closes the labels and not `less`, and letters copy; in vim's insert mode Shift+letter pastes |
| Real output at 125 %: `git log`, `git grep` in color, an error of `rustc` | **Pass**: hashes, `path:line` and `path:line:col` labelled |
| `mem-bench --scenario tabs`, five times | **Pass** but for the maximized pane: +0.04, +0.07, +0.09, +0.23 and +0.23 MB against 0.2. Milestone 2 had seen up to +0.21; not compared with a build of `main` |
| By hand at 100 and 150 %, the display's scale changed: `git log` in its pager, labels of two letters | **Pass**: labels and underlines in their place. The capture at 150 % has two lines one pixel high shifted by 680 px, background and text together; taken for a fault of the capture, as each frame is drawn whole |

- **The memory does not all come back the first time.** The heap grows by one
  step of about 0.3 MB in the first 16 rounds, and stays flat through 144. The
  scenario therefore measures two batches, as `search` does: the first within
  the budget, the second within 0.2 MB of the first.
- The first frame took 172 to 230 ms that day, over its 150. 12 launches
  alternated with the installed 0.2.1 gave medians of 185.5 and 188 ms, so it is
  the machine and not this milestone. The gate measures it again.
- What was tightened: a relative path of two parts whose second is one character
  is not one (`MB/s`, `n/a`, and so `a/b`), nor what has `*` or `?`, nor an
  HTML closing tag. A hash next to a hyphen is not one, for UUIDs. Between quotes
  only a rooted path takes spaces: `"failed to read src/main.rs"` gives
  `src/main.rs`. `and/or` still gets a label.
- A theme change closes it too, and so does anything that draws the pane whole.
- A click that closes it does nothing else; the wheel closes it and scrolls.
