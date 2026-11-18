//! Minimal ConPTY wrapper.
//!
//! `Pty::spawn` creates the pseudo console, launches the child and returns
//! the read/write ends as blocking `File`s (meant for one reader and one
//! writer thread per tab). Child-exit notification uses the system thread
//! pool (`RegisterWaitForSingleObject`), so it costs no dedicated thread.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::FromRawHandle;
use std::path::PathBuf;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, RegisterWaitForSingleObject, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UnregisterWaitEx, UpdateProcThreadAttribute, WT_EXECUTEONLYONCE,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Debug)]
pub struct PtyConfig {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
}

type ExitCallback = Box<dyn FnOnce(u32) + Send + 'static>;

struct ExitWatch {
    wait: HANDLE,
    ctx: *mut ExitCtx,
}

struct ExitCtx {
    process: HANDLE,
    callback: Option<ExitCallback>,
}

pub struct Pty {
    hpc: HPCON,
    process: HANDLE,
    pid: u32,
    watch: Option<ExitWatch>,
}

// Win32 handles may be used from any thread.
unsafe impl Send for Pty {}
unsafe impl Sync for Pty {}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Quotes an argument following the `CommandLineToArgvW` rules.
fn quote_arg(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

pub fn command_line(program: &str, args: &[String]) -> String {
    let mut s = String::new();
    quote_arg(program, &mut s);
    for a in args {
        s.push(' ');
        quote_arg(a, &mut s);
    }
    s
}

fn win_err(e: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(e.code().0 & 0xffff)
}

impl Pty {
    /// Returns `(pty, output reader, input writer)`.
    pub fn spawn(cfg: &PtyConfig) -> io::Result<(Pty, File, File)> {
        unsafe {
            // Input pipe: we write to `in_w`, ConPTY reads from `in_r`.
            let (mut in_r, mut in_w) = (HANDLE::default(), HANDLE::default());
            let (mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default());
            CreatePipe(&mut in_r, &mut in_w, None, 0).map_err(win_err)?;
            if let Err(e) = CreatePipe(&mut out_r, &mut out_w, None, 0) {
                let _ = CloseHandle(in_r);
                let _ = CloseHandle(in_w);
                return Err(win_err(e));
            }
            let size = COORD { X: cfg.cols.max(1) as i16, Y: cfg.rows.max(1) as i16 };
            let hpc = CreatePseudoConsole(size, in_r, out_w, 0);
            // ConPTY duplicates the ends it needs.
            let _ = CloseHandle(in_r);
            let _ = CloseHandle(out_w);
            let hpc = match hpc {
                Ok(h) => h,
                Err(e) => {
                    let _ = CloseHandle(in_w);
                    let _ = CloseHandle(out_r);
                    return Err(win_err(e));
                }
            };
            let reader = File::from_raw_handle(out_r.0);
            let writer = File::from_raw_handle(in_w.0);

            match Self::create_process(hpc, cfg) {
                Ok((process, pid)) => Ok((Pty { hpc, process, pid, watch: None }, reader, writer)),
                Err(e) => {
                    ClosePseudoConsole(hpc);
                    Err(e)
                }
            }
        }
    }

    unsafe fn create_process(hpc: HPCON, cfg: &PtyConfig) -> io::Result<(HANDLE, u32)> {
        unsafe {
            let mut attr_size = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
            let mut attr_buf = vec![0u8; attr_size];
            let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(attrs), 1, None, &mut attr_size).map_err(win_err)?;
            let result = (|| {
                UpdateProcThreadAttribute(
                    attrs,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    Some(hpc.0 as *const c_void),
                    std::mem::size_of::<HPCON>(),
                    None,
                    None,
                )
                .map_err(win_err)?;

                let mut si = STARTUPINFOEXW::default();
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
                // Without this the child could inherit the parent's std
                // handles instead of the pseudo console's.
                si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
                si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
                si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
                si.lpAttributeList = attrs;

                let mut cmd = to_wide(&command_line(&cfg.program, &cfg.args));
                let cwd = cfg.cwd.as_ref().map(|p| to_wide(&p.to_string_lossy()));
                let mut pi = PROCESS_INFORMATION::default();
                CreateProcessW(
                    PCWSTR::null(),
                    Some(PWSTR(cmd.as_mut_ptr())),
                    None,
                    None,
                    false,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    None,
                    cwd.as_ref().map_or(PCWSTR::null(), |w| PCWSTR(w.as_ptr())),
                    &si.StartupInfo,
                    &mut pi,
                )
                .map_err(win_err)?;
                let _ = CloseHandle(pi.hThread);
                Ok((pi.hProcess, pi.dwProcessId))
            })();
            DeleteProcThreadAttributeList(attrs);
            result
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let size = COORD { X: cols.max(1) as i16, Y: rows.max(1) as i16 };
        unsafe { ResizePseudoConsole(self.hpc, size).map_err(win_err) }
    }

    /// Calls `callback(exit_code)` (from a system thread-pool thread) when
    /// the child exits. Can only be registered once.
    pub fn on_exit(&mut self, callback: impl FnOnce(u32) + Send + 'static) -> io::Result<()> {
        if self.watch.is_some() {
            return Err(io::Error::other("on_exit already registered"));
        }
        let ctx = Box::into_raw(Box::new(ExitCtx { process: self.process, callback: Some(Box::new(callback)) }));
        let mut wait = HANDLE::default();
        let r = unsafe {
            RegisterWaitForSingleObject(
                &mut wait,
                self.process,
                Some(exit_trampoline),
                Some(ctx as *const c_void),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        };
        match r {
            Ok(()) => {
                self.watch = Some(ExitWatch { wait, ctx });
                Ok(())
            }
            Err(e) => {
                drop(unsafe { Box::from_raw(ctx) });
                Err(win_err(e))
            }
        }
    }

    pub fn is_alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) != WAIT_OBJECT_0 }
    }

    pub fn kill(&self) {
        unsafe {
            let _ = TerminateProcess(self.process, 1);
        }
    }
}

unsafe extern "system" fn exit_trampoline(ctx: *mut c_void, _timed_out: bool) {
    let ctx = unsafe { &mut *(ctx as *mut ExitCtx) };
    let mut code = 0u32;
    unsafe {
        let _ = GetExitCodeProcess(ctx.process, &mut code);
    }
    if let Some(cb) = ctx.callback.take() {
        cb(code);
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            if let Some(w) = self.watch.take() {
                // Waits for an in-flight callback before freeing the context.
                let _ = UnregisterWaitEx(w.wait, Some(INVALID_HANDLE_VALUE));
                drop(Box::from_raw(w.ctx));
            }
            // Closes conhost/OpenConsole; the child gets CTRL_CLOSE_EVENT and
            // the reader sees EOF.
            ClosePseudoConsole(self.hpc);
            let _ = CloseHandle(self.process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn quoting() {
        assert_eq!(command_line("pwsh.exe", &["-NoLogo".into()]), "pwsh.exe -NoLogo");
        assert_eq!(command_line("C:\\Program Files\\x.exe", &[]), "\"C:\\Program Files\\x.exe\"");
        assert_eq!(command_line("a", &["say \"hi\"".into()]), "a \"say \\\"hi\\\"\"");
        assert_eq!(command_line("a", &["C:\\dir\\".into(), "".into()]), "a C:\\dir\\ \"\"");
        assert_eq!(command_line("a", &["x y\\".into()]), "a \"x y\\\\\"");
    }

    #[test]
    fn spawn_cmd_echo() {
        let cfg = PtyConfig {
            program: "cmd.exe".into(),
            args: vec!["/c".into(), "echo hello-pty".into()],
            cwd: None,
            cols: 80,
            rows: 24,
        };
        let (mut pty, mut reader, _writer) = Pty::spawn(&cfg).expect("spawn");
        let (tx, rx) = std::sync::mpsc::channel();
        pty.on_exit(move |code| tx.send(code).unwrap()).unwrap();
        let reader_thread = std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
                if String::from_utf8_lossy(&out).contains("hello-pty") {
                    break;
                }
            }
            out
        });
        let code = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("exit");
        assert_eq!(code, 0);
        drop(pty);
        let out = reader_thread.join().unwrap();
        assert!(String::from_utf8_lossy(&out).contains("hello-pty"));
    }
}
