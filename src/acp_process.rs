//! An ACP agent as a child process of FashionCraft's own. Its stdout is read and parsed on a
//! thread of its own and wakes the window through a closure; its stdin takes the app's requests;
//! [`AgentProcess::stop`] ends the whole tree (the adapter, its Pi, Pi's `fashioncraft-cli mcp`),
//! politely when it can. The agent runs in a process group of its own, so that a signal reaches
//! Pi and the MCP server too. No egui here: the window passes the wake closure and decides when
//! it may block.
//!
//! ```text
//! window thread ──(send)──> stdin ──> agent (adapter) ──> pi ──> fashioncraft-cli mcp
//! reader thread  <──(poll)── stdout ──┘   each line parsed, then the window is woken
//! ```

use crate::acp::{self, Incoming};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A line over this is not a frame: dropped, and reading resumes at the next newline.
pub const MAX_LINE: usize = 8 << 20;
/// How long the agent has to end once its stdin is closed: an ACP agent ends at end of input and
/// takes its own children with it.
pub const EOF_GRACE: Duration = Duration::from_secs(3);
/// How long it then has after TERM before KILL.
pub const TERM_GRACE: Duration = Duration::from_secs(2);
/// Lines of stderr kept to explain a failed start.
const STDERR_LINES: usize = 40;
/// How often a thread that waits looks again.
const TICK: Duration = Duration::from_millis(25);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What the window reads from [`AgentProcess::poll`].
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Parsed(Incoming),
    /// A line over [`MAX_LINE`]: not a frame. (A line that is not JSON is dropped without a word:
    /// a diagnostic is not a frame either.)
    Dropped,
    /// The agent ended; before it comes, each poll gives the process its time and, once stdout
    /// has ended, the next signal when it is due.
    Exited(Exit),
}

/// What the reader thread hands the window.
#[derive(Clone, Debug, PartialEq)]
enum FromAgent {
    Parsed(Incoming),
    Dropped,
    /// The agent's stdout ended: it is exiting.
    Eof,
}

/// How the agent ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    pub success: bool,
    pub code: Option<i32>,
    /// On Unix, the signal that ended it.
    pub signal: Option<i32>,
    /// The last lines it wrote on stderr.
    pub stderr_tail: Vec<String>,
}

impl Exit {
    fn from_status(status: &ExitStatus, stderr_tail: Vec<String>) -> Self {
        #[cfg(unix)]
        let signal = {
            use std::os::unix::process::ExitStatusExt;
            status.signal()
        };
        #[cfg(not(unix))]
        let signal = None;
        Self {
            success: status.success(),
            code: status.code(),
            signal,
            stderr_tail,
        }
    }

    /// What happened, for the conversation.
    pub fn explain(&self) -> String {
        let how = if let Some(signal) = self.signal {
            format!("killed by signal {signal}")
        } else {
            match self.code {
                Some(code) => format!("with exit code {code}"),
                None => "without an exit code".to_owned(),
            }
        };
        let tail = self
            .stderr_tail
            .iter()
            .rev()
            .take(8)
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        if self.success {
            format!("The agent ended ({how}).")
        } else if tail.trim().is_empty() {
            format!("The agent ended {how}.")
        } else {
            format!("The agent ended {how}:\n{tail}")
        }
    }
}

/// The agent's process: started by the window, read on a thread, stopped as a tree.
pub struct AgentProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    messages: Receiver<FromAgent>,
    stderr_tail: Arc<Mutex<Vec<String>>>,
    /// Unix: the process group's id, which is the agent's own pid (`process_group(0)`).
    group: Option<u32>,
    /// When stdout ended.
    eof: Option<Instant>,
    /// When TERM was sent.
    termed: Option<Instant>,
    exit: Option<Exit>,
}

impl AgentProcess {
    /// Starts `command` with pipes for its protocol. The command's program, arguments, working
    /// folder and environment are the caller's. `wake` runs on the reader thread after every
    /// message: the window requests a repaint there (its own coalescing).
    pub fn spawn(mut command: Command, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console of its own. A new process group would change how Ctrl+C reaches it,
            // and `taskkill /T` needs none.
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command
            .spawn()
            .map_err(|e| format!("Could not start the agent: {e}"))?;
        let mut child: Result<Child, String> = Ok(child);
        let stdin = child.as_mut().ok().and_then(|c| c.stdin.take());
        let stdout = child.as_mut().ok().and_then(|c| c.stdout.take());
        let stderr = child.as_mut().ok().and_then(|c| c.stderr.take());
        let (stdin, stdout, stderr) = match (stdin, stdout, stderr) {
            (Some(stdin), Some(stdout), Some(stderr)) => (stdin, stdout, stderr),
            _ => return Err("The agent was started without its pipes".into()),
        };
        let (sender, messages) = mpsc::channel();
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let reader = {
            let wake = wake.clone();
            thread("acp-reader", move || read_frames(stdout, sender, wake))
        };
        let stderr_thread = {
            let tail = stderr_tail.clone();
            thread("acp-stderr", move || keep_stderr_tail(stderr, tail))
        };
        let threads = reader.and_then(|reader| stderr_thread.map(|stderr| (reader, stderr)));
        if let Err(error) = threads {
            // No thread to read it: end it now rather than leave it running unread.
            if let Ok(mut child) = child {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(format!(
                "Could not start the agent's reader thread: {error}"
            ));
        }
        // The threads end by themselves when the agent's pipes close; their handles are not kept.
        let child = child.expect("the child was started");
        #[cfg(unix)]
        let group = Some(child.id());
        #[cfg(not(unix))]
        let group = None;
        Ok(Self {
            child,
            stdin: Some(stdin),
            messages,
            stderr_tail,
            group,
            eof: None,
            termed: None,
            exit: None,
        })
    }

    /// The agent's pid.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    /// Whether its end was reported.
    pub fn exited(&self) -> bool {
        self.exit.is_some()
    }
    pub fn exit(&self) -> Option<&Exit> {
        self.exit.as_ref()
    }

    /// One request to the agent.
    pub fn send(&mut self, request: &Value) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("The agent is no longer running".into());
        };
        let mut text = serde_json::to_string(request).map_err(|e| e.to_string())?;
        text.push('\n');
        stdin
            .write_all(text.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|_| "The agent is no longer running".to_owned())
    }

    /// What arrived since the last call. Never blocks: once stdout has ended, each call gives the
    /// process [`EOF_GRACE`] to exit on its own from then, then sends TERM, and KILL after
    /// [`TERM_GRACE`] — one step per call, each when it is due.
    pub fn poll(&mut self) -> Option<Message> {
        if self.exit.is_some() {
            return None;
        }
        match self.messages.try_recv() {
            Ok(FromAgent::Parsed(incoming)) => Some(Message::Parsed(incoming)),
            Ok(FromAgent::Dropped) => Some(Message::Dropped),
            Ok(FromAgent::Eof) | Err(TryRecvError::Disconnected) => {
                self.eof.get_or_insert_with(Instant::now);
                self.settle()
            }
            Err(TryRecvError::Empty) => {
                if self.eof.is_some() {
                    self.settle()
                } else {
                    None
                }
            }
        }
    }

    /// After stdout ended: the agent's exit when it has one, the next signal when it is due.
    fn settle(&mut self) -> Option<Message> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(Message::Exited(self.record(&status))),
            Ok(None) => {
                let now = Instant::now();
                let eof = self.eof.unwrap_or(now);
                match self.termed {
                    None if now - eof >= EOF_GRACE => {
                        self.signal(false);
                        self.termed = Some(now);
                    }
                    Some(at) if now - at >= TERM_GRACE => self.signal(true),
                    _ => {}
                }
                None
            }
            Err(e) => Some(Message::Exited(self.record_error(e))),
        }
    }

    fn record(&mut self, status: &ExitStatus) -> Exit {
        let exit = Exit::from_status(status, self.stderr_tail());
        self.exit = Some(exit.clone());
        exit
    }

    fn record_error(&mut self, error: std::io::Error) -> Exit {
        let exit = Exit {
            success: false,
            code: None,
            signal: None,
            stderr_tail: vec![error.to_string()],
        };
        self.exit = Some(exit.clone());
        exit
    }

    /// The last lines the agent wrote on stderr.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Closes the agent's stdin: an ACP agent ends at end of input.
    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Ends the agent and everything it started. Its stdin closes first; an agent that ends
    /// there is given [`EOF_GRACE`]; then its process group gets TERM, and KILL after
    /// [`TERM_GRACE`]. Blocks until the agent is gone: call it where that is allowed (quitting,
    /// a thread of the window's), not in a frame that draws. Dropping the process without
    /// stopping it kills the group instead.
    pub fn stop(mut self) -> Exit {
        self.close_stdin();
        if let Some(exit) = self.wait_end(EOF_GRACE) {
            return exit;
        }
        self.signal(false);
        if let Some(exit) = self.wait_end(TERM_GRACE) {
            return exit;
        }
        self.signal(true);
        match self.child.wait() {
            Ok(status) => self.record(&status),
            Err(e) => self.record_error(e),
        }
    }

    /// Begins ending the agent without blocking: its stdin closes now (an ACP agent ends at
    /// end of input and takes its children with it), and the rest of [`AgentProcess::stop`]
    /// runs on a thread of its own, whose handle is returned to be joined when there is time.
    /// Dropping the handle does not stop the ending.
    pub fn begin_stop(mut self) -> std::io::Result<JoinHandle<Exit>> {
        self.close_stdin();
        std::thread::Builder::new()
            .name("acp-stop".into())
            .spawn(move || self.finish_stop())
    }

    /// [`AgentProcess::stop`] once the stdin is closed.
    fn finish_stop(mut self) -> Exit {
        if let Some(exit) = self.wait_end(EOF_GRACE) {
            return exit;
        }
        self.signal(false);
        if let Some(exit) = self.wait_end(TERM_GRACE) {
            return exit;
        }
        self.signal(true);
        match self.child.wait() {
            Ok(status) => self.record(&status),
            Err(e) => self.record_error(e),
        }
    }

    fn wait_end(&mut self, grace: Duration) -> Option<Exit> {
        let until = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(self.record(&status)),
                Ok(None) => {}
                Err(e) => return Some(self.record_error(e)),
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(TICK);
        }
    }

    /// Signals the whole tree: TERM, or KILL.
    fn signal(&self, kill: bool) {
        #[cfg(unix)]
        {
            let Some(group) = self.group.and_then(|g| i32::try_from(g).ok()) else {
                return;
            };
            if group <= 1 {
                return;
            }
            // SAFETY: `killpg` only queues a signal. The group is the agent's own, made by
            // `process_group(0)` when it started, so the signal cannot reach a process of ours.
            unsafe {
                libc::killpg(group, if kill { libc::SIGKILL } else { libc::SIGTERM });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // `taskkill /T` ends the tree: the adapter, Pi, the MCP server.
            let _ = Command::new("taskkill")
                .args(["/PID", &self.child.id().to_string(), "/T"])
                .args(kill.then_some("/F"))
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

// --------------------------------------------------------------------------- finding the programs

/// Where the adapter lives in the app: beside the executable, as the packages ship it; in the
/// repository during development.
pub const ADAPTER: &str = "agent-pi/acp/fashioncraft-acp.mjs";

/// What the Pi agent needs to run: node (it runs the adapter), pi, the adapter, and this app's
/// `fashioncraft-cli` (the agent's tools, handed to it at `session/new`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Programs {
    pub node: PathBuf,
    pub pi: PathBuf,
    pub adapter: PathBuf,
    /// The program that serves `fashioncraft-cli mcp`.
    pub cli: PathBuf,
    /// Its arguments before `mcp` (an AppImage runs it as `<AppImage> cli mcp`).
    pub cli_args: Vec<String>,
}

/// Folders a desktop app's PATH often misses, where the programs are installed.
fn usual_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        // nvm keeps a folder per Node version: the highest is the one in use.
        let nvm = home.join(".nvm/versions/node");
        let mut versions: Vec<_> = std::fs::read_dir(&nvm)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|e| {
                        e.path()
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();
        versions.sort_by_key(|a| version_key(a));
        for version in versions.into_iter().rev() {
            folders.push(nvm.join(version).join("bin"));
        }
        for folder in [".volta/bin", ".bun/bin", ".local/bin"] {
            folders.push(home.join(folder));
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        folders.push(PathBuf::from(appdata).join("npm"));
    }
    folders.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    folders
}

/// Orders version folder names by their numbers ("v22.14.0" before "v23.1.0").
fn version_key(name: &str) -> Vec<u64> {
    name.trim_start_matches('v')
        .split(['.', '-'])
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Finds `name` on `path` (a `PATH` value) and in `folders`, as a program that can be started:
/// `name`, or on Windows `name.exe` and `name.cmd` (npm's shims).
pub fn find_program(
    name: &str,
    path: Option<&std::ffi::OsStr>,
    folders: &[std::path::PathBuf],
) -> Option<std::path::PathBuf> {
    let candidates = |folder: &std::path::Path| -> Vec<std::path::PathBuf> {
        let mut names = vec![std::path::PathBuf::from(name)];
        if cfg!(windows) {
            names.push(format!("{name}.exe").into());
            names.push(format!("{name}.cmd").into());
        }
        names.into_iter().map(|n| folder.join(n)).collect()
    };
    path.into_iter()
        .flat_map(std::env::split_paths)
        .chain(folders.iter().cloned())
        .flat_map(|folder| candidates(&folder))
        .find(|program| program.is_file() && runnable(program))
}

/// Whether a program can be started: on Unix a file named `node` without a permission to run
/// it is not the program.
fn runnable(program: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(program).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Finds `name` on the app's PATH and in the usual folders.
pub fn find_usual(name: &str) -> Option<std::path::PathBuf> {
    find_program(name, std::env::var_os("PATH").as_deref(), &usual_folders())
}

/// This app's `fashioncraft-cli` as an MCP server: the file beside the executable, or the
/// AppImage itself (`<AppImage> cli mcp`).
fn cli_server() -> Option<(std::path::PathBuf, Vec<String>)> {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        return Some((appimage.into(), vec!["cli".into()]));
    }
    let name = if cfg!(windows) {
        "fashioncraft-cli.exe"
    } else {
        "fashioncraft-cli"
    };
    let cli = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))?;
    cli.is_file().then_some((cli, Vec::new()))
}

/// The adapter: `FASHIONCRAFT_ACP_ADAPTER` names it; else beside the executable; else the
/// repository's (a development run).
fn adapter() -> Option<std::path::PathBuf> {
    if let Some(named) = std::env::var_os("FASHIONCRAFT_ACP_ADAPTER") {
        let named = PathBuf::from(named);
        if named.is_file() {
            return Some(named);
        }
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(ADAPTER)));
    // A development run finds the repository's; a released binary does not carry its path.
    let repository = cfg!(debug_assertions)
        .then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(ADAPTER))
        .filter(|p| p.is_file());
    beside.filter(|p| p.is_file()).or(repository)
}

/// How long a lookup of the programs stands: the panel asks every frame it is shown.
const PROGRAMS_TTL: Duration = std::time::Duration::from_secs(5);
static PROGRAMS: std::sync::Mutex<Option<(Instant, Result<Programs, String>)>> =
    std::sync::Mutex::new(None);

/// [`programs`](programs), looked for again at most every few seconds: the panel asks each frame.
pub fn programs_cached() -> Result<Programs, String> {
    let mut cached = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, found)) = cached.as_ref()
        && at.elapsed() < PROGRAMS_TTL
    {
        return found.clone();
    }
    let found = programs();
    *cached = Some((Instant::now(), found.clone()));
    found
}

/// The programs the Pi agent needs, or what is missing and where to get it.
pub fn programs() -> Result<Programs, String> {
    let node = find_usual("node").ok_or_else(|| {
        "Node.js was not found. Pi needs it: install Node 22 or newer (https://nodejs.org), then \
         restart FashionCraft."
            .to_owned()
    })?;
    let pi = find_usual("pi").ok_or_else(|| {
        "Pi was not found. Install it (npm install -g @earendil-works/pi-coding-agent), sign in \
         to a model, then restart FashionCraft."
            .to_owned()
    })?;
    let adapter = adapter().ok_or_else(|| {
        "FashionCraft's Pi adapter (agent-pi/) was not found next to the app. Reinstall \
         FashionCraft, or set FASHIONCRAFT_ACP_ADAPTER to fashioncraft-acp.mjs."
            .to_owned()
    })?;
    let (cli, cli_args) = cli_server().ok_or_else(|| {
        "fashioncraft-cli was not found next to the app: it serves the agent's tools. Reinstall \
         FashionCraft."
            .to_owned()
    })?;
    Ok(Programs {
        node,
        pi,
        adapter,
        cli,
        cli_args,
    })
}

/// What is missing for the Pi agent, if anything (for the Assistant's connection settings).
pub fn missing_programs() -> Option<String> {
    programs_cached().err()
}

/// Prepares the adapter's isolated Pi folder: the person's Pi logins, models and default model
/// go into it (never their packages, extensions or settings beyond the default), each only
/// when it is not there already. Returns what was copied. `user_pi` is the person's own Pi
/// folder (`~/.pi/agent`).
pub fn setup_agent_dir(
    dir: &std::path::Path,
    user_pi: &std::path::Path,
) -> Result<Vec<&'static str>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let private = |path: &std::path::Path| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        let _ = path;
    };
    let mut copied = Vec::new();
    for name in ["models.json", "models-store.json", "auth.json"] {
        let from = user_pi.join(name);
        let to = dir.join(name);
        if to.exists() || !from.is_file() {
            continue;
        }
        std::fs::copy(&from, &to)
            .map_err(|e| format!("Could not copy {name} into {}: {e}", dir.display()))?;
        private(&to);
        copied.push(name);
    }
    // Without a default of its own, Pi answers with the first provider it holds a login for.
    let settings = dir.join("settings.json");
    if !settings.exists()
        && let Ok(theirs) = std::fs::read_to_string(user_pi.join("settings.json"))
        && let Ok(theirs) = serde_json::from_str::<serde_json::Value>(&theirs)
    {
        let provider = theirs["defaultProvider"].as_str().unwrap_or("");
        let model = theirs["defaultModel"].as_str().unwrap_or("");
        if !provider.is_empty() && !model.is_empty() {
            let ours = serde_json::json!({"defaultProvider": provider, "defaultModel": model});
            std::fs::write(
                &settings,
                serde_json::to_string_pretty(&ours).unwrap_or_default(),
            )
            .map_err(|e| e.to_string())?;
            private(&settings);
            copied.push("settings.json (default model)");
        }
    }
    Ok(copied)
}

impl Drop for AgentProcess {
    /// Never leaves the agent running: one that was not stopped gets KILL for its group.
    fn drop(&mut self) {
        self.close_stdin();
        if self.exit.is_none() {
            self.signal(true);
            let _ = self.child.wait();
        }
    }
}

fn thread(name: &str, run: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(run)
}

/// Reads the agent's stdout to its end: each line under [`MAX_LINE`] is parsed and handed over,
/// anything else is dropped without a word; then the window is told the stream ended.
fn read_frames(
    stdout: ChildStdout,
    sender: mpsc::Sender<FromAgent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line: Vec<u8> = Vec::new();
    let mut too_long = false;
    let mut chunk = [0u8; 64 << 10];
    let deliver = |line: &mut Vec<u8>, too_long: &mut bool, wake: &Arc<dyn Fn() + Send + Sync>| {
        let message = if *too_long {
            FromAgent::Dropped
        } else if let Some(incoming) = acp::parse(&String::from_utf8_lossy(line)) {
            FromAgent::Parsed(incoming)
        } else {
            line.clear();
            *too_long = false;
            return;
        };
        line.clear();
        *too_long = false;
        let _ = sender.send(message);
        wake();
    };
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        let buf = &chunk[..read];
        let mut start = 0;
        while let Some(newline) = buf[start..].iter().position(|&b| b == b'\n') {
            let end = start + newline;
            feed(&mut line, &mut too_long, &buf[start..end]);
            deliver(&mut line, &mut too_long, &wake);
            start = end + 1;
        }
        feed(&mut line, &mut too_long, &buf[start..]);
    }
    if !line.is_empty() {
        deliver(&mut line, &mut too_long, &wake);
    }
    let _ = sender.send(FromAgent::Eof);
    wake();
}

/// Adds `piece` to the line under way, marking it too long past [`MAX_LINE`] (kept empty then).
fn feed(line: &mut Vec<u8>, too_long: &mut bool, piece: &[u8]) {
    if *too_long {
        return;
    }
    if line.len() + piece.len() > MAX_LINE {
        line.clear();
        *too_long = true;
        return;
    }
    line.extend_from_slice(piece);
}

/// Keeps the last [`STDERR_LINES`] lines of the agent's stderr.
fn keep_stderr_tail(stderr: std::process::ChildStderr, tail: Arc<Mutex<Vec<String>>>) {
    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
        let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        if tail.len() >= STDERR_LINES {
            tail.remove(0);
        }
        tail.push(line);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Which role the test binary plays as its own child (`child_role`).
    const CHILD: &str = "FASHIONCRAFT_ACP_TEST_CHILD";
    /// Set on a helper the child starts: it ignores TERM and never ends.
    const HELPER: &str = "FASHIONCRAFT_ACP_TEST_HELPER";
    /// Where the helper writes its pid.
    const PID_FILE: &str = "FASHIONCRAFT_ACP_TEST_PID_FILE";

    /// A scripted agent that speaks ACP: answers every request, says one thing, ends at EOF and
    /// takes its helper with it, as Pi does.
    fn polite() -> ! {
        let mut helper = spawn_helper();
        let stdin = std::io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        let mut line = String::new();
        let mut first = true;
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let mut out = std::io::stdout().lock();
            if let Some(id) = message.get("id") {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true}})
                );
            }
            if first {
                first = false;
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s", "update": {
                        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hello from the agent"}}}})
                );
            }
            let _ = out.flush();
        }
        unsafe {
            libc::kill(helper.id() as i32, libc::SIGKILL);
        }
        let _ = helper.wait();
        std::process::exit(0)
    }

    /// A scripted agent that neither reads its stdin nor heeds TERM, with a helper of the same
    /// temper: only a KILL for the group ends it.
    #[expect(
        clippy::zombie_processes,
        reason = "the helper is meant to outlive this process: the test ends the group"
    )]
    fn deaf() -> ! {
        let _helper = spawn_helper();
        ignore_term();
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// Writes a line past [`MAX_LINE`], then answers requests: the line must be dropped, the
    /// answers kept.
    fn noisy() -> ! {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", "x".repeat(MAX_LINE + 10));
        let _ = writeln!(out, "a diagnostic is not a frame");
        let _ = out.flush();
        let stdin = std::io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && let Some(id) = message.get("id")
            {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true}})
                );
                let _ = out.flush();
            }
        }
        std::process::exit(0)
    }

    fn ignore_term() {
        // SAFETY: `signal` only changes this process's disposition for SIGTERM.
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
    }

    /// Starts this test binary again as a helper: it writes its pid and never ends.
    fn spawn_helper() -> Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "acp_process::tests::child_role", "--nocapture"])
            .env(HELPER, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the helper starts")
    }

    fn helper() -> ! {
        ignore_term();
        if let Some(file) = std::env::var_os(PID_FILE) {
            let _ = std::fs::write(file, std::process::id().to_string());
        }
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// The test binary as the scripted agent `mode`.
    fn agent(mode: &str, pid_file: &std::path::Path) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "acp_process::tests::child_role", "--nocapture"])
            .env(CHILD, mode)
            .env(PID_FILE, pid_file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn spawn(mode: &str, pid_file: &std::path::Path, wakes: Arc<AtomicUsize>) -> AgentProcess {
        AgentProcess::spawn(
            agent(mode, pid_file),
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .unwrap_or_else(|error| panic!("the agent does not start: {error}"))
    }

    /// The helper's pid, once it wrote it.
    fn helper_pid(pid_file: &std::path::Path) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(text) = std::fs::read_to_string(pid_file)
                && let Ok(pid) = text.trim().parse::<i32>()
            {
                return pid;
            }
            assert!(Instant::now() < deadline, "the helper never wrote its pid");
            std::thread::sleep(TICK);
        }
    }

    /// Whether a process still exists (zombies included), asked directly.
    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 checks for the process without touching it.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// Waits until the process is gone; false if it is still there.
    fn gone(pid: i32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        while alive(pid) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(TICK);
        }
        true
    }

    fn poll_until(
        process: &mut AgentProcess,
        mut done: impl FnMut(&Message) -> bool,
    ) -> Vec<Message> {
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            match process.poll() {
                Some(message) => {
                    let stop = done(&message);
                    got.push(message);
                    if stop {
                        return got;
                    }
                }
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        got
    }

    /// The roles the test binary plays when it is its own child (selected by `CHILD`/`HELPER`).
    /// As a test of its own, it does nothing.
    #[test]
    fn child_role() {
        if std::env::var_os(HELPER).is_some() {
            helper();
        }
        if let Ok(mode) = std::env::var(CHILD) {
            match mode.as_str() {
                "polite" => polite(),
                "deaf" => deaf(),
                "noisy" => noisy(),
                _ => {}
            }
        }
    }

    #[test]
    fn a_polite_agent_is_read_parsed_and_ends_at_the_close_of_its_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let wakes = Arc::new(AtomicUsize::new(0));
        let mut process = spawn("polite", &pid_file, wakes.clone());
        process
            .send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}))
            .expect("the request goes");
        let got = poll_until(&mut process, |m| {
            matches!(m, Message::Parsed(Incoming::Text { .. }))
        });
        assert_eq!(
            got,
            vec![
                Message::Parsed(Incoming::Reply {
                    id: 1,
                    result: Ok(json!({"ok": true}))
                }),
                Message::Parsed(Incoming::Text {
                    thought: false,
                    text: "hello from the agent".into()
                }),
            ],
            "the harness's own lines on stdout are not frames"
        );
        assert!(
            wakes.load(Ordering::SeqCst) >= 2,
            "the window is woken per message"
        );
        let helper = helper_pid(&pid_file);
        assert!(alive(helper));
        assert!(!process.exited());
        let agent = process.pid() as i32;

        let started = Instant::now();
        let exit = process.stop();
        assert!(exit.success, "{}", exit.explain());
        assert_eq!(exit.code, Some(0));
        assert!(
            started.elapsed() < EOF_GRACE,
            "a polite agent ends at EOF: {:?}",
            started.elapsed()
        );
        assert!(gone(helper), "it takes its helper with it, as Pi does");
        assert!(gone(agent));
    }

    #[test]
    fn a_deaf_agent_and_its_helper_end_with_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let process = spawn("deaf", &pid_file, Arc::new(AtomicUsize::new(0)));
        let helper = helper_pid(&pid_file);
        let agent = process.pid() as i32;
        assert!(alive(agent) && alive(helper));

        let started = Instant::now();
        let exit = process.stop();
        let took = started.elapsed();
        assert!(!exit.success, "ended by KILL: {}", exit.explain());
        assert_eq!(exit.signal, Some(libc::SIGKILL));
        assert!(
            took >= EOF_GRACE + TERM_GRACE - Duration::from_millis(100),
            "both graces were given: {took:?}"
        );
        assert!(gone(agent), "the agent is gone");
        assert!(
            gone(helper),
            "and so is the helper it started: the signal reached the group"
        );
    }

    #[test]
    fn a_line_past_the_cap_is_dropped_and_the_rest_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let mut process = spawn("noisy", &pid_file, Arc::new(AtomicUsize::new(0)));
        process
            .send(&json!({"jsonrpc": "2.0", "id": 4, "method": "ping"}))
            .unwrap();
        let got = poll_until(&mut process, |m| {
            matches!(m, Message::Parsed(Incoming::Reply { id: 4, .. }))
        });
        assert_eq!(
            got,
            vec![
                Message::Dropped,
                Message::Parsed(Incoming::Reply {
                    id: 4,
                    result: Ok(json!({"ok": true}))
                })
            ],
            "the oversized line counts once, the diagnostic not at all"
        );
        let exit = process.stop();
        assert!(exit.success, "{}", exit.explain());
    }

    #[test]
    fn dropping_an_agent_that_was_not_stopped_kills_its_group() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let process = spawn("deaf", &pid_file, Arc::new(AtomicUsize::new(0)));
        let helper = helper_pid(&pid_file);
        let agent = process.pid() as i32;
        let started = Instant::now();
        drop(process);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "drop does not wait for a grace"
        );
        assert!(gone(agent) && gone(helper));
    }

    #[test]
    fn a_command_that_cannot_start_is_said_not_hidden() {
        let mut command = Command::new("/nonexistent/fashioncraft-acp");
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let error = AgentProcess::spawn(command, Arc::new(|| {}))
            .err()
            .expect("a program that does not exist cannot start");
        assert!(error.starts_with("Could not start the agent"), "{error}");
    }

    #[test]
    fn a_program_without_the_permission_to_run_is_not_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let dead = dir.path().join("node");
        std::fs::write(&dead, "#!/bin/sh\n").unwrap();
        assert_eq!(
            find_program("node", None, &[dir.path().to_path_buf()]),
            None,
            "not runnable"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dead, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                find_program("node", None, &[dir.path().to_path_buf()]),
                Some(dead)
            );
        }
    }

    #[test]
    fn the_agents_folder_takes_the_logins_and_the_default_model_never_the_packages() {
        let root = tempfile::tempdir().unwrap();
        let user_pi = root.path().join("pi").join("agent");
        std::fs::create_dir_all(&user_pi).unwrap();
        std::fs::write(user_pi.join("models.json"), "{\"providers\":{}}").unwrap();
        std::fs::write(
            user_pi.join("auth.json"),
            "{\"secret\":\"not-a-real-token\"}",
        )
        .unwrap();
        std::fs::write(user_pi.join("settings.json"), r#"{"defaultProvider":"zai","defaultModel":"glm-x","packages":["npm:pi-mesh-extension"]}"#).unwrap();
        let dir = root.path().join("session").join("pi-agent");
        let copied = setup_agent_dir(&dir, &user_pi).unwrap();
        assert_eq!(
            copied,
            ["models.json", "auth.json", "settings.json (default model)"],
            "models-store.json was not there to take"
        );
        let settings: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            settings,
            serde_json::json!({"defaultProvider": "zai", "defaultModel": "glm-x"}),
            "the default, never the packages"
        );
        assert!(!dir.join("packages.json").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(dir.join("auth.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        // A second time takes nothing: what is there stays.
        assert!(setup_agent_dir(&dir, &user_pi).unwrap().is_empty());
        // Without a default in the person's settings, none is written.
        let bare = root.path().join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::write(bare.join("auth.json"), "{}").unwrap();
        let other = root.path().join("other");
        assert_eq!(setup_agent_dir(&other, &bare).unwrap(), ["auth.json"]);
        assert!(!other.join("settings.json").exists());
    }

    #[test]
    fn an_exit_is_explained_with_its_signal_or_stderr() {
        let exit = Exit {
            success: false,
            code: None,
            signal: Some(9),
            stderr_tail: vec![],
        };
        assert_eq!(exit.explain(), "The agent ended killed by signal 9.");
        let exit = Exit {
            success: false,
            code: Some(1),
            signal: None,
            stderr_tail: vec!["node: bad option".into()],
        };
        assert_eq!(
            exit.explain(),
            "The agent ended with exit code 1:\nnode: bad option"
        );
        let exit = Exit {
            success: true,
            code: Some(0),
            signal: None,
            stderr_tail: vec![],
        };
        assert_eq!(exit.explain(), "The agent ended (with exit code 0).");
        let mut process = spawn(
            "deaf",
            std::path::Path::new("/nonexistent"),
            Arc::new(AtomicUsize::new(0)),
        );
        assert!(process.poll().is_none(), "nothing to report while it runs");
        let exit = process.stop();
        assert!(!exit.success);
    }
}
