# Phase 2, milestone 6 — Renderer: scene, SDF and UI text

[Phase 2](README.md) · Done 2026-11-19

## Goal

Renderer split into `Gpu` / `Surface`, scene with per-pane scissor
ranges, `ROUNDED` and `SEGMENT` SDF kinds, UI text, `xtask ui-sample`
and `screenshot --sample ui`, WARP tests. Done when: the WARP and text
fitting tests pass; the theme and glyph sample captures in both themes
are identical to those of the milestone 5 build (`--exe`), so the split
changes no pixel of a single pane (a differing pixel is explained in
*Results*); the UI sample captures in both themes at the current scale
are reviewed (1 px anti-aliasing on corners, arcs and diagonals, crisp
straight edges, borders at their width, titles cut with `…`, the italic
overhang cut at the pane's edge while `over` is not) and recorded in
*Results*; 0 allocations per frame with `alloc-count` on the UI sample;
idle Private Bytes unchanged (9.1 MB), `--scenario minimized` still
passes (GPU drop, restore < 50 ms) and `--scenario tabs` unchanged.
**Done 2026-11-19** (see *Results*).

## Design

Today `D3D11Renderer` owns everything for one window: device
and context, the pipeline, the atlas with its `GlyphCache` and `Text`, the
swapchain and its RTV, and one dynamic instance buffer with its `Vec`.
`render(&Frame)` draws one pane in one `DrawInstanced` without a scissor,
cleared to the pane's `default_bg`. `Frame` carries the theme's
`text_contrast`, instances are 32 B of three kinds (`RECT`, `GLYPH`,
`SPRITE`) and nothing draws UI text. The app draws nothing new in this
milestone: milestones 7–11 use what it adds, and it is reviewed with a UI
sample and tests on WARP. No shadows: nothing floats until Phase 3.

- The D3D11 backend splits in two:
  - `D3D11Gpu`, one per process: device, context, shaders, input layout,
    constant buffer, blend and rasterizer states, the atlas texture and
    SRV, `GlyphCache`, `Text`, the sprite scratch buffer, and the instance
    buffer with its `Vec` and the range list. Windows are built and drawn
    one at a time on the UI thread, and a `MAP_WRITE_DISCARD` buffer can
    feed any swapchain of the device, so one buffer sized for the largest
    window serves them all (the first draft had one per surface). A window
    costs its back buffers and nothing else.
  - `D3D11Surface`, one per window: swapchain, RTV, size.
  - Constructors stay inherent: `D3D11Gpu::new(gpu, font_px, line_height,
    ui_px)` takes no HWND (the device needs none), and
    `gpu.create_surface(hwnd, w, h)`.
  - Device lost: the `Gpu` is recreated and every surface with it. Each
    old `Surface` is dropped before its replacement is created, since a
    window holds at most one flip-model swapchain (today the new renderer
    is built while the old swapchain is still alive).
- Trait:
  ```rust
  pub trait Renderer {
      type Surface;
      fn cell_metrics(&self) -> CellMetrics;
      fn ui_metrics(&self) -> UiMetrics;
      fn set_font(&mut self, px: f32, line_height: f32, ui_px: f32) -> Result<()>;
      fn resize(&mut self, s: &mut Self::Surface, width: u32, height: u32) -> Result<()>;
      fn render<'f, I>(&mut self, s: &mut Self::Surface, scene: &Scene, panes: I) -> Result<Presented>
      where
          I: Iterator<Item = &'f Frame> + Clone;
      fn probe(&mut self, s: &mut Self::Surface) -> Result<Presented>;
      fn trim_surface(&mut self, s: &mut Self::Surface);
      fn trim(&mut self);
  }
  ```
  `panes` is an iterator so the app passes its frames in place
  (`iter::once(&frame)` now, a tab's leaves from milestone 10) instead of
  collecting references into a per-frame `Vec`; `Clone` lets an atlas
  reset rebuild the frame. `trim_surface` unbinds the RTV and shrinks the
  swapchain to 1×1 until the next `resize`. `trim` frees the instance
  buffer and its `Vec`, resets an atlas grown past 512², then `ClearState`,
  `Flush` and `IDXGIDevice3::Trim`. A minimize calls both; from milestone
  12 `trim` waits until no window is visible.
- `Frame`: `text_contrast` moves to the scene (one theme per window).
  `Frame` gains `rect: Rect`, the pane's area in physical px: its scissor,
  filled with `default_bg` when that differs from the scene's clear color.
  `padding` stays, relative to `rect`. Until milestone 10 `rect` is the
  whole client area and the clear color is the pane's `default_bg`, so a
  pane draws exactly today's pixels, DECSCNM included.
- Scene:
  ```rust
  pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
  pub enum Prim {
      Rect { rect: Rect, color: u32 },
      Rounded { rect: Rect, radius: f32, fill: u32, border: u32, border_width: f32 },
      Segment { a: [f32; 2], b: [f32; 2], width: f32, color: u32 },
      Text { x: f32, y: f32, max_width: f32, color: u32, bold: bool, range: Range<u32> },
  }
  pub struct Scene {
      pub clear: u32,
      pub text_contrast: f32,
      pub under: Vec<Prim>, // before the panes: title bar, tab strip
      pub over: Vec<Prim>,  // after: dividers, dim, scrollbars, tabs, buttons, UI text
      pub text: String,     // the bytes of every Prim::Text
  }
  ```
  The app keeps one `Scene` per window and refills it every frame:
  `Scene::reset` clears the buffers and keeps their capacity, `Scene::text`
  appends a string and its `Prim::Text`. Coordinates are physical px, rects
  snapped to whole pixels by the app; `under` and `over` are not clipped.
- Drawing: instances go into the one `Vec` in order: `under`, each pane
  (its `rect` fill, background runs, block cursor, glyphs and decorations,
  other cursors, as today but offset by `rect` and `padding`), `over`. A
  reused range list holds `(start, count, scissor)`; each range is one
  `RSSetScissorRects` plus `DrawInstanced(4, count, 0, start)`, with the
  pane's `rect` as scissor (an overhanging italic glyph cannot bleed into
  a neighbor) or the whole surface for `under` and `over`. The rasterizer
  state enables the scissor. N panes cost N + 2 draws. An atlas reset
  while building restarts from `under`, once, as today.
- The instance grows from 32 to 36 B, not 40 as first planned: only
  `color2: u32` is added, because the SDF parameters fit in `uv`, which
  those kinds don't use (~5k instances per frame: +20 KB).

  | Kind | `uv` | `color` / `color2` |
  |---|---|---|
  | `RECT` 0 | — | fill / — |
  | `GLYPH` 1, `SPRITE` 2 | atlas corner | mask color / — |
  | `ROUNDED` 3 | radius, border width | fill / border |
  | `SEGMENT` 4 | half width, diagonal (0 ↘, 1 ↗) | stroke / — |

  - `ROUNDED`: the quad is the rect. The pixel shader takes the
    rounded-box distance `d` at the pixel center (radius clamped to half
    the shorter side): outer coverage `saturate(0.5 − d)`, fill coverage
    `saturate(0.5 − (d + border_width))`, border = outer − fill, both
    premultiplied and added. A whole-pixel straight edge is fully covered
    and corners get 1 px of anti-aliasing. A transparent fill gives an
    outline; a radius of h / 2 gives a pill.
  - `SEGMENT`: a capsule, for button icons. The quad is its bounding box
    grown by the half width plus 1 px, and the endpoints are that box's
    opposite corners, inset by the same amount, on one diagonal or the
    other: any segment, horizontal and vertical ones included, needs no
    other field. Coverage `saturate(0.5 − (dist − half_width))`.
  - For kinds ≥ 3 the vertex shader passes the local position
    (`corner × size`) and `(uv, size)` without interpolation. Still
    `ps_4_0`, feature level 10_0. Rects, glyphs and sprites keep their
    paths.
- UI text (tab titles):
  - Hack at `UI_FONT_PX` (13 logical px) × scale, set together with the
    terminal font (`set_font(px, line_height, ui_px)`, so a DPI change
    updates both). `Text` keeps `ui_px`; font ids 4 (`UI_REGULAR`) and 5
    (`UI_BOLD`) rasterize Hack Regular and Bold at that size, 6–7 stay
    reserved. Same R8 atlas and cache; the ASCII fast path grows from 4 to
    8 font slots (512 → 1024 entries, +7 KB) so UI ASCII skips the map
    too.
  - `UiMetrics { advance, height, baseline }`: Hack's ascent + descent at
    `ui_px`, no line height; the app centers a line in the bar with it.
  - Hack is monospaced, so a char is one advance. `text::fit(s, max_cols)`
    returns how many chars fit; a string that does not fit draws `n − 1`
    of them and `…` (U+2026, in Hack). C0 and C1 controls are skipped.
    Every char counts as one advance: wide chars have no Hack glyph until
    font fallback (milestone 13) and draw `.notdef`. Pens sit on whole
    pixels.
  - UI glyphs are `GLYPH` instances, so they take the theme's
    `text_contrast` like terminal text.
- UI sample (only with `BRIZNA_BENCH`, `crates/app/src/ui_sample.rs`). The
  title `bench:ui-sample` turns it on: each frame fills `scene.over` with a
  fixed set in the theme's chrome tokens, and narrows the pane's `rect`
  (the scissor only; grid and PTY keep their size) so it ends in the middle
  of a column:
  - Rounded rects of radius 0, 4 and 8 and a pill: filled, with 1 and 2 px
    borders, and outline only, on a `titlebar` panel (where `tab_active`
    fills sit; on the light background they would not show).
  - Segments at 0°, 90°, 45° and 30°, 1, 1.5 and 2 px wide.
  - A title bar: an active tab pill, a hovered tab with its ✕, and the
    caption buttons (minimize hovered, maximize, restore, close with its ✕
    on `close_hover`), the icons on whole pixels.
  - UI text, regular and bold: `tab_text` on `tab_active` pills,
    `tab_text_inactive` on `titlebar`, a long title cut at three widths.

  `xtask ui-sample` is its shell: italic, bold italic, box and block
  chars, a background run, a curly underline and wide chars across the
  clip column, then the title `bench:ui-sample`. A counter then redraws a
  row every 100 ms, so the sample keeps drawing frames for `alloc-count`.
  `cargo xtask screenshot --sample ui` waits for the app's
  `bench op=ui-sample` line and writes
  `target\screenshots\ui-<theme>-<scale>.bmp`.
- WARP tests (`brizna-render`, no GPU needed: WARP ships with Windows). A
  test-only constructor creates the device with `D3D_DRIVER_TYPE_WARP` and
  draws into an offscreen BGRA texture, read back through a staging copy.
  The draw path takes an RTV, so the swapchain and the offscreen target
  share it. At 64×64, within 1/255:
  - `ROUNDED`: interior pixels are the fill, pixels outside the rect the
    clear color; a whole-pixel straight edge has no anti-aliasing; the
    corner pixel at radius 8 is clear; the border is `border_width` px at
    the edge midpoints; an outline's center is clear.
  - `SEGMENT`: a horizontal 2 px segment covers exactly two rows; a
    diagonal one is symmetric about its axis; nothing is drawn past an end
    by more than the half width plus 1 px.
  - Scissor: instances of a pane whose `rect` is half the target leave the
    other half clear; `over` is not clipped.
  - Two panes with different `default_bg` fill their own rects.
  - `text::fit` and the ellipsis get plain unit tests, and
    `size_of::<Instance>()` is asserted to be 36.
- Memory and allocations: the scene buffers, the range list and the UI
  text string are reused, so a steady-state frame allocates nothing. UI
  glyphs are rasterized on first use (none outside the sample in this
  milestone). Idle Private Bytes must stay at 9.1 MB.
- Left open: windows at different DPIs share one `Text` at one size;
  milestone 12 adds a size to the cache key (or a `Text` per scale) when it
  opens a second window. Because `D3D11Gpu::new` takes no HWND, the device
  could be created before the window to shorten the first frame; not in
  this milestone.

## Results

Release build, Intel UHD, 1400×800 logical at 125 % (1750×1000 physical).

| Done when | Result |
|---|---|
| WARP and text fitting tests pass | **Pass**: 9 tests in `d3d11.rs` on WARP (rounded rect fill, edges and corners; border and outline; horizontal, vertical and diagonal segments; the pane scissor against the unclipped layers; per-pane fills; UI text cut at its width), `fit`, the UI metrics and the ellipsis in `text.rs`, the scene buffers in `scene.rs`. With the scissor turned off, the scissor test fails |
| Theme and glyph captures identical to milestone 5 | **Pass**: `dark`, `light`, `glyphs-dark` and `glyphs-light` are identical byte for byte. The `*-restored` captures differ in one cell, the cursor's (13×26 px), and differ the same way between two runs of the milestone 5 build: the cursor's state after the restore, not the split |
| UI sample reviewed | Both themes at 125 % (below) |
| 0 allocations per frame | **Pass**: `alloc-count` on the UI sample for 12 s with a redraw every 100 ms; only frame 1 allocated (startup, the first UI glyphs, the scene buffers growing) |
| Idle Private Bytes unchanged | **9.1–9.2 MB** in three runs alternating with the milestone 5 build, which gave 9.1–9.2 MB |
| `--scenario minimized` passes | **Pass**: GPU 21.3 → 1.8 MB (19.5 MB freed against 13.4 MB of back buffers), 0 frames and 13 background ticks while minimized, 0 ms of UI thread CPU, restore 2 ms |
| `--scenario tabs` unchanged | 0.25 MB per tab, 0.25 MB per pane, 0.0 MB above idle after closing |

UI sample review (`cargo xtask screenshot --sample ui`):

- The pane ends in the middle of column 61. The italic and bold italic
  overhangs, the box and block chars, the background run, the curly
  underline, the inverse run and the wide chars all stop at the same pixel
  column; the outline that straddles the edge is drawn on both sides.
- Rounded rects: whole-pixel straight edges are crisp, the corners and the
  pill ends get 1 px of anti-aliasing and match in every corner, and the
  1 and 2 px borders measure 1 and 2 px.
- Segments: 1 and 2 px horizontal and vertical lines centered on pixel rows
  or columns are crisp; 1.5 px lines and the diagonals are smooth and keep
  an even width.
- UI text: Hack at 13 logical px (16.25 px here) reads well in both
  weights, and the long title is cut with `…` at all three widths.
- The first capture put the maximize and restore icons on half pixels
  (`cx − 6.5`), which blurred their 1 px outlines. The sample now puts
  icon boxes on whole pixels, as milestone 7's title bar must.
- In the light theme `tab_active` barely differs from the background, so
  the sample puts the pills and the rect grid on `titlebar` panels, where
  they sit in the real title bar.

The device-lost path (a new `Gpu`, then `recreate_surface`, which drops
the old swapchain before creating the new one) was not exercised: nothing
here can remove the device on demand.

First frame 121–174 ms in the alternating runs (one outlier at 401 ms),
against 129–186 ms for the milestone 5 build: unchanged, still around the
150 ms budget at startup.
