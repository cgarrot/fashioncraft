//! Where agents' tool calls meet the window: a queue the window works through on its
//! interface thread, one call at a time, and the loopback server that `fashioncraft-cli mcp`
//! reaches while the person allows agents (Settings › AI agents). The Assistant panel puts its
//! calls on the same queue. See `fashioncraft::agent`.
use super::assistant_ui::StepGate;
use super::*;
use fashioncraft::agent::{
    CHAT_CONNECTION_FILE, Connection, LinkRequest, LinkResponse, ToolResult,
};
use serde_json::Value;
use std::io::{BufRead, Read, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// How long a call may wait for the window before the caller is told it timed out.
const CALL_LIMIT: Duration = Duration::from_secs(600);
/// How long a call may wait to be picked up. A native dialog blocks the window's thread; the
/// caller is told so, and the call is dropped rather than run once the dialog closes.
const PICKUP_LIMIT: Duration = Duration::from_secs(15);

/// A job's `state`: still queued, started by the window, or given up by its caller.
pub(super) const QUEUED: u8 = 0;
const STARTED: u8 = 1;
const ABANDONED: u8 = 2;
/// Started, and waiting for the person's answer before it runs: the time it waits is not
/// counted against the call.
const WAITING: u8 = 3;

/// One tool call waiting for the window.
pub(super) struct Job {
    pub name: String,
    pub arguments: Value,
    pub reply: mpsc::Sender<ToolResult>,
    /// Who asked: shown in the status line.
    pub from: &'static str,
    /// QUEUED until the window starts it or the caller gives up on it, whichever is first.
    pub state: Arc<AtomicU8>,
    /// Whether it came through the chat's own endpoint (the Assistant's agent): the Assistant's
    /// permissions decide then whether it runs, asks first or is refused.
    pub chat: bool,
}

impl Job {
    /// Claims the job for the window; false when its caller already gave up on it.
    fn start(&self) -> bool {
        self.state
            .compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// Waits for a queued job's answer: `PICKUP_LIMIT` for the window to start it, then
/// `CALL_LIMIT` in all. A step that waits for the person's answer takes what time it takes:
/// only the work after the answer is counted.
pub(super) fn wait_for(state: &AtomicU8, answer: &mpsc::Receiver<ToolResult>) -> ToolResult {
    wait_for_within(state, answer, PICKUP_LIMIT, CALL_LIMIT)
}

/// [`wait_for`] with its two durations, for the tests.
fn wait_for_within(
    state: &AtomicU8,
    answer: &mpsc::Receiver<ToolResult>,
    pickup: Duration,
    call: Duration,
) -> ToolResult {
    match answer.recv_timeout(pickup) {
        Ok(result) => return result,
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            return ToolResult::error("FashionCraft is closing");
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {}
    }
    if state
        .compare_exchange(QUEUED, ABANDONED, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        return ToolResult::error(
            "FashionCraft is busy: a dialog or message is probably open in its window. Ask \
             the person to close it, then try again. Nothing was done.",
        );
    }
    let mut counted = Duration::ZERO;
    loop {
        match answer.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return ToolResult::error("FashionCraft is closing");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if state.load(Ordering::Acquire) == WAITING {
                    // The person's time is not the call's.
                    continue;
                }
                counted += Duration::from_millis(50);
                if counted >= call.saturating_sub(pickup) {
                    return ToolResult::error("FashionCraft did not finish in time");
                }
            }
        }
    }
}

/// A call the window started and finishes over later frames.
pub(super) enum Pending {
    Probe {
        job: fashioncraft::agent_ops::probe::PendingProbe,
        settings: Box<fashioncraft::vbd::VbdSettings>,
        generation: u64,
        time: f64,
    },
    /// The simulation runs until `until`, then pauses; with `settle`, sooner once the cloth has
    /// come to rest (a few seconds after `started` at the earliest).
    Simulate {
        until: Instant,
        seconds: f64,
        settle: bool,
        started: Instant,
        simulation_start_s: f64,
        /// What garment_spec built before simulating it, said first in the answer.
        built: Option<String>,
    },
    /// A screenshot was asked for; it arrives as an input event.
    Screenshot { asked: Instant, whole_window: bool },
    /// A step of the Assistant's agent waits for the person (Settings › Permissions): true
    /// runs it, false refuses it.
    Permission { answer: mpsc::Receiver<bool> },
    /// The photoreal render refines until `until`, then its image is saved to `path`.
    Render {
        started: Instant,
        until: Instant,
        path: std::path::PathBuf,
        /// When the save was asked for.
        saved: Option<Instant>,
        /// The render window was open before; otherwise it closes again.
        was_open: bool,
    },
    /// One of the base tools (`agent_base_tools`).
    Base(super::agent_base_tools::BasePending),
}

pub(super) struct AgentHub {
    sender: mpsc::Sender<Job>,
    receiver: mpsc::Receiver<Job>,
    pub(super) running: Option<(Job, Pending)>,
    /// Whether cloth starts inside cloth, for the state it was worked out for (generation,
    /// undo steps, cloth points): the solver's check, kept between calls.
    pub(super) blocker: Option<((u64, usize, usize), Option<String>)>,
    server: Option<Server>,
    /// The chat's own endpoint: a second listener and token for the Assistant's agent, apart
    /// from the external agents', which the person may leave off.
    chat: Option<Server>,
    output: PathBuf,
}

struct Server {
    port: u16,
    /// What the connection file says of this server: written again when the file went.
    connection: Connection,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AgentHub {
    pub(super) fn new(output: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            running: None,
            blocker: None,
            server: None,
            chat: None,
            output,
        }
    }
    /// A sender for the Assistant panel's calls.
    pub(super) fn sender(&self) -> mpsc::Sender<Job> {
        self.sender.clone()
    }
    pub(super) fn serving(&self) -> bool {
        self.server.is_some()
    }
    /// Starts or stops the loopback server and its connection file.
    pub(super) fn set_serving(&mut self, on: bool, ctx: &egui::Context) -> Result<(), String> {
        if on == self.serving() {
            return Ok(());
        }
        if !on {
            self.stop();
            return Ok(());
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = fashioncraft::agent::new_token();
        Connection {
            port,
            token: token.clone(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
        }
        .write(&self.output)?;
        let connection = Connection {
            port,
            token: token.clone(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, sender, ctx) = (stop.clone(), self.sender.clone(), ctx.clone());
        let thread = std::thread::Builder::new()
            .name("agent-server".into())
            .spawn(move || accept(listener, &token, &flag, &sender, &ctx, false))
            .map_err(|e| e.to_string())?;
        self.server = Some(Server {
            port,
            connection,
            stop,
            thread: Some(thread),
        });
        Ok(())
    }
    /// Starts or stops the chat's own endpoint and its connection file: what the Assistant's
    /// agent is handed over, whatever the person chose for the external agents.
    pub(super) fn set_chat_endpoint(
        &mut self,
        on: bool,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        if !on {
            self.stop_chat();
            return Ok(());
        }
        if let Some(server) = &self.chat {
            // The server goes on; its file may have gone (another window of this folder, closed,
            // removed it): the agent's CLI finds the window through it.
            if Connection::read_from(&self.output, CHAT_CONNECTION_FILE)
                .is_none_or(|found| found.token != server.connection.token)
            {
                server
                    .connection
                    .write_to(&self.output, CHAT_CONNECTION_FILE)?;
            }
            return Ok(());
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = fashioncraft::agent::new_token();
        let connection = Connection {
            port,
            token: token.clone(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        // The same record as the external agents', under its own name and for its owner only.
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, sender, ctx) = (stop.clone(), self.sender.clone(), ctx.clone());
        let thread = std::thread::Builder::new()
            .name("agent-chat-server".into())
            .spawn(move || accept(listener, &token, &flag, &sender, &ctx, true));
        let thread = match thread {
            Ok(thread) => thread,
            Err(e) => {
                // No thread to answer: nothing is left for the agent's CLI to find.
                let _ = Connection::remove_named(&self.output, CHAT_CONNECTION_FILE);
                return Err(e.to_string());
            }
        };
        connection.write_to(&self.output, CHAT_CONNECTION_FILE)?;
        self.chat = Some(Server {
            port,
            connection,
            stop,
            thread: Some(thread),
        });
        Ok(())
    }

    fn stop_chat(&mut self) {
        if let Some(mut server) = self.chat.take() {
            server.stop.store(true, Ordering::Relaxed);
            let _ = std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], server.port)),
                Duration::from_secs(1),
            );
            if let Some(thread) = server.thread.take() {
                let _ = thread.join();
            }
        }
        Connection::remove_named(&self.output, CHAT_CONNECTION_FILE);
    }

    /// Stops the server and removes the connection file (also on drop).
    pub(super) fn stop(&mut self) {
        self.stop_chat();
        if let Some(mut server) = self.server.take() {
            server.stop.store(true, Ordering::Relaxed);
            // The accept loop blocks until someone connects: be that someone.
            let _ = std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], server.port)),
                Duration::from_secs(1),
            );
            if let Some(thread) = server.thread.take() {
                let _ = thread.join();
            }
        }
        Connection::remove(&self.output);
    }
    /// The next job nobody gave up on, claimed for the window.
    pub(super) fn next_job(&self) -> Option<Job> {
        std::iter::from_fn(|| self.receiver.try_recv().ok()).find(Job::start)
    }
}

impl Drop for AgentHub {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Accepts connections until told to stop; each is served on its own thread. The accept
/// blocks rather than polls: macOS's App Nap stretches a covered app's sleeps to seconds.
#[allow(clippy::too_many_arguments)]
fn accept(
    listener: std::net::TcpListener,
    token: &str,
    stop: &AtomicBool,
    sender: &mpsc::Sender<Job>,
    ctx: &egui::Context,
    chat: bool,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match stream {
            Ok(stream) => {
                let (token, sender, ctx) = (token.to_owned(), sender.clone(), ctx.clone());
                let _ = std::thread::Builder::new()
                    .name("agent-call".into())
                    .spawn(move || serve(stream, &token, &sender, &ctx, chat));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// One request line in, one answer line out. A wrong token gets nothing done.
fn serve(
    stream: std::net::TcpStream,
    token: &str,
    sender: &mpsc::Sender<Job>,
    ctx: &egui::Context,
    chat: bool,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut line = String::new();
    // A request is small: cap it so a stray client cannot fill memory.
    if std::io::BufReader::new(stream.take(1 << 20))
        .read_line(&mut line)
        .is_err()
    {
        return;
    }
    let Ok(request) = serde_json::from_str::<LinkRequest>(&line) else {
        return;
    };
    let result = if !fashioncraft::agent::same_token(&request.token, token) {
        ToolResult::error("Wrong token: restart the MCP server or FashionCraft")
    } else {
        let (reply, answer) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(QUEUED));
        let job = Job {
            name: request.name,
            arguments: request.arguments,
            reply,
            from: if chat { "Pi" } else { "MCP" },
            state: state.clone(),
            chat,
        };
        if sender.send(job).is_err() {
            ToolResult::error("FashionCraft is closing")
        } else {
            ctx.request_repaint();
            wait_for(&state, &answer)
        }
    };
    if let Ok(mut text) = serde_json::to_string(&LinkResponse {
        id: request.id,
        result,
    }) {
        text.push('\n');
        let _ = writer.write_all(text.as_bytes());
    }
}

impl Atelier {
    /// Once a frame: follow the AI-agents switch, finish the call in progress, start the next.
    pub(super) fn drive_agent(&mut self, ctx: &egui::Context) {
        let allowed = self.prefs.ai.agents_allowed;
        if allowed != self.agent.serving()
            && let Err(e) = self.agent.set_serving(allowed, ctx)
        {
            self.prefs.ai.agents_allowed = false;
            // Canonical English template translated at render time by `i18n::status`.
            self.status = format!("AI agents could not start: {e}");
        }
        if let Some((job, mut pending)) = self.agent.running.take() {
            if let Pending::Permission { answer } = &pending {
                // A step of the Assistant's agent waits for the person.
                match answer.try_recv() {
                    Ok(true) => {
                        job.state.store(STARTED, Ordering::Release);
                        match self.begin_tool(ctx, &job.name, &job.arguments) {
                            Ok(result) => self.finish_chat_job(job, result, ctx),
                            Err(pending) => self.agent.running = Some((job, pending)),
                        }
                    }
                    Ok(false) | Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = job.reply.send(ToolResult::error(
                            "The person did not allow this step: nothing was done. Do not try it \
                             another way unless they ask.",
                        ));
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        self.agent.running = Some((job, pending));
                        ctx.request_repaint_after(Duration::from_millis(100));
                        return;
                    }
                }
            } else {
                match self.continue_tool(ctx, &mut pending) {
                    Some(result) => {
                        if job.chat {
                            self.finish_chat_job(job, result, ctx);
                        } else {
                            let _ = job.reply.send(result);
                        }
                    }
                    None => {
                        self.agent.running = Some((job, pending));
                        ctx.request_repaint_after(Duration::from_millis(50));
                        return;
                    }
                }
            }
        }
        // One job at a time, and at most a few a frame: a queue of refused steps must not hold
        // the frame, and a job that runs over later frames stops the queue until it is done.
        for _ in 0..8 {
            if self.agent.running.is_some() {
                break;
            }
            let Some(job) = self.agent.next_job() else {
                break;
            };
            // Canonical English template translated at render time by `i18n::status`
            // (including known source/tool names such as `Assistant` and `screenshot`).
            self.status = format!("AI agent ({}): {}", job.from, job.name);
            if job.chat {
                // The Assistant's permissions decide for its agent's steps, as for its own.
                match self.assistant_gate_step(&job.name, &job.arguments) {
                    StepGate::Free => {}
                    StepGate::Refused(why) => {
                        let _ = job.reply.send(ToolResult::error(why));
                        continue;
                    }
                    StepGate::Ask(answer) => {
                        job.state.store(WAITING, Ordering::Release);
                        self.agent.running = Some((job, Pending::Permission { answer }));
                        ctx.request_repaint_after(Duration::from_millis(100));
                        return;
                    }
                }
            }
            match self.begin_tool(ctx, &job.name, &job.arguments) {
                Ok(result) => {
                    // Only the Assistant's agent's steps reach its cards.
                    if job.chat {
                        self.finish_chat_job(job, result, ctx);
                    } else {
                        let _ = job.reply.send(result);
                    }
                }
                Err(pending) => {
                    self.agent.running = Some((job, pending));
                }
            }
            ctx.request_repaint();
        }
    }

    /// A job of the Assistant's agent is answered: its card gets the window's own result (the
    /// pictures in particular) before the agent's word of it comes.
    fn finish_chat_job(&mut self, job: Job, result: ToolResult, ctx: &egui::Context) {
        self.acp_mirror(ctx, &job.name, result.clone());
        let _ = job.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chat's connection file can go while its server goes on (another window of the folder,
    /// closed, removed it): the next start of the agent writes it again, so the agent's tools
    /// find the window. A file that is another window's is replaced by this server's.
    #[test]
    fn the_chat_connection_file_comes_back_when_it_went() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut hub = AgentHub::new(dir.path().to_path_buf());
        hub.set_chat_endpoint(true, &ctx).unwrap();
        let first =
            Connection::read_from(dir.path(), CHAT_CONNECTION_FILE).expect("written at the start");
        Connection::remove_named(dir.path(), CHAT_CONNECTION_FILE);
        hub.set_chat_endpoint(true, &ctx).unwrap();
        let again = Connection::read_from(dir.path(), CHAT_CONNECTION_FILE).expect("written again");
        assert_eq!(again.port, first.port, "the same server, not a new one");
        assert_eq!(again.token, first.token);
        let other = Connection {
            port: first.port,
            token: "another window's".into(),
            pid: 1,
            version: "x".into(),
        };
        other.write_to(dir.path(), CHAT_CONNECTION_FILE).unwrap();
        hub.set_chat_endpoint(true, &ctx).unwrap();
        assert_eq!(
            Connection::read_from(dir.path(), CHAT_CONNECTION_FILE)
                .unwrap()
                .token,
            first.token
        );
        hub.stop();
        assert!(Connection::read_from(dir.path(), CHAT_CONNECTION_FILE).is_none());
    }

    /// A step that waits for the person is not timed out: the call's limit counts the work
    /// after the answer, not the wait.
    #[test]
    fn a_step_waiting_for_the_person_is_not_the_calls_time() {
        let (send, answer) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(STARTED));
        let waiter = {
            let state = state.clone();
            std::thread::spawn(move || {
                wait_for_within(
                    &state,
                    &answer,
                    Duration::from_millis(20),
                    Duration::from_millis(300),
                )
            })
        };
        state.store(WAITING, Ordering::Release);
        // Far past the call's limit: still waiting, nothing answered.
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !waiter.is_finished(),
            "the wait for the person has no limit of the call's"
        );
        state.store(STARTED, Ordering::Release);
        send.send(ToolResult::text("allowed, then done")).unwrap();
        assert_eq!(waiter.join().unwrap().joined_text(), "allowed, then done");
    }

    /// Without that state, a call that takes longer than its limit is told so.
    #[test]
    fn a_step_past_the_call_limit_is_told_so() {
        let (_keep, answer) = mpsc::channel();
        let state = AtomicU8::new(STARTED);
        let started = Instant::now();
        let result = wait_for_within(
            &state,
            &answer,
            Duration::from_millis(20),
            Duration::from_millis(200),
        );
        assert!(result.is_error);
        assert!(
            result.joined_text().contains("did not finish in time"),
            "{}",
            result.joined_text()
        );
        assert!(
            started.elapsed() >= Duration::from_millis(180),
            "the limit was given"
        );
    }

    /// A job nobody picked up in time is abandoned, not run later.
    #[test]
    fn a_job_the_window_never_took_is_abandoned() {
        let (_keep, answer) = mpsc::channel();
        let state = AtomicU8::new(QUEUED);
        let result = wait_for_within(
            &state,
            &answer,
            Duration::from_millis(20),
            Duration::from_millis(100),
        );
        assert!(result.is_error);
        assert!(
            result.joined_text().contains("FashionCraft is busy"),
            "{}",
            result.joined_text()
        );
        assert_eq!(
            state.load(Ordering::Acquire),
            ABANDONED,
            "the window will not run it late"
        );
    }
}
