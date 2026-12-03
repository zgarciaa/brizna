# Phase 3, milestone 11 — Hyperlinks

[Phase 3](README.md) · Done 2026-12-03

## Goal

OSC 8 hyperlinks stored in the cells, plus plain URLs found in the text;
both are underlined while Ctrl is held over them and open on Ctrl+click.
Done when: byte-level OSC 8 tests (per the `vt-sequence` skill) pass,
including links through reflow and cold pages; the URL scanner tests pass;
`--scenario links` stays < 15 MB for 100k lines and returns its memory
after `clear`; no allocation per frame while hovering links; idle
unchanged.

## Design

- `OSC 8 ; <params> ; <uri> ST` opens a link, `OSC 8 ; ; ST` closes it.
  The `id=` parameter is kept so two links with the same id and URI are one
  link across rows (hover underlines all of them). It is opaque: ConPTY
  rewrites it on the way (`id=7` arrives as `id=u-7%<number>`,
  [milestone 2](m02-measurement.md)). Other parameters are ignored. URIs are limited to 2 KiB, schemes to letters, digits, `+-.`.
- vte (without `std`) keeps OSC strings in a 1 KiB buffer and cuts longer
  ones silently. If real URIs need more (some `file://` links do), OSC 8 is
  taken out of the byte stream in front of the parser as OSC 52 is
  (`crates/term/src/osc52.rs`); otherwise a URI that reaches the cut is
  dropped, not stored cut. Decided with a measurement in this milestone.
- Storage: the `Cell` already has 16 bits of `link_id`
  (`crates/term/src/cell.rs`) and the cold-page runs already carry them
  (`crates/term/src/scrollback.rs`). Link ids are local like style ids
  (Phase 1, [milestone 3](../phase-1/m03-cells-styles-graphemes.md)): the
  screens share the terminal's table, each scrollback page has its own
  ids, and a row moving into the scrollback reinterns its link ids for
  the page, as styles do. Id 0 is "no link". The compression keeps the
  page's links with it. (How the tables are kept changed while building:
  see below.)
- Implicit URLs: found only on the row under the pointer, only while Ctrl
  is held, by a scanner for `https://`, `http://` and `file://` followed by
  URL chars, trimmed of trailing `.,;:!?` and of an unbalanced `)` or `]`.
  Logical lines are scanned whole, so a URL wrapped across rows is one.
  Nothing is stored. OSC 8 links win over implicit ones on the same cells.
- Hover with Ctrl: the link's cells (all of its rows, by id) get a single
  underline in `accent`, and the pointer becomes a hand. Without Ctrl
  nothing changes, so selection and mouse reporting behave as today. With
  mouse reporting on, Ctrl+click still opens the link (Ctrl+click is
  rarely bound by TUI apps; Shift keeps overriding reporting for
  selection).
- Ctrl+click opens the URI with `ShellExecuteW` (`open`) when its scheme
  is `http`, `https` or `file`; other schemes are ignored and logged. A
  `file://` URI with a host other than empty or `localhost` is opened only
  when the host is a `wsl.localhost` path.
- Memory: a link costs its key once in the scrollback, plus 4 B per page
  that holds it; the scenario's 1000 URIs repeat, so 100k lines add about
  1 MB to the 9.4 MB of plain corpus.
- Tests: open / close / reopen; the id parameter joining rows; a link
  across a soft wrap, through a reflow narrower and wider, into the
  scrollback and through compression; entries freed after eviction and
  `clear`; RIS closes an open link; the scanner on URLs in parentheses,
  quotes, Markdown, with ports, query strings and trailing punctuation.

## What was built

### `brizna-term`

- **`link.rs`**: a link is its `id` parameter and URI, kept as one key
  (`id`, `\x1f`, `uri`). `osc8_key` builds it from vte's parameters: the
  URI parts are joined with `;` again (vte splits the URI at them), `id=`
  is taken from the `:`-separated options, and a link is not kept (it
  closes the open one, as an unknown scheme does in Ghostty) when the raw
  string reached vte's 1 KiB buffer or 16 parameters (it was cut), when
  it is not UTF-8, holds a control char or a space, has no valid scheme,
  or its URI is over 2 KiB. ConPTY's ids for links without one
  (`<n>-<m>`, a new one at every occurrence) are dropped, so repeats of a
  link without an id share an entry and hover as one, as WezTerm matches
  links with equal parameters.
- **Screens**: `LinkTable` (the grapheme table with a 16-bit cap) is
  collected by the same mark-and-sweep as the styles and clusters, with
  the open link as a root. `print` writes the open link into both halves
  of a wide char; erased cells get none. RIS closes the link and frees
  the table.
- **Scrollback**: each page maps its link ids to slots of one
  `LinkStore` for the whole scrollback, which counts the pages holding
  each key and frees it with the last one (`recycle`, `clear`). A page's
  map (`Vec<u32>`) is kept while it is cold and copied when it is
  decoded; the decoded copies count for nothing (the page in the list
  owns the counts). `copy_in` takes the store's slots straight from the
  source page when a segment moves between pages, so it never reads the
  store while writing it. `pop_wrapped_tail` reinterns the links in the
  screen's table.
- **`url.rs`**: the plain URL scanner. Schemes in either case, not inside
  a word; URL chars are anything but whitespace, controls and
  `<>"{}|\^⟨⟩` and the backtick (Alacritty's set); then trailing
  `.,;:!?'` and closing brackets the URL does not open are trimmed.
- **`Term::link_at(row, col, &mut LinkHit)`** (`term/links.rs`): the OSC 8
  link at a view cell with every cell of it in the view (equal keys,
  across rows and across screen and scrollback tables), or the plain URL
  around the cell in its logical line (followed up to 32 rows each way,
  through the scrollback). `LinkHit` keeps its buffers.

### `brizna-app`

- **`links.rs`**: the window's `Hover`, the underline (a rect at the
  font's underline position, at least 1 px, in `accent`, pushed into the
  scene's `over` layer before the dims) and `open` with its `openable`
  rules.
- `draw_frame` looks the link up under the pane's lock it already takes,
  at every frame while Ctrl is held over a pane's grid (not over the
  dock, the bar, a dragged button or the palette), and sets the hand
  (`CursorIcon::Pointer`) or takes it back. Pointer moves and Ctrl
  changes ask for a frame; leaving the window clears the hover.
- Ctrl+click looks the link up at the press and opens it before mouse
  reporting and selection see the press.
- `bench:hover <row> <col>` hovers a cell of the focused pane as if Ctrl
  were held there (until `bench:hover` alone), acked with what it found.

### `xtask`

- `screenshot --sample links`: OSC 8 links (one id on two rows) and
  plain URLs (with a query, in parentheses, across a soft wrap), the
  first link hovered. After the captures its shell redraws a row every
  100 ms and moves the hover every second between the OSC 8 link and the
  wrapped URL, for `alloc-count`.

### Changes from the design

- **No refcounts on the screens.** Their table is collected by the
  existing mark-and-sweep instead, like styles and clusters: a cell write
  never touches a count.
- **One key store for the scrollback, not a table per page.** The first
  build kept the keys in each page, as the clusters are kept. The
  scenario's links cycle through 1000 URIs while a page holds about 100 of
  its lines, so every line paid its whole key (~40 B with ConPTY's
  rewritten id): **16.1 MB**, over the budget. With the store, a page
  pays 4 B per link it holds and each key is stored once.
- **The hover is looked up at every frame while Ctrl is held**, not kept
  until the pointer leaves the range, so output and scrolling under a
  still pointer keep it right. It scans one logical line, or the view's
  rows for an OSC 8 link, and allocates nothing.
- **The underline is a scene rect**, not the cells' underline attribute
  (the Phase 2 path): the frame's cells and their damage are left alone,
  and the rect sits at the same position and thickness.
- **The 1 KiB cut stays.** Measured: of 735 443 paths under `/usr`,
  `/home` and `/etc` in WSL Ubuntu the longest is 344 B, and
  `ls --hyperlink` adds `file://` and the host. A link that reaches the
  cut is dropped.

## Results

2026-12-03: release build, Intel UHD (low-power adapter), 125 %.

| Done when | Result |
|---|---|
| Byte-level OSC 8 tests pass, including reflow and cold pages | **Pass**: `term.rs` (5): open and close, BEL and ST, an id among other options, a URI with `;`, reopening without a close, one entry for repeats; links not kept (no scheme, ConPTY's synthesized id dropped, a URI cut at vte's 1 KiB) closing the open one; both halves of a wide char, erases, RIS; a link across a soft wrap, through narrower and wider reflows into the scrollback and back to the screen; 3000 linked lines with cold pages decoded with their links, the screen table holding only what the screens show, and everything freed after `ED 3` + `ED 2`. `link.rs` (4) and `scrollback.rs` (1 new: three keys stored once over many hot and cold pages, freed with the last page that held them; the randomized round-trips now carry real link keys) |
| The URL scanner tests pass | **Pass**: `url.rs` (4): ports, queries, fragments, uppercase schemes, non-ASCII hosts; trailing punctuation, parentheses (`Rust_(language)` kept, `(see …)` trimmed), Markdown, quotes, angle brackets, backticks; `https://` alone, inside a word, other schemes. `term/links.rs` (3): an OSC 8 link's cells over two rows, a plain URL across a wrap with wide chars, OSC 8 winning over the URL text it shows, view rows in a scrolled view |
| `--scenario links` < 15 MB for 100k lines, memory back after `clear` | **Pass**: **+10.5 / +10.6 MB** (two runs; idle 9.9, full 20.4–20.5 MB), 99 966 lines, **99.3 B/line** by `Term` accounting (9.47 MB heap; milestone 2's baseline with the links ignored: +9.5 MB, 88.9 B/line); 0.5–0.7 MB above idle after `clear`. The first build (a key table per page): +16.1 MB, 148.7 B/line, **Fail** |
| No allocation per frame while hovering links | **Pass**: `alloc-count` build, `screenshot --sample links` for 36 s: the ~10 frames per second drawn with the hover on and looked up again allocated nothing. Only the frames that took a `bench:hover` title allocated: 4 each (the bench's own sync, as in [milestone 7](m07-input-editor.md#results)), 6 the first time a plain URL was looked up (its buffers grew) |
| Idle unchanged | **Pass**: **9.5 MB**, first frame 118–144 ms (milestone 12: 9.5 MB) |

Rendering: `cargo xtask screenshot --sample links`, dark and light at
125 %, shows the hovered link "the documentation" and its second row
"more documentation" (same id) underlined in the accent, the file link
and plain URLs not.

Other scenarios with this build: `scrollback` **+9.4 MB** (**Pass**);
`search` **Pass** (48 ms per search, longest frame 377 µs); its first
run printed a first frame of 544 ms, 117 ms on the next. `blocks`
**52.7 B per block** in `bench:blocks` and +0.0 B by `Term` accounting;
its whole-process delta was +87.2, +68.8 and +55.7 B in three runs, the
spread [milestone 5](m05-block-cards.md#results) recorded (+53.7 to
+90 B) and left for the gate. `cargo test --workspace` (406 tests, 3
live ones ignored), `cargo clippy --workspace --all-targets -- -D
warnings` and `cargo fmt --all --check` are clean.

Not checked by hand: Ctrl+hover with the real pointer and Ctrl+click
opening a browser (the open path is the palette's `ShellExecuteW` call;
`bench:hover` drives the same lookup and drawing).

### Left out

- **`file://` links from WSL.** `ls --hyperlink` there writes
  `file://<host>/<linux path>`, with the machine's name as the host: by
  the rule above it is not opened (a Windows path for it would be
  `\\wsl.localhost\<distro>\<path>`, and the pane does not know its
  distro yet). A later milestone can map it for WSL panes.
- Keyboard access to links (a hints mode, as Alacritty's).
