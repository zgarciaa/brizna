//! Minimal ConPTY wrapper.
//!
//! `Pty::spawn` creates the pseudo console, launches the child and returns
//! the read/write ends as blocking `File`s (meant for one reader and one
//! writer thread per tab). Child-exit notification uses the system thread
//! pool (`RegisterWaitForSingleObject`), so it costs no dedicated thread.
//!
//! Two ConPTYs behind one table of function pointers: the one inbox in
//! Windows (`CreatePseudoConsole` and its family, with conhost), and
//! Windows Terminal's (`conpty.dll` with `OpenConsole.exe`), used when both
//! files sit next to the exe ([`Conpty`]).

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LoadLibraryExW};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, RegisterWaitForSingleObject, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UnregisterWaitEx, UpdateProcThreadAttribute, WT_EXECUTEONLYONCE,
    WaitForSingleObject,
};
use windows::core::{HRESULT, PCWSTR, PWSTR, s, w};

#[derive(Clone, Debug)]
pub struct PtyConfig {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Variables set for the child on top of this process's environment
    /// (empty: the child inherits it unchanged).
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// The ConPTY the child runs in.
    pub conpty: Conpty,
}

/// Which ConPTY to run a child in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Conpty {
    /// The bundled one when [`BUNDLED_FILES`] all sit next to the exe,
    /// else the inbox one.
    #[default]
    Auto,
    /// The one in Windows, whose host is the system's conhost.
    Inbox,
    /// Windows Terminal's `conpty.dll`, which starts the `OpenConsole.exe`
    /// beside it. Without the files, or when the DLL fails to load or to
    /// create a pseudo console, the inbox one is used instead (logged once):
    /// a terminal that cannot start a shell is worse than an old console
    /// host.
    Bundled,
}

/// The files of Windows Terminal's ConPTY, taken only from the exe's folder.
pub const BUNDLED_FILES: [&str; 2] = ["conpty.dll", "OpenConsole.exe"];

/// `PSEUDOCONSOLE_GLYPH_WIDTH_WCSWIDTH` (Windows Terminal's `conpty.h`):
/// OpenConsole lays text out one codepoint at a time with wcswidth's
/// widths, as `brizna-term` does, so the cursor does not drift from where
/// the shell put it. The inbox ConPTY lays text out that way already and
/// takes no such flag.
const GLYPH_WIDTH_WCSWIDTH: u32 = 0x10;

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HPCON);

/// One ConPTY's entry points.
struct Api {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
    /// Flags for `create`.
    flags: u32,
    kind: Conpty,
}

unsafe extern "system" fn inbox_create(
    size: COORD,
    input: HANDLE,
    output: HANDLE,
    flags: u32,
    hpc: *mut HPCON,
) -> HRESULT {
    match unsafe { CreatePseudoConsole(size, input, output, flags) } {
        Ok(h) => {
            unsafe { *hpc = h };
            HRESULT(0)
        }
        Err(e) => e.code(),
    }
}

unsafe extern "system" fn inbox_resize(hpc: HPCON, size: COORD) -> HRESULT {
    match unsafe { ResizePseudoConsole(hpc, size) } {
        Ok(()) => HRESULT(0),
        Err(e) => e.code(),
    }
}

unsafe extern "system" fn inbox_close(hpc: HPCON) {
    unsafe { ClosePseudoConsole(hpc) }
}

static INBOX: Api =
    Api { create: inbox_create, resize: inbox_resize, close: inbox_close, flags: 0, kind: Conpty::Inbox };

/// The exe's folder, where the bundled ConPTY's files must be.
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Whether every one of [`BUNDLED_FILES`] sits next to the exe.
pub fn bundled_present() -> bool {
    exe_dir().is_some_and(|d| BUNDLED_FILES.iter().all(|f| d.join(f).is_file()))
}

/// Loads `conpty.dll` from the exe's folder (never the current directory
/// or the PATH) and resolves its exports. The module stays loaded for the
/// rest of the process.
fn load_bundled() -> Result<Api, String> {
    if !bundled_present() {
        return Err(format!("{} not both next to the exe", BUNDLED_FILES.join(" and ")));
    }
    unsafe {
        let module = LoadLibraryExW(w!("conpty.dll"), None, LOAD_LIBRARY_SEARCH_APPLICATION_DIR)
            .map_err(|e| format!("conpty.dll: {}", e.message()))?;
        let missing = |name: &str| format!("conpty.dll has no {name}");
        let create =
            GetProcAddress(module, s!("ConptyCreatePseudoConsole")).ok_or(missing("ConptyCreatePseudoConsole"))?;
        let resize =
            GetProcAddress(module, s!("ConptyResizePseudoConsole")).ok_or(missing("ConptyResizePseudoConsole"))?;
        let close =
            GetProcAddress(module, s!("ConptyClosePseudoConsole")).ok_or(missing("ConptyClosePseudoConsole"))?;
        // The signatures of Windows Terminal's `conpty.h`.
        Ok(Api {
            create: std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFn>(create),
            resize: std::mem::transmute::<unsafe extern "system" fn() -> isize, ResizeFn>(resize),
            close: std::mem::transmute::<unsafe extern "system" fn() -> isize, CloseFn>(close),
            flags: GLYPH_WIDTH_WCSWIDTH,
            kind: Conpty::Bundled,
        })
    }
}

/// The bundled ConPTY, loaded on first use. When it cannot be used it
/// says why, once.
fn bundled() -> Option<&'static Api> {
    static BUNDLED: OnceLock<Option<Api>> = OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            load_bundled().map_err(|e| eprintln!("conpty: bundled ConPTY not used, {e}; using the inbox one")).ok()
        })
        .as_ref()
}

fn api(choice: Conpty) -> &'static Api {
    let bundled = match choice {
        Conpty::Inbox => None,
        // Files there but unusable are worth a line, no files are not.
        Conpty::Auto => bundled_present().then(bundled).flatten(),
        Conpty::Bundled => bundled(),
    };
    bundled.unwrap_or(&INBOX)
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
    api: &'static Api,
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

/// A `CreateProcessW` environment block: this process's variables with
/// `overrides` replacing or adding to them (names compare case-insensitively,
/// as Windows does), sorted by name, each `NAME=value\0`, then a final `\0`.
pub fn environment_block(overrides: &[(String, String)]) -> Vec<u16> {
    let upper = |s: &str| s.to_uppercase();
    let mut vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
        .filter(|(k, _)| !overrides.iter().any(|(o, _)| upper(o) == upper(k)))
        .collect();
    vars.extend(overrides.iter().cloned());
    vars.sort_by_cached_key(|(k, _)| upper(k));
    let mut block = Vec::new();
    for (k, v) in &vars {
        block.extend(k.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(v.encode_utf16());
        block.push(0);
    }
    if vars.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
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
            let mut api = api(cfg.conpty);
            let mut hpc = HPCON::default();
            let mut hr = (api.create)(size, in_r, out_w, api.flags, &mut hpc);
            if hr.is_err() && api.kind == Conpty::Bundled {
                eprintln!("conpty: the bundled ConPTY failed ({}), using the inbox one", hr.message());
                api = &INBOX;
                hr = (api.create)(size, in_r, out_w, api.flags, &mut hpc);
            }
            // ConPTY duplicates the ends it needs.
            let _ = CloseHandle(in_r);
            let _ = CloseHandle(out_w);
            if let Err(e) = hr.ok() {
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                return Err(win_err(e));
            }
            let reader = File::from_raw_handle(out_r.0);
            let writer = File::from_raw_handle(in_w.0);

            match Self::create_process(hpc, cfg) {
                Ok((process, pid)) => Ok((Pty { hpc, api, process, pid, watch: None }, reader, writer)),
                Err(e) => {
                    (api.close)(hpc);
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
                let env = (!cfg.env.is_empty()).then(|| environment_block(&cfg.env));
                let mut pi = PROCESS_INFORMATION::default();
                CreateProcessW(
                    PCWSTR::null(),
                    Some(PWSTR(cmd.as_mut_ptr())),
                    None,
                    None,
                    false,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    env.as_ref().map(|e| e.as_ptr().cast::<c_void>()),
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

    /// The ConPTY the child runs in: `Inbox` or `Bundled`, never `Auto`.
    pub fn conpty(&self) -> Conpty {
        self.api.kind
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let size = COORD { X: cols.max(1) as i16, Y: rows.max(1) as i16 };
        unsafe { (self.api.resize)(self.hpc, size).ok().map_err(win_err) }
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

unsafe extern "system" fn exit_trampoline(ctx: *mut c_void, _timed_out: u8) {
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
            (self.api.close)(self.hpc);
            let _ = CloseHandle(self.process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::time::{Duration, Instant};

    #[test]
    fn quoting() {
        assert_eq!(command_line("pwsh.exe", &["-NoLogo".into()]), "pwsh.exe -NoLogo");
        assert_eq!(command_line("C:\\Program Files\\x.exe", &[]), "\"C:\\Program Files\\x.exe\"");
        assert_eq!(command_line("a", &["say \"hi\"".into()]), "a \"say \\\"hi\\\"\"");
        assert_eq!(command_line("a", &["C:\\dir\\".into(), "".into()]), "a C:\\dir\\ \"\"");
        assert_eq!(command_line("a", &["x y\\".into()]), "a \"x y\\\\\"");
    }

    #[test]
    fn environment_overrides() {
        let block = environment_block(&[("Path".into(), "X".into()), ("BRIZNA_NEW".into(), "1".into())]);
        let text = String::from_utf16(&block).unwrap();
        assert!(text.ends_with("\0\0"));
        let vars: Vec<&str> = text.trim_end_matches('\0').split('\0').collect();
        // One PATH, the override, whatever case the inherited name had.
        let paths: Vec<_> = vars.iter().filter(|v| v.to_uppercase().starts_with("PATH=")).collect();
        assert_eq!(paths, [&"Path=X"]);
        assert!(vars.contains(&"BRIZNA_NEW=1"));
        let names: Vec<String> = vars.iter().map(|v| v.split('=').next().unwrap_or("").to_uppercase()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    /// Runs `program args` in `conpty` until it exits and its output holds
    /// `until`; returns the pty and the output.
    fn run(conpty: Conpty, program: &str, args: &[&str], env: &[(&str, &str)], until: &str) -> (Pty, String) {
        let cfg = PtyConfig {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: None,
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            cols: 80,
            rows: 24,
            conpty,
        };
        let (mut pty, mut reader, _writer) = Pty::spawn(&cfg).expect("spawn");
        let (tx, rx) = std::sync::mpsc::channel();
        pty.on_exit(move |code| tx.send(code).unwrap()).unwrap();
        let want = until.to_string();
        let reader_thread = std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
                if String::from_utf8_lossy(&out).contains(&want) {
                    break;
                }
            }
            out
        });
        let code = rx.recv_timeout(Duration::from_secs(20)).expect("exit");
        assert_eq!(code, 0);
        // The reader stops at `until`; the pty stays open until dropped.
        let end = Instant::now() + Duration::from_secs(5);
        while !reader_thread.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(reader_thread.is_finished(), "no {until:?} from {program}");
        let out = reader_thread.join().unwrap();
        (pty, String::from_utf8_lossy(&out).into_owned())
    }

    fn echo(conpty: Conpty) -> (Pty, String) {
        let args = ["/c", "echo hello-pty %BRIZNA_PTY_TEST%"];
        run(conpty, "cmd.exe", &args, &[("BRIZNA_PTY_TEST", "hello-env")], "hello-env")
    }

    #[test]
    fn spawn_cmd_echo() {
        let (pty, out) = echo(Conpty::Inbox);
        assert_eq!(pty.conpty(), Conpty::Inbox);
        assert!(out.contains("hello-pty hello-env"));
    }

    /// Copies the bundled ConPTY's files next to this test binary (under
    /// `target\<profile>\`) from the nearest folder above it that has them:
    /// `target\<profile>`, where `cargo xtask fetch-conpty` puts them. False
    /// when there is none.
    fn stage_bundled() -> bool {
        let here = exe_dir().unwrap();
        let has = |d: &Path| BUNDLED_FILES.iter().all(|f| d.join(f).is_file());
        if has(&here) {
            return true;
        }
        let Some(from) = here.ancestors().skip(1).find(|d| has(d)) else { return false };
        BUNDLED_FILES.iter().all(|f| std::fs::copy(from.join(f), here.join(f)).is_ok())
    }

    /// Held by the live tests that start shells: `children` sees those of
    /// every test of the process.
    static LIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The names of this process's child processes.
    fn children() -> Vec<String> {
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        };
        let me = std::process::id();
        let mut names = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                if e.th32ParentProcessID == me {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    names.push(String::from_utf16_lossy(&e.szExeFile[..len]));
                }
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        names
    }

    /// Needs `cargo xtask fetch-conpty` first. The echo through Windows
    /// Terminal's ConPTY, whose host is the OpenConsole beside the DLL (the
    /// DLL would fall back to conhost without it).
    #[test]
    #[ignore]
    fn live_bundled_echo() {
        let _live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(stage_bundled(), "run `cargo xtask fetch-conpty` first");
        let (pty, out) = echo(Conpty::Bundled);
        assert_eq!(pty.conpty(), Conpty::Bundled);
        assert!(out.contains("hello-pty hello-env"), "{out:?}");
        drop(pty);
        // The host while a shell runs: `Auto` takes the bundled one too,
        // `Inbox` does not.
        for (choice, host) in
            [(Conpty::Bundled, "OpenConsole.exe"), (Conpty::Auto, "OpenConsole.exe"), (Conpty::Inbox, "conhost.exe")]
        {
            let cfg = PtyConfig {
                program: "cmd.exe".into(),
                args: vec!["/k".into()],
                cwd: None,
                env: Vec::new(),
                cols: 80,
                rows: 24,
                conpty: choice,
            };
            let (pty, _reader, _writer) = Pty::spawn(&cfg).expect("spawn");
            std::thread::sleep(Duration::from_millis(500));
            let kids = children();
            let hosts: Vec<_> = kids
                .iter()
                .filter(|k| k.eq_ignore_ascii_case("OpenConsole.exe") || k.eq_ignore_ascii_case("conhost.exe"))
                .collect();
            assert!(hosts.len() == 1 && hosts[0].eq_ignore_ascii_case(host), "{choice:?}: {kids:?}");
            drop(pty);
        }
    }

    /// What `probe_child` writes, one line each: a label and the sequence.
    const PROBES: &[(&str, &str)] = &[
        ("sgr58-colon-rgb", "\x1b[4;58:2:255:0:0mA\x1b[0m"),
        ("sgr58-colon-rgb-cs", "\x1b[4;58:2::255:0:0mB\x1b[0m"),
        ("sgr58-colon-idx", "\x1b[4;58:5:1mC\x1b[0m"),
        ("sgr58-semi-idx", "\x1b[4;58;5;1mD\x1b[0m"),
        ("sgr58-semi-rgb", "\x1b[4;58;2;255;0;0mE\x1b[0m"),
        ("osc8-id", "\x1b]8;id=probe7;https://example.com/\x1b\\F\x1b]8;;\x1b\\"),
        ("osc133", "\x1b]133;A\x07G\x1b]133;D;0\x07"),
        ("osc7", "\x1b]7;file://host/C:/probe\x07H"),
        ("osc9-bel", "\x1b]9;probe one\x07J"),
        ("osc9-st", "\x1b]9;probe two\x1b\\K"),
        ("osc777", "\x1b]777;notify;probe;text\x07L"),
        ("osc9-progress", "\x1b]9;4;1;50\x07M"),
        ("bell", "N\x07O"),
        ("kitty-push", "\x1b[>1uI\x1b[<u"),
        ("deccolm", "\x1b[?40h\x1b[?3hJ\x1b[?3l"),
    ];

    /// The child of `live_probe`: with `BRIZNA_PROBE` set, writes every
    /// probe to its console with VT processing on, between `<label>{` and
    /// `}`, then `PROBE-END`. Without it, does nothing.
    #[test]
    fn probe_child() {
        use std::io::Write;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::Console::{
            CONSOLE_MODE, DISABLE_NEWLINE_AUTO_RETURN, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            GetConsoleMode, SetConsoleMode,
        };
        if std::env::var_os("BRIZNA_PROBE").is_none() {
            return;
        }
        let mut out = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$").unwrap();
        unsafe {
            let h = HANDLE(out.as_raw_handle());
            let mut mode = CONSOLE_MODE::default();
            GetConsoleMode(h, &mut mode).unwrap();
            let vt = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN;
            SetConsoleMode(h, mode | vt).unwrap();
        }
        for (label, seq) in PROBES {
            write!(out, "{label}{{{seq}}}\r\n").unwrap();
            out.flush().unwrap();
            // Each in its own frame: conhost paints at most 60 times a second.
            std::thread::sleep(Duration::from_millis(50));
        }
        write!(out, "PROBE-END\r\n").unwrap();
        out.flush().unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }

    /// `s` with escapes and controls visible.
    fn visible(s: &str) -> String {
        s.chars()
            .map(|c| match c {
                '\x1b' => "␛".to_string(),
                '\x07' => "␇".to_string(),
                c if c.is_control() => format!("\\x{:02x}", c as u32),
                c => c.to_string(),
            })
            .collect()
    }

    /// Where label `label`'s line starts in `out`: the label, then `{` or,
    /// when conhost moved a sequence ahead of the text, an escape or a BEL.
    fn label_at(out: &str, label: &str) -> Option<usize> {
        out.match_indices(label).map(|(i, _)| i).find(|&i| out[i + label.len()..].starts_with(['{', '\x1b', '\x07']))
    }

    /// The whole output of the probes through `conpty`, and each probe's
    /// line in it, without its label.
    fn probe(conpty: Conpty) -> (String, Vec<String>) {
        let me = std::env::current_exe().unwrap();
        let args = ["--exact", "tests::probe_child", "--test-threads=1", "--quiet"];
        let (pty, out) = run(conpty, &me.to_string_lossy(), &args, &[("BRIZNA_PROBE", "1")], "PROBE-END");
        assert_eq!(pty.conpty(), conpty);
        let lines = PROBES
            .iter()
            .enumerate()
            .map(|(n, (label, _))| {
                let Some(start) = label_at(&out, label) else { return "(not found)".to_string() };
                let next = PROBES.get(n + 1).and_then(|(l, _)| label_at(&out, l)).or_else(|| out.find("PROBE-END"));
                let end = next.filter(|&e| e > start).unwrap_or(out.len());
                out[start + label.len()..end].trim_end_matches("\r\n").to_string()
            })
            .collect();
        (out, lines)
    }

    /// Needs `cargo xtask fetch-conpty` first; run with `--nocapture`.
    /// Prints what each ConPTY makes of the probes, and checks that both
    /// pass the shell integration's OSC 133 and OSC 7 through untouched, and
    /// what gives a notice: OSC 9, OSC 777 and BEL.
    /// The inbox one paints a frame at a time and may move a sequence it
    /// passes through ahead of the text written before it.
    #[test]
    #[ignore]
    fn live_probe() {
        let _live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(stage_bundled(), "run `cargo xtask fetch-conpty` first");
        let (inbox_out, inbox) = probe(Conpty::Inbox);
        let (bundled_out, bundled) = probe(Conpty::Bundled);
        for ((label, seq), (a, b)) in PROBES.iter().zip(inbox.iter().zip(&bundled)) {
            println!("{label}\n  sent     {}\n  inbox    {}\n  bundled  {}", visible(seq), visible(a), visible(b));
        }
        for out in [&inbox_out, &bundled_out] {
            for seq in ["\x1b]133;A\x07", "\x1b]133;D;0\x07", "\x1b]7;file://host/C:/probe\x07"] {
                assert!(out.contains(seq), "no {} in {}", visible(seq), visible(out));
            }
            // Either end of an OSC will do.
            for osc in ["\x1b]9;probe one", "\x1b]9;probe two", "\x1b]777;notify;probe;text", "\x1b]9;4;1;50"] {
                let ends = ["\x07", "\x1b\\"].iter().any(|e| out.contains(&format!("{osc}{e}")));
                assert!(ends, "no {} in {}", visible(osc), visible(out));
            }
        }
        // A BEL that is not the end of an OSC.
        let bel = PROBES.iter().position(|(l, _)| *l == "bell").unwrap();
        for lines in [&inbox, &bundled] {
            assert!(lines[bel].contains('\x07') && !lines[bel].contains("\x1b]"), "{}", visible(&lines[bel]));
        }
    }
}
