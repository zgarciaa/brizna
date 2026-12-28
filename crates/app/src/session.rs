//! A session = PTY + terminal state + its two threads.
//!
//! The reader thread parses PTY output into the shared `Term` and wakes the
//! UI at most once per frame (the `wakeup_pending` flag coalesces wakeups;
//! the UI clears it when it starts drawing). The writer thread forwards
//! input bytes and the terminal's replies (DSR, DA) to the PTY.

use crate::app::UserEvent;
use crate::shell::{self, ShellKind, StartDir};
use crate::shells::Shell;
use crate::tabs::PaneId;
use brizna_config::{Config, ConptyChoice};
use brizna_pty::{Conpty, Pty, PtyConfig};
use brizna_term::Term;
use parking_lot::{FairMutex, Mutex};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Instant;
use winit::event_loop::EventLoopProxy;

const THREAD_STACK: usize = 256 * 1024;
const READ_BUF: usize = 64 * 1024;

pub struct Session {
    pub term: Arc<FairMutex<Term>>,
    pub wakeup_pending: Arc<AtomicBool>,
    /// What the shell is, from its program's file stem.
    pub kind: ShellKind,
    /// `BRIZNA_BENCH` only: when the reader thread parsed the title that
    /// waits in the `Term` (`bench:ping` answers from it), cleared by
    /// whoever takes the title, under the `Term`'s lock.
    pub title_at: Option<Arc<Mutex<Option<Instant>>>>,
    tx: mpsc::Sender<Vec<u8>>,
    pty: Pty,
}

/// `shell`, or without one the config's: its program, else the default ones
/// in the order to try them.
fn shell_candidates(cfg: &Config, shell: Option<&Shell>) -> Vec<(String, Vec<String>)> {
    match (shell, &cfg.shell.program) {
        (Some(s), _) => vec![(s.program.clone(), s.args.clone())],
        (None, Some(p)) => vec![(p.clone(), cfg.shell.args.clone())],
        (None, None) => {
            vec![("pwsh.exe".into(), vec!["-NoLogo".into()]), ("powershell.exe".into(), vec!["-NoLogo".into()])]
        }
    }
}

fn conpty(choice: ConptyChoice) -> Conpty {
    match choice {
        ConptyChoice::Auto => Conpty::Auto,
        ConptyChoice::Inbox => Conpty::Inbox,
        ConptyChoice::Bundled => Conpty::Bundled,
    }
}

impl Session {
    /// Starts `shell`, or else the configured one (or the first default one
    /// that starts), for pane `id`, in `start` if given (the focused pane's
    /// cwd), with the shell integration if the config asks for it. Returns
    /// the session and the shell's file stem.
    pub fn spawn(
        cfg: &Config,
        shell: Option<&Shell>,
        cols: usize,
        rows: usize,
        id: PaneId,
        proxy: EventLoopProxy<UserEvent>,
        start: Option<&StartDir>,
    ) -> io::Result<(Self, String)> {
        let cwd = cfg.shell.cwd.clone().or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
        let mut last_err = None;
        let mut spawned = None;
        for (program, args) in shell_candidates(cfg, shell) {
            let stem = Path::new(&program).file_stem().map_or_else(|| program.clone(), |s| s.to_string_lossy().into());
            let kind = ShellKind::of(&stem);
            let l = shell::launch(kind, &args, cfg.shell.integration, start, cwd.clone());
            let pc = PtyConfig {
                program,
                args: l.args,
                cwd: l.cwd,
                env: l.env,
                cols: cols as u16,
                rows: rows as u16,
                conpty: conpty(cfg.shell.conpty),
            };
            match Pty::spawn(&pc) {
                Ok(s) => {
                    spawned = Some((s, stem, kind));
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let Some(((mut pty, mut reader, mut writer), program, kind)) = spawned else {
            return Err(last_err.unwrap_or_else(|| io::Error::other("no shell configured")));
        };

        let term = Arc::new(FairMutex::new(Term::new(cols, rows, cfg.scrollback.lines)));
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let title_at = std::env::var_os("BRIZNA_BENCH").map(|_| Arc::new(Mutex::new(None)));
        let (tx, rx) = mpsc::channel::<Vec<u8>>();

        std::thread::Builder::new().name("pty-writer".into()).stack_size(THREAD_STACK).spawn(move || {
            for buf in rx {
                if writer.write_all(&buf).is_err() {
                    break;
                }
            }
        })?;

        {
            let term = term.clone();
            let wake = wakeup_pending.clone();
            let tx = tx.clone();
            let proxy = proxy.clone();
            let title_at = title_at.clone();
            std::thread::Builder::new().name("pty-reader".into()).stack_size(THREAD_STACK).spawn(move || {
                let mut buf = vec![0u8; READ_BUF];
                let mut replies = Vec::new();
                loop {
                    let n = {
                        brizna_trace::span!("pty read");
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        }
                    };
                    brizna_trace::plot!("pty read bytes", n);
                    {
                        let mut t = {
                            brizna_trace::span!("term lock wait");
                            term.lock()
                        };
                        // Under the lock only, so it never overlaps the UI's
                        // copy of the rows.
                        brizna_trace::span!("parse");
                        t.advance(&buf[..n]);
                        t.take_responses(&mut replies);
                        if let Some(at) = &title_at
                            && t.has_title()
                        {
                            at.lock().get_or_insert_with(Instant::now);
                        }
                    }
                    if !replies.is_empty() {
                        let _ = tx.send(std::mem::take(&mut replies));
                    }
                    if !wake.swap(true, Ordering::AcqRel) {
                        let _ = proxy.send_event(UserEvent::Wakeup(id));
                    }
                }
            })?;
        }

        pty.on_exit(move |code| {
            let _ = proxy.send_event(UserEvent::ChildExited(id, code));
        })?;

        Ok((Self { term, wakeup_pending, kind, title_at, tx, pty }, program))
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(bytes);
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        self.term.lock().resize(cols, rows);
        let _ = self.pty.resize(cols as u16, rows as u16);
    }

    /// `resize` for a new cell size: the text is the same, so none of the
    /// scrollback is lost (`Term::resize_text`). The program hears of it only
    /// if its grid changed (`pty`).
    pub fn resize_text(&self, cols: usize, rows: usize, configured: bool, pty: bool) {
        self.term.lock().resize_text(cols, rows, configured);
        if pty {
            let _ = self.pty.resize(cols as u16, rows as u16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_of_its_own_goes_over_the_config() {
        let names = |cfg: &Config, shell: Option<&Shell>| {
            shell_candidates(cfg, shell).into_iter().map(|(p, a)| format!("{p} {}", a.join(" "))).collect::<Vec<_>>()
        };
        let mut cfg = Config::default();
        let own = Shell { program: "wsl.exe".into(), args: vec!["-d".into(), "Ubuntu".into()], ..Default::default() };
        assert_eq!(names(&cfg, None), ["pwsh.exe -NoLogo", "powershell.exe -NoLogo"]);
        assert_eq!(names(&cfg, Some(&own)), ["wsl.exe -d Ubuntu"]);
        cfg.shell.program = Some("nu.exe".into());
        cfg.shell.args = vec!["-l".into()];
        assert_eq!(names(&cfg, None), ["nu.exe -l"]);
        assert_eq!(names(&cfg, Some(&own)), ["wsl.exe -d Ubuntu"]);
    }
}
