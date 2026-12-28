# brizna

Native Windows terminal in Rust with its own look (dark theme by default) and
a hard RAM budget.
Roadmap, budget and design rationale: [docs/ROADMAP.md](docs/ROADMAP.md).
Each phase is a folder, `docs/phase-N/`: a `README.md` (scope, milestone index,
budget, gate) and one `mNN-<name>.md` per milestone with its goal, design and
results. Implementing a milestone needs the README, its file and the earlier
milestones it cites, not the whole phase.

## Hard rules

- **RAM budget is a requirement.** Idle (1 window, 1 tab) < 35 MB Private Bytes;
  +3 MB per extra tab; 100k scrollback lines × 120 cols < 15 MB. Any change
  that can affect memory must be checked with the `mem-bench` skill
  (`cargo xtask mem-bench`) before it is committed.
- **No allocations per frame** in steady state: reuse instance buffers, frame
  snapshots and scratch `Vec`s.
- **No async runtime, webview, telemetry or heavy deps.** Plain threads
  (2 per tab, 256 KiB stack reserve). Ask before adding a dependency.
- **Windows only.** D3D11 + DXGI + ConPTY via the `windows` crate. Keep
  backend-specific code behind the `Renderer` trait.
- **All code comments, docs and identifiers in English.**
- **Conventional Commits** (`feat(term): ...`, `fix(pty): ...`, `perf(render): ...`,
  `docs: ...`, `chore: ...`, `test(term): ...`), one logical change per commit,
  scope = crate name without the `brizna-` prefix.

## Layout

| Path | Package | Purpose |
|---|---|---|
| `crates/app` | `brizna-app` (bin `brizna`) | event loop, windows, input → PTY, wiring, manifest, the command line (`--cwd`, `args.rs`), shell integration injection (`shell.rs`), input editor (`editor.rs`, `dock.rs`), command history (`history.rs`), inline suggestions (`suggest.rs`) and syntax highlighting (`highlight.rs`) in the editor, block cards and prompt jumps (`blocks.rs`), scrollback search bar (`search.rs`), command palette (`palette.rs`), the shells it offers (`shells.rs`), marks of the notices (`notices.rs`), links under the pointer (`links.rs`), quick select's labels (`quick.rs`) |
| `crates/pty` | `brizna-pty` | ConPTY spawn/read/write/resize/exit notification, the inbox ConPTY or Windows Terminal's `conpty.dll` + `OpenConsole.exe` beside the exe |
| `crates/term` | `brizna-term` | `Cell` (u64), `StyleTable`, grid, scrollback, VT (`vte::Perform`), OSC 133 `BlockList`, cwd, the view's row table: bottom anchor and block padding (`term/view.rs`), scrollback search (`search.rs`, `term/search.rs`), what may give a notice (`term/notices.rs`), OSC 8 links (`link.rs`) and plain URLs (`url.rs`, `term/links.rs`), what quick select labels (`hints.rs`, `term/hints.rs`) |
| `crates/render` | `brizna-render` | `Renderer` trait, D3D11 backend (shared `Gpu`, per-window `Surface`, font sets per scale), `Scene`, glyph atlases (R8 masks, RGBA color emoji, `emoji.rs`), HLSL (`fxc` in `build.rs`) |
| `crates/theme` | `brizna-theme` | color tokens, dark and light themes, 256-color palette |
| `crates/config` | `brizna-config` | TOML config at `%APPDATA%\brizna\config.toml`; `data_path`, where everything brizna writes goes (portable mode: `data\` beside the exe) |
| `crates/trace` | `brizna-trace` | Tracy macros (`span!`, `frame_mark!`, `plot!`), nothing without the `profile` feature; the only crate that names `tracy-client` |
| `xtask` | `xtask` | `mem-bench` and other dev tasks |
| `installer` | | `brizna.iss`, the per-user installer (Inno Setup); its list of data files is compared with brizna's by tests; `winget/`, the manifest of the winget package |
| `assets/fonts` | | embedded Hack TTFs (MIT/Bitstream, see `LICENSE-Hack.md`) |
| `assets/shell` | | shell integration scripts (pwsh, bash, zsh, the WSL wrapper), embedded; LF line ends |

## Commands

Rust is installed via rustup in the user profile; if `cargo` is not on PATH in a
fresh shell, prepend `$env:USERPROFILE\.cargo\bin`.

```powershell
cargo build                     # debug build of the app (default member)
cargo run                       # launch brizna (debug, has a console for logs)
cargo build --release           # LTO fat, panic=abort, target-cpu=native
cargo test --workspace          # unit tests (term, pty, theme, config, ...)
cargo test --release -p brizna-term --test parse_speed -- --ignored --nocapture   # Term::advance MiB/s on the corpus, no PTY
cargo xtask mem-bench           # release build + RAM measurement vs budget
cargo xtask mem-bench --scenario scrollback   # 100k-line scrollback budget
cargo xtask mem-bench --scenario tabs         # per-tab / per-pane cost, returned on close; a maximized pane over one with output
cargo xtask mem-bench --scenario minimized    # memory while minimized, no frames while minimized or cloaked; a pane closed meanwhile
cargo xtask mem-bench --scenario windows      # per-window cost (and GPU memory), returned on close
cargo xtask mem-bench --scenario fallback     # first use of the font fallback (< 2 MB), none of it at idle
cargo xtask mem-bench --scenario blocks       # per-block cost of OSC 133 blocks (< 64 B), returned on clear; prompt jumps
cargo xtask mem-bench --scenario search       # scrollback search and palette: memory open/closed, speed, frames
cargo xtask mem-bench --scenario links        # 100k lines with an OSC 8 link each (< 15 MB)
cargo xtask mem-bench --scenario quick-select # labels over a full screen of paths: time to open, memory open/closed, no frames under output
cargo xtask mem-bench --scenario history      # 10k history entries: load time and memory, lazy, suggestion lookup, dropped when minimized
cargo xtask mem-bench --scenario throughput   # 100 MiB flood: MB/s, longest frame, pings answered within a frame, memory after clear
cargo xtask mem-bench --scenario latency      # key-to-present at a pwsh prompt: the editor (budgeted) and the shell's echo (needs pwsh 7)
cargo xtask mem-bench --scenario emoji        # 200 lines of emoji: memory over idle, glyph atlases at idle / drawn / minimized
cargo xtask mem-bench --scenario text-size    # text from 6 to 72 and back over a full scrollback: memory, atlas, longest frame, rows kept
cargo xtask mem-bench --scenario startup [--exe <path>]...   # first frame: 20 launches of each exe, alternated; why the slow ones were (--launches, --pause, --fresh)
cargo xtask mem-bench --conpty inbox|bundled  # any scenario (default inbox); bundled fetches the ConPTY first, fails unless OpenConsole hosts the shell
cargo xtask fetch-conpty        # Windows Terminal's ConPTY, pinned and hashed, next to target\<profile>\brizna.exe
cargo xtask fetch-inno          # Inno Setup's compiler, pinned and hashed, in target\inno (dist runs it by itself)
cargo xtask dist                # x86-64-v2 build, the portable zip, the installer and their .sha256 in target\dist
cargo xtask dist --tag v0.1.0   # as the release workflow: fails unless the tag is v<version> and its CHANGELOG.md section has a date
cargo xtask dist --no-build --check   # unpack the zip, run it portable, type a command, check data\ (types and clicks)
cargo xtask installer-check     # after dist: installs, updates and uninstalls a test variant of the installer (45 s, other names than a real brizna); CI runs it on the published file
cargo fmt --all                 # rustfmt.toml: max_width 120 (CI checks it)
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check                # licenses, bans (no async runtime), advisories
cargo build --release --features alloc-count   # logs frames that allocate on the UI thread
cargo xtask profile             # Tracy build (profile `profiling`, feature `profile`), run it; Tracy 0.15.0
cargo xtask profile --check     # the release brizna.exe and its PDB hold no Tracy symbol or string
cargo xtask screenshot          # captures of the theme sample in both themes (target\screenshots)
cargo xtask screenshot --sample glyphs [--line-height 1.5]   # box drawing, blocks, Powerline, underlines
cargo xtask screenshot --sample ui   # rounded rects, segments, UI text, the pane scissor
cargo xtask screenshot --sample editor   # the input editor dock at a prompt: token colors and a suggestion
cargo xtask screenshot --sample dock     # the dock with a three-line buffer, a selection and an IME pre-edit
cargo xtask screenshot --sample blocks [--padding 0]   # block cards: success, failure, a pinned header, colored output
cargo xtask screenshot --sample readme   # the README's pictures (docs/images, converted to PNG): cards and a suggestion in the editor
cargo xtask screenshot --sample search   # the search bar and its matches (colored, wide, across a wrap)
cargo xtask screenshot --sample palette  # the command palette filtered by "pane"
cargo xtask screenshot --sample maximized  # a maximized pane's mark, on the active tab and on another
cargo xtask screenshot --sample marks    # the notices' marks on tabs, one hovered, in a window without the focus
cargo xtask screenshot --sample links    # a hovered OSC 8 link over two rows, plain URLs
cargo xtask screenshot --sample quick-select  # labels over a git log, a compiler error, rg, links and a wrapped path
cargo xtask screenshot --sample emoji    # color emoji: default, U+FE0F / U+FE0E, styles, a search match, a selection, a tab title
cargo test -p brizna-app -- --ignored live_   # shell integration + editor bytes on real pwsh, PowerShell 5.1, WSL bash and zsh (vim, htop), oh-my-posh ≥ 14; BRIZNA_LIVE_CONPTY=bundled for the bundled ConPTY
cargo test -p brizna-pty -- --ignored live_ --nocapture   # after fetch-conpty: the bundled ConPTY's host, and what each ConPTY does to SGR 58, OSC 8, OSC 9, OSC 777, BEL, OSC 133/7, kitty, DECCOLM
cargo xtask screenshot --sample glyphs --fallback "<Nerd Font family>"   # the fallback block with an installed Nerd Font
cargo xtask chrome-check        # title bar: hit tests, hover, buttons, maximize (moves the mouse)
cargo xtask window-check        # the window checklist on a second window (moves the mouse)
```

`fxc.exe` (Windows SDK) is required to build `brizna-render`; `build.rs` finds it
under `C:\Program Files (x86)\Windows Kits\10\bin\<ver>\x64` or via `FXC`.

## Conventions

- Terminal behavior changes in `brizna-term` come with a byte-level unit test
  (see the `vt-sequence` skill). Use xterm's ctlseqs as the reference and
  Alacritty/Ghostty for edge cases.
- `Term` is shared as `Arc<parking_lot::FairMutex<Term>>`; the UI thread only
  holds the lock to copy damaged rows. Parsing never happens on the UI thread.
- A config key, default or action comes with its row in `docs/config.md`
  (tests in `crates/config/tests/config_md.rs` and `keymap.rs` compare
  them), and a change users notice with a line in `CHANGELOG.md`. Releases:
  `.github/workflows/release.yml`, steps in
  [CONTRIBUTING.md](CONTRIBUTING.md#releases).
- Colors cross crate boundaries as packed RGBA `u32` (`brizna_theme::Rgba`).
- Theme colors (`DARK`, `LIGHT` in `crates/theme`) must keep passing the
  WCAG contrast tests there; review a change with `cargo xtask screenshot`.
- Git: personal repo `zgarciaa/brizna`, public. Commits use the repo-local
  identity (`zgarciaa`, GitHub noreply email, never a personal address) and
  are pushed over SSH. `main` is protected
  ([docs/repo-settings.md](docs/repo-settings.md)): no force push or
  deletion for anyone; changes go through a PR with green CI (`check` on
  Windows, `deny`), merged by rebase only. The owner can bypass the PR rule;
  push straight to `main` only when the owner says so (e.g. a `docs:`
  results commit), otherwise work on a branch and open a PR. Contributor
  rules: [CONTRIBUTING.md](CONTRIBUTING.md). Create or manage the GitHub
  repo with `gh`. The owner's local setup (SSH host, which `gh` account) is
  in their user-level CLAUDE.md, not in this repo.
