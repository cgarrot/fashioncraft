//! The Pi agent behind the Assistant panel: an ACP agent (the adapter of `agent-pi/`) run by
//! `fashioncraft::acp_process`, its session followed by `fashioncraft::acp::Session`, and what
//! it says drawn by the panel. The agent owns the tool loop: its calls reach the window through
//! the MCP server handed over at `session/new`, as an external MCP client's do (`agent_hub`), so
//! nothing here runs a tool. See `docs/pi-agent-chat-plan.md` §3.4 B3–B4.
//!
//! The panel's other providers run their turn on a thread that calls the model and runs the tools
//! itself (`Worker`). The agent is the other way round: it is started at the first message and
//! stays until New chat or until FashionCraft quits; each frame [`Atelier::acp_poll`] reads what
//! it wrote and shows it.
use super::super::agent_hub::{Job, QUEUED};
use super::super::{Atelier, i18n};
use super::{Answer, Entry, cli_process, picture, tidy};
use eframe::egui;
use fashioncraft::acp::{self, Event, Image, Session, State};
use fashioncraft::acp_process::{self, AgentProcess, Message, Programs};
use fashioncraft::attachments::Attachment;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU8;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long the agent has to answer a stop before its message is ended from here and the agent
/// is stopped for good (in the background).
pub(super) const STOP_GRACE: Duration = std::time::Duration::from_secs(8);
/// How long the agent has to answer `initialize` and open its session before the start is
/// given up (a program that hangs, a Pi that cannot start).
const START_GRACE: Duration = std::time::Duration::from_secs(20);
/// The most messages of the agent read in one frame; the rest at the next repaint.
const FRAME_BUDGET: usize = 256;
/// The agent's tools reach the window as `mcp__fashioncraft__<tool>`: the panel knows them by
/// their names.
const TOOL_PREFIX: &str = "mcp__fashioncraft__";

/// Agents being ended in the background. FashionCraft joins them when it quits, so that none
/// is left running with its Pi.
static ENDING: Mutex<Vec<JoinHandle<acp_process::Exit>>> = Mutex::new(Vec::new());

pub(super) struct AcpChat {
    /// The adapter and its Pi: `None` once they ended (the next message starts them again).
    process: Option<AgentProcess>,
    session: Session,
    /// Where the adapter keeps this conversation's sessions, its log and its work folder.
    dir: PathBuf,
    /// The adapter's temporary folder, alive as long as the agent: its removal with the chat
    /// is what keeps it alive, nothing reads it.
    _temp: Option<tempfile::TempDir>,
    /// The message that waits for the session to open.
    pending: Option<(String, Vec<Image>)>,
    /// What `session/new` is sent with once `initialize` is answered: the agent's working folder,
    /// the MCP server that reaches this window, and the system prompt (FashionCraft's
    /// instructions and what this conversation opens with).
    work: String,
    servers: Vec<Value>,
    opening: String,
    /// Whether `session/new` was sent.
    opened: bool,
    /// When the adapter was started.
    started: Instant,
    /// When the chat's connection file was last looked for, and what was said of it: an error
    /// that lasts is said once, and looked for again later (not every second).
    chat_checked: Instant,
    chat_said: Option<String>,
    /// Since when the person asked to stop and the agent has not answered.
    stopping: Option<Instant>,
    /// What the agent told of itself with its last reply (`_meta`: for a Pi adapter, `pi.model`
    /// and `pi.thinking`).
    meta: Value,
    /// The settings the agent offers: its models and its reasoning levels, to pick from.
    config: Vec<acp::ConfigOption>,
    /// A picture of the 3D view asked for the next message, on its way from the window.
    shot: Option<mpsc::Receiver<fashioncraft::agent::ToolResult>>,
    /// What the window answered a tool of the agent's before the agent's word of the call
    /// opened its card (the two come by two ways): applied to the card when it opens.
    mirrors: Vec<(String, fashioncraft::agent::ToolResult)>,
    /// The entry of the chat that text is being appended to, by its place.
    open_model: Option<usize>,
    /// The project this conversation belongs to (its file; "" before it is saved): what the
    /// adapter's history filters by, and what FashionCraft remembers the session by.
    project: String,
    /// The session to resume at the opening, when the project had one and the panel shows no
    /// conversation of it yet.
    resume: Option<String>,
    /// Whether a resumed session's replay goes into the panel: only when the panel shows no
    /// conversation (an agent restarted after a failure resumes its memory, and the replay
    /// would repeat what the panel already shows).
    show_replay: bool,
    /// Where the replayed conversation is shown: before the entries of the message being sent
    /// (which begin at this index), or at the end when the panel opened on nothing.
    replay_at: usize,
    /// The replayed conversation as it arrives, kept apart until it is whole.
    replayed: Vec<Entry>,
    /// Whether the session's Ready came: nothing is a replay after it.
    replay_done: bool,
    /// The conversations the adapter kept for this project, as last asked.
    history: Vec<fashioncraft::acp::Conversation>,
    /// Whether the list of past conversations is open, and when it opened (the click that
    /// opened it is not one outside it).
    history_open: bool,
    history_at: f64,
    /// The list was asked before the agent was known: it goes once `initialize` is answered.
    history_wanted: bool,
    /// The agent was started for the list alone (after New chat): no conversation opens, the
    /// panel is not busy, and the first message starts it again properly.
    list_only: bool,
    /// The tool cards open, by call id and their place in the chat.
    open_tools: Vec<(String, usize)>,
}

impl AcpChat {
    /// A message is being answered, or waits for the session to open (an agent started for
    /// the list alone is idle).
    pub(super) fn busy(&self) -> bool {
        self.process.is_some()
            && !self.list_only
            && matches!(self.session.state(), State::Starting | State::InTurn)
    }
    /// Whether the person asked to stop and the agent has not answered yet.
    pub(super) fn stopping(&self) -> bool {
        self.stopping.is_some()
    }
    /// Whether the list of the project's past conversations is open.
    pub(super) fn history_open(&self) -> bool {
        self.history_open
    }
    /// Whether the agent's session is open (there is a model and a level to pick).
    pub(super) fn opened(&self) -> bool {
        self.opened
    }
    /// What the agent told of itself under `key` (`_meta.pi.key`, or `_meta.key` for an agent
    /// that tells it flat).
    fn told(&self, key: &str) -> Option<&str> {
        self.meta
            .get("pi")
            .unwrap_or(&self.meta)
            .get(key)
            .and_then(Value::as_str)
    }
    /// The model the agent answers with, as it told it.
    pub(super) fn model(&self) -> Option<&str> {
        self.told("model")
    }
    /// The reasoning level the agent answers with, as it told it.
    pub(super) fn thinking(&self) -> Option<&str> {
        self.told("thinking")
    }
    /// Where the adapter keeps this conversation's sessions.
    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }
    /// The choices of a setting the agent offers: `(value, name)`, and the value in effect.
    pub(super) fn choices(&self, id: &str) -> (Vec<(String, String)>, Option<String>) {
        match self.config.iter().find(|o| o.id == id) {
            Some(option) => (option.choices.clone(), option.current.clone()),
            None => (Vec::new(), None),
        }
    }
}

/// Match provider, display name and native id independently, in any order.
fn model_matches(value: &str, name: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let label = format!("{value} {name}").to_lowercase();
    query.split_whitespace().all(|word| label.contains(word))
}

/// The message as the agent takes it: its text (attached files are described in it, as for the
/// other providers) and its pictures as image blocks.
fn prompt_parts(text: &str, attachments: &[Attachment]) -> (String, Vec<Image>) {
    let Value::Array(parts) = fashioncraft::attachments::openai_content(text, attachments, true)
    else {
        return (text.to_owned(), Vec::new());
    };
    let mut said = String::new();
    let mut images = Vec::new();
    for part in parts {
        if part["type"] == "text" {
            said.push_str(part["text"].as_str().unwrap_or(""));
        } else if part["type"] == "image_url"
            && let Some((mime, data)) = part["image_url"]["url"]
                .as_str()
                .and_then(|url| url.strip_prefix("data:"))
                .and_then(|rest| rest.split_once(";base64,"))
        {
            images.push(Image {
                mime: mime.to_owned(),
                base64: data.to_owned(),
            });
        }
    }
    (said, images)
}

/// The adapter's command: node runs it in the session's work folder, with pi and node first on
/// its PATH (a desktop app's PATH often misses them), FashionCraft's own variables removed but
/// the agent's and the session folder's, and `temp` as its temporary folder. What Pi loads is
/// the adapter's business.
fn adapter_command(programs: &Programs, dir: &Path, temp: &Path) -> Command {
    let work = dir.join("work");
    let mut command = Command::new(&programs.node);
    command.arg(&programs.adapter).current_dir(&work);
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        [programs.pi.parent(), programs.node.parent()]
            .into_iter()
            .flatten()
            .map(PathBuf::from)
            .chain(std::env::split_paths(&inherited)),
    )
    .unwrap_or(inherited);
    command.env("PATH", path);
    command.env("FASHIONCRAFT_ACP_DIR", dir);
    command.env("FASHIONCRAFT_ACP_PROFILE", "fashioncraft");
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        // FASHIONCRAFT_DATA_DIR stays: the agent's `fashioncraft-cli mcp` finds the window's
        // connection file through it, as the window does (an isolated session folder in tests).
        let kept = key.starts_with("FASHIONCRAFT_ACP_") || key == "FASHIONCRAFT_DATA_DIR";
        if key.starts_with("FASHIONCRAFT_") && !kept {
            command.env_remove(key.as_ref());
        }
    }
    // cli_process::isolate_temp also sets the working folder: the work folder is set back.
    cli_process::isolate_temp(&mut command, temp);
    command.current_dir(&work);
    command
}

/// The person's own Pi folder, whose logins and default model the agent's folder takes.
fn user_pi() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".pi").join("agent"))
}

impl Atelier {
    /// The agent behind the Assistant, if one runs for this conversation.
    fn acp(&mut self) -> Option<&mut AcpChat> {
        self.assistant.acp.as_mut()
    }

    /// Sends `text` (the person's, with FashionCraft's note) to the agent: starts it at the
    /// first message, with `opening` (what the model is told at a conversation's start) in the
    /// session's system prompt.
    pub(super) fn acp_send(
        &mut self,
        ctx: &egui::Context,
        text: &str,
        attachments: &[Attachment],
        opening: &[String],
        message_from: usize,
    ) {
        if self.assistant.acp.as_ref().is_some_and(|acp| acp.list_only) {
            self.acp_end_process(false);
        }
        if self.assistant.acp.is_none() && !self.acp_start(ctx, opening, message_from, false) {
            return;
        }
        if let Some(acp) = self.acp() {
            acp.history_open = false;
        }
        let Some(acp) = self.acp() else { return };
        acp.pending = Some(prompt_parts(text, attachments));
        acp.stopping = None;
        self.acp_begin_turn();
    }

    /// Starts the adapter and its Pi; says what is missing otherwise.
    pub(super) fn acp_start(
        &mut self,
        _ctx: &egui::Context,
        opening: &[String],
        replay_at: usize,
        list_only: bool,
    ) -> bool {
        let project = self.assistant_project_key();
        // The conversation the panel shows, the message being sent aside (its entries begin
        // at `replay_at`).
        let shows_conversation = self.assistant.entries
            [..replay_at.min(self.assistant.entries.len())]
            .iter()
            .any(|entry| matches!(entry, Entry::You(_)));
        // Only a project with a file has a conversation of its own: an unsaved one would take
        // another's. It is resumed whenever the agent starts: into an empty panel (shown), or
        // after the agent died mid-conversation (Pi keeps its memory of it; the replay would
        // repeat what the panel shows, and is not shown).
        let resume = (!project.is_empty() && !list_only)
            .then(|| self.prefs.ai.agent_sessions.get(&project).cloned())
            .flatten();
        let programs = match acp_process::programs() {
            Ok(programs) => programs,
            Err(missing) => {
                self.assistant.entries.push(Entry::Problem(missing));
                return false;
            }
        };
        // The chat's endpoint of its own: the agent's tools come through it, whatever the
        // person chose for the external agents.
        if let Err(e) = self.agent.set_chat_endpoint(true, _ctx) {
            self.assistant.entries.push(Entry::Problem(format!(
                "FashionCraft could not open its connection for the agent: {e}"
            )));
            return false;
        }
        let dir = fashioncraft::agent::session_dir().join("pi-agent");
        if let Err(e) = std::fs::create_dir_all(dir.join("work")) {
            self.assistant.entries.push(Entry::Problem(format!(
                "Could not create {}: {e}",
                dir.display()
            )));
            return false;
        }
        // The first time: the person's Pi logins and default model go into the agent's folder.
        if let Some(user_pi) = user_pi() {
            match acp_process::setup_agent_dir(&dir, &user_pi) {
                Ok(copied) if !copied.is_empty() => {
                    self.assistant_log(json!({"acp": "setup", "copied": copied}));
                }
                Ok(_) => {}
                Err(e) => self.assistant_log(json!({"acp": "setup failed", "error": e})),
            }
        }
        let temp = match cli_process::tempdir() {
            Ok(temp) => temp,
            Err(e) => {
                self.assistant.entries.push(Entry::Problem(format!(
                    "Could not create a temporary folder: {e}"
                )));
                return false;
            }
        };
        let command = adapter_command(&programs, &dir, temp.path());
        let ctx = _ctx.clone();
        let spawned = AgentProcess::spawn(command, Arc::new(move || ctx.request_repaint()));
        let mut process = match spawned {
            Ok(process) => process,
            Err(e) => {
                self.assistant.entries.push(Entry::Problem(e));
                return false;
            }
        };
        let mut session = Session::new();
        if let Err(e) = process.send(&session.initialize("fashioncraft", env!("CARGO_PKG_VERSION")))
        {
            self.assistant.entries.push(Entry::Problem(e));
            return false;
        }
        // FashionCraft's instructions to the model, then what this conversation opens with.
        let mut prompt = fashioncraft::assistant::SYSTEM_PROMPT.to_owned();
        for note in opening {
            prompt.push_str("\n\n");
            prompt.push_str(note);
        }
        let mut args = programs.cli_args;
        args.push("mcp".into());
        args.push("--chat".into());
        let servers = vec![json!({"name": "fashioncraft", "command": programs.cli, "args": args})];
        let work = dir.join("work").display().to_string();
        // `session/new` goes once `initialize` is answered (acp_poll): the session opens then,
        // and the message that waits goes when it is ready.
        self.assistant.acp = Some(AcpChat {
            process: Some(process),
            session,
            dir,
            _temp: Some(temp),
            pending: None,
            work,
            servers,
            opening: prompt,
            project,
            resume,
            show_replay: !shows_conversation && !list_only,
            replay_at,
            replayed: Vec::new(),
            replay_done: false,
            history: Vec::new(),
            history_open: false,
            history_at: 0.,
            history_wanted: false,
            list_only,
            opened: false,
            started: Instant::now(),
            chat_checked: Instant::now(),
            chat_said: None,
            stopping: None,
            meta: Value::Null,
            config: Vec::new(),
            shot: None,
            mirrors: Vec::new(),
            open_model: None,
            open_tools: Vec::new(),
        });
        true
    }

    /// Sends the message that waits, once the session is open.
    fn acp_begin_turn(&mut self) {
        let Some(acp) = self.acp() else { return };
        if acp.session.state() != State::Ready || acp.pending.is_none() {
            return;
        }
        let Some((text, images)) = acp.pending.take() else {
            return;
        };
        let mut problem = None;
        match acp.session.begin_turn(&text, &images) {
            Err(e) => problem = Some(e),
            Ok(request) => {
                if let Some(process) = acp.process.as_mut()
                    && let Err(e) = process.send(&request)
                {
                    problem = Some(e);
                }
            }
        }
        if let Some(e) = problem {
            self.assistant.entries.push(Entry::Problem(e));
        }
    }

    /// Stops the message being answered: the agent is asked to cancel, and ends for good if it
    /// does not answer within [`STOP_GRACE`]. A start that has not answered yet is given up.
    pub(super) fn acp_stop(&mut self, ctx: &egui::Context) {
        let Some(acp) = self.acp() else { return };
        let starting = acp.session.state() == State::Starting;
        match acp.session.cancel() {
            Some(request) => {
                if let Some(process) = acp.process.as_mut() {
                    let _ = process.send(&request);
                }
                acp.stopping = Some(Instant::now());
            }
            // Nothing to cancel yet: the start is given up, and the next message starts again.
            None if starting => {
                self.assistant.entries.push(Entry::Notice(
                    i18n::tr(self.prefs.language, "Stopped.").into(),
                ));
                self.acp_end_process(false);
                self.assistant_send_queued(ctx);
            }
            None => {}
        }
    }

    /// Once a frame: what the agent wrote (at most [`FRAME_BUDGET`] messages), then what is due
    /// for showing.
    pub(super) fn acp_poll(&mut self, ctx: &egui::Context) {
        // The chat's connection file can go while the agent runs (another window of the
        // folder, closed, removes it): looked for every second, written again if it went.
        if self
            .assistant
            .acp
            .as_ref()
            .is_some_and(|acp| acp.chat_checked.elapsed() >= Duration::from_secs(1))
        {
            let said = self
                .assistant
                .acp
                .as_ref()
                .and_then(|acp| acp.chat_said.clone());
            let mut again = Instant::now();
            let mut to_say = None;
            match self.agent.set_chat_endpoint(true, ctx) {
                Ok(()) => {}
                Err(e) => {
                    let problem =
                        format!("FashionCraft could not open its connection for the agent: {e}");
                    if said.as_deref() != Some(problem.as_str()) {
                        self.assistant.entries.push(Entry::Problem(problem.clone()));
                    }
                    to_say = Some(problem);
                    again += Duration::from_secs(10);
                }
            }
            if let Some(acp) = self.acp() {
                acp.chat_checked = again;
                acp.chat_said = to_say;
            }
        }
        enum After {
            Nothing,
            Ready,
            /// The agent was ended from here (a stop or a start it did not answer).
            Ended(String),
            /// The agent's process ended.
            Exited(String),
        }
        let mut events = Vec::new();
        let mut after = After::Nothing;
        let mut drawn = None;
        let Some(acp) = self.acp() else { return };
        let was_in_turn = acp.session.state() == State::InTurn;
        if let Some(process) = acp.process.as_mut() {
            let mut budget = FRAME_BUDGET;
            while budget > 0
                && let Some(message) = process.poll()
            {
                budget -= 1;
                match message {
                    Message::Parsed(incoming) => events.extend(acp.session.handle(incoming)),
                    Message::Dropped => {}
                    Message::Exited(exit) => {
                        let why = exit.explain();
                        events.extend(acp.session.abandon(&why));
                        after = After::Exited(why);
                        break;
                    }
                }
            }
            if budget == 0 {
                // More is waiting: the next frame reads it.
                ctx.request_repaint();
            }
        }
        // The picture of the view asked for the next message: attached when the window drew it.
        if let Some(shot) = acp.shot.as_mut() {
            match shot.try_recv() {
                Ok(result) => {
                    acp.shot = None;
                    drawn = Some(result);
                }
                Err(mpsc::TryRecvError::Disconnected) => acp.shot = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if matches!(after, After::Nothing) {
            events.extend(acp.session.flush(Instant::now()));
            // `initialize` answered: the session opens now.
            if acp.list_only {
                // No conversation opens; the list goes once the agent is known.
                if acp.history_wanted && !acp.session.agent().is_empty() {
                    acp.history_wanted = false;
                    match acp.session.history(Some(&acp.project)) {
                        Ok(request) => {
                            if let Some(process) = acp.process.as_mut()
                                && let Err(e) = process.send(&request)
                            {
                                events.push(Event::Failed(e));
                            }
                        }
                        Err(e) => events.push(Event::Failed(e)),
                    }
                }
            } else if !acp.opened && !acp.session.agent().is_empty() {
                acp.opened = true;
                match acp.session.open(
                    &acp.work,
                    &acp.servers,
                    Some(&acp.opening),
                    acp.resume.as_deref(),
                    Some(&acp.project),
                ) {
                    Ok(request) => {
                        if let Some(process) = acp.process.as_mut()
                            && let Err(e) = process.send(&request)
                        {
                            events.push(Event::Failed(e));
                        }
                    }
                    Err(e) => events.push(Event::Failed(e)),
                }
            }
            if acp.session.state() == State::Ready && acp.pending.is_some() {
                after = After::Ready;
            } else if let Some(since) = acp.stopping
                && since.elapsed() >= STOP_GRACE
            {
                let why = "Pi did not confirm the stop in time: the agent was ended.".to_owned();
                events.extend(acp.session.abandon(&why));
                after = After::Ended(why);
            } else if acp.session.state() == State::Starting
                && acp.started.elapsed() >= START_GRACE
                && (!acp.list_only || acp.session.agent().is_empty())
            {
                let why = "Pi did not answer in time: the agent did not start. Is Pi signed in to a model? \
                           Send the message again to try once more."
                    .to_owned();
                events.extend(acp.session.abandon(&why));
                after = After::Ended(why);
            }
        }
        if let Some(result) = drawn {
            self.acp_attach_shot(result);
        }
        self.acp_show(ctx, events);
        match after {
            After::Nothing => {}
            After::Ready => self.acp_begin_turn(),
            After::Ended(why) | After::Exited(why) => {
                // During a message, its end (with the reason) is already said; a start that
                // failed says it here.
                if !was_in_turn {
                    self.assistant.entries.push(Entry::Problem(why));
                }
                self.acp_end_process(false);
                self.assistant_send_queued(ctx);
            }
        }
    }

    /// Shows what the session made of the agent's messages.
    fn acp_show(&mut self, ctx: &egui::Context, events: Vec<Event>) {
        let lang = self.prefs.language;
        let mut ended = false;
        // A start that failed frees the panel: nothing runs, the next message starts again.
        let mut failed = false;
        // A resumed session replays its conversation before the session is Ready; the panel
        // takes it only when it shows nothing of this conversation yet. The session is Ready
        // before its last replay is shown (the same frame carries both), so the replay ends
        // with the Ready event, not with the state.
        let (replaying, live_len) = match self.assistant.acp.as_ref() {
            Some(acp) => (
                acp.show_replay && !acp.replay_done,
                self.assistant.entries.len(),
            ),
            None => (false, 0),
        };
        let mute_replay = self
            .assistant
            .acp
            .as_ref()
            .is_some_and(|acp| !acp.show_replay && !acp.replay_done && !acp.list_only);
        let mut replay_done_now = false;
        for event in events {
            if mute_replay
                && matches!(
                    event,
                    Event::User(_)
                        | Event::Text(_)
                        | Event::TextAppend(_)
                        | Event::Thought(_)
                        | Event::ToolStarted { .. }
                        | Event::ToolFinished { .. }
                        | Event::Notice(_)
                )
            {
                continue;
            }
            // The conversation's log, as the other providers write it (assistant_log_update).
            match &event {
                Event::Ready {
                    agent,
                    meta,
                    config,
                    ..
                } => {
                    let models = config
                        .iter()
                        .find(|o| o.id == "model")
                        .map_or(0, |o| o.choices.len());
                    let levels = config
                        .iter()
                        .find(|o| o.id == "thinkingLevel")
                        .map_or(0, |o| o.choices.len());
                    self.assistant_log(json!({"acp": "ready", "agent": agent, "meta": meta, "models": models, "levels": levels}))
                }
                // A resumed conversation's messages, as the ones sent from here are.
                Event::User(text) => self.assistant_log(json!({"you": text})),
                Event::Text(text) => self.assistant_log(json!({"assistant": text})),
                Event::TextAppend(text) => self.assistant_log(json!({"assistant_more": text})),
                Event::Thought(text) => self.assistant_log(json!({"thought": text})),
                Event::ToolStarted {
                    name, arguments, ..
                } => self.assistant_log(json!({"tool": name, "arguments": arguments})),
                Event::ToolFinished {
                    name,
                    text,
                    is_error,
                    ..
                } => self.assistant_log(
                    json!({"result": name, "error": is_error, "text": text, "pictures": 0}),
                ),
                Event::Notice(text) => self.assistant_log(json!({"notice": text})),
                Event::TurnEnded { reason, error } => {
                    self.assistant_log(json!({"turn": "ended", "reason": reason, "error": error}))
                }
                Event::Failed(why) => self.assistant_log(json!({"failed": why})),
                _ => {}
            }
            match event {
                Event::Ready {
                    session_id,
                    agent,
                    meta,
                    config,
                    ..
                } => {
                    let project = self.acp().map(|acp| acp.project.clone());
                    if let Some(acp) = self.acp() {
                        acp.meta = meta.clone();
                        acp.config = config;
                    }
                    if let Some(acp) = self.acp() {
                        acp.replay_done = true;
                    }
                    replay_done_now = true;
                    // The project reopens on this conversation.
                    if let Some(project) = project.filter(|project| !project.is_empty()) {
                        self.prefs
                            .ai
                            .agent_sessions
                            .insert(project, session_id.clone());
                        while self.prefs.ai.agent_sessions.len() > 200 {
                            let first = self.prefs.ai.agent_sessions.keys().next().cloned();
                            if let Some(first) = first {
                                self.prefs.ai.agent_sessions.remove(&first);
                            }
                        }
                        self.prefs_dirty = true;
                    }
                    let model = self.acp().and_then(|acp| acp.model().map(str::to_owned));
                    if let Some(model) = &model {
                        self.assistant.last_model = model.clone();
                    }
                    self.assistant.entries.push(Entry::Notice(format!(
                        "{} {agent}{}",
                        i18n::tr(lang, "Connected to"),
                        model
                            .map(|m| format!(" · {}", fashioncraft::assistant::model_name(&m)))
                            .unwrap_or_default()
                    )));
                }
                Event::Failed(why) => {
                    self.assistant.failure = Some(why.clone());
                    self.assistant.entries.push(Entry::Problem(why));
                    failed = true;
                }
                Event::Text(text) => {
                    self.assistant.replies.push(text.clone());
                    self.assistant.entries.push(Entry::Model(text));
                    let at = self.assistant.entries.len() - 1;
                    if let Some(acp) = self.acp() {
                        acp.open_model = Some(at);
                    }
                }
                Event::TextAppend(text) => {
                    let Some(at) = self.acp().and_then(|acp| acp.open_model) else {
                        continue;
                    };
                    if matches!(self.assistant.entries.get(at), Some(Entry::Model(_))) {
                        if let Some(Entry::Model(shown)) = self.assistant.entries.get_mut(at) {
                            shown.push_str(&text);
                        }
                        if let Some(last) = self.assistant.replies.last_mut() {
                            last.push_str(&text);
                        }
                    } else if let Some(acp) = self.acp() {
                        acp.open_model = None;
                    }
                }
                Event::Thought(text) => {
                    // One block per stretch of reasoning: the flushes of a stretch join. A
                    // thought that comes while text streams does not cut the text: the stretch
                    // goes on after it, in the entry it began.
                    match self.assistant.entries.last_mut() {
                        Some(Entry::Thought(shown)) => shown.push_str(&text),
                        _ => self.assistant.entries.push(Entry::Thought(text)),
                    }
                }
                Event::ToolStarted {
                    id,
                    name,
                    arguments,
                    ..
                } => {
                    self.acp_close_text();
                    let name = name.strip_prefix(TOOL_PREFIX).unwrap_or(&name).to_owned();
                    let tool = name.clone();
                    self.assistant.calls.push(fashioncraft::agent_eval::Call {
                        name: name.clone(),
                        arguments: arguments.clone(),
                        is_error: false,
                    });
                    let mut detail = self.assistant_step_detail(&arguments);
                    if detail.chars().count() > 90 {
                        detail = detail.chars().take(89).collect::<String>() + "…";
                    }
                    self.assistant.entries.push(Entry::Tool {
                        name,
                        detail,
                        arguments,
                        outcome: None,
                        pictures: Vec::new(),
                        started: Instant::now(),
                        seconds: None,
                        names: Vec::new(),
                    });
                    let at = self.assistant.entries.len() - 1;
                    // What the window already answered this call (it may finish before the
                    // agent's word of it opens the card) fills the card now, and closes it.
                    let waiting = self.acp().and_then(|acp| {
                        let found = acp.mirrors.iter().position(|(seen, _)| *seen == tool);
                        found.map(|at| acp.mirrors.remove(at).1)
                    });
                    match waiting {
                        Some(result) => self.acp_fill_card(ctx, at, result),
                        None => {
                            if let Some(acp) = self.acp() {
                                acp.open_tools.push((id, at));
                            }
                        }
                    }
                    if let Some(acp) = self.acp() {
                        acp.open_model = None;
                    }
                }
                Event::ToolFinished {
                    id,
                    name,
                    text,
                    is_error,
                } => {
                    let card = self.acp().and_then(|acp| {
                        acp.open_tools
                            .iter()
                            .position(|(seen, _)| *seen == id)
                            .map(|at| acp.open_tools.remove(at).1)
                    });
                    if let Some(at) = card
                        && let Some(Entry::Tool {
                            name: began,
                            outcome,
                            pictures: _,
                            started,
                            seconds,
                            names,
                            ..
                        }) = self.assistant.entries.get_mut(at)
                    {
                        *outcome = Some((is_error, text));
                        *seconds = Some(started.elapsed().as_secs_f32());
                        if began == "check_garment" {
                            *names = self
                                .project
                                .template
                                .panels
                                .iter()
                                .map(|p| (p.id.clone(), p.name.clone()))
                                .collect();
                        }
                    }
                    let name = name.strip_prefix(TOOL_PREFIX).unwrap_or(&name);
                    if let Some(call) = self.assistant.calls.last_mut()
                        && call.name == name
                    {
                        call.is_error = is_error;
                    }
                }
                Event::Notice(text) => self.assistant.entries.push(Entry::Notice(text)),
                Event::User(text) => self.assistant.entries.push(Entry::You(text)),
                Event::Peer { from, text } => {
                    self.assistant
                        .entries
                        .push(Entry::Notice(format!("@{from}: {text}")));
                }
                Event::TurnEnded { reason, error } => {
                    self.acp_close_text();
                    if let Some(acp) = self.acp() {
                        acp.stopping = None;
                        acp.open_model = None;
                    }
                    if error {
                        self.assistant.failure = Some(reason.clone());
                        self.assistant.entries.push(Entry::Problem(reason));
                    } else if reason == "cancelled" {
                        self.assistant
                            .entries
                            .push(Entry::Notice(i18n::tr(lang, "Stopped.").into()));
                    }
                    ended = true;
                }
                Event::ConfigOptions(config) => {
                    if let Some(acp) = self.acp() {
                        acp.config = config;
                    }
                }
                Event::History(conversations) => {
                    if let Some(acp) = self.acp() {
                        acp.history = conversations;
                    }
                }
                Event::Meta(meta) => {
                    if let Some(acp) = self.acp() {
                        acp.meta = meta;
                    }
                    let model = self.acp().and_then(|acp| acp.model().map(str::to_owned));
                    if let Some(model) = model {
                        self.assistant.last_model = model;
                    }
                }
                Event::ModelChanged(model) => self.assistant.last_model = model,
                Event::AuthStatus(status) => {
                    if let Some(acp) = self.acp() {
                        acp.meta["auth"] = json!(status);
                    }
                }
                Event::Permission { id, .. } => {
                    // The adapter never asks; another agent would be answered cancelled.
                    let Some(acp) = self.acp() else { continue };
                    let reply = acp.session.permission_reply(id, None);
                    if let Some(process) = acp.process.as_mut() {
                        let _ = process.send(&reply);
                    }
                }
                Event::Unsupported { id, method } => {
                    let Some(acp) = self.acp() else { continue };
                    if let Some(process) = acp.process.as_mut() {
                        let _ = process.send(&json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {"code": -32601, "message": format!("method not found: {method}")}
                        }));
                    }
                }
            }
        }
        if replaying {
            // What the replay added this frame is kept apart until the replay is whole: it will
            // be put before the message being sent, in place of after it.
            let tail = self
                .assistant
                .entries
                .split_off(live_len.min(self.assistant.entries.len()));
            if let Some(acp) = self.acp() {
                acp.replayed.extend(tail);
            }
        }
        // Whole, or cut by a failure (what was said, and what went wrong, is shown either way).
        if (replay_done_now || failed)
            && let Some(acp) = self.acp()
        {
            let replayed = std::mem::take(&mut acp.replayed);
            let at = acp.replay_at;
            place_replay(
                &mut self.assistant.entries,
                replayed,
                at,
                &mut self.assistant.restore_points,
                &mut self.assistant.turn_times,
            );
        }
        let mut restarted = false;
        if failed {
            // A conversation that could not be resumed (its file is gone, the folder was
            // copied) is forgotten; the message that waited starts a new one, and is answered.
            let stale = self
                .assistant
                .acp
                .as_ref()
                .filter(|acp| acp.resume.is_some())
                .map(|acp| (acp.project.clone(), acp.pending.clone(), acp.replay_at));
            if let Some(acp) = self.acp() {
                acp.stopping = None;
            }
            if let Some((project, pending, at)) = stale {
                self.prefs.ai.agent_sessions.remove(&project);
                self.prefs_dirty = true;
                if let Some(pending) = pending {
                    self.acp_end_process(false);
                    self.assistant.entries.push(Entry::Notice(
                        i18n::tr(
                            self.prefs.language,
                            "The project's conversation could not be resumed: this message starts a \
                             new one.",
                        )
                        .to_owned(),
                    ));
                    let opening = self.assistant_opening_notes(true);
                    restarted = self.acp_start(ctx, &opening, at, false);
                    if restarted && let Some(acp) = self.acp() {
                        acp.pending = Some(pending);
                        self.acp_begin_turn();
                    }
                }
            }
            // A start that failed frees the panel: nothing runs, the next message starts again.
            if !restarted {
                self.acp_end_process(false);
            }
        }
        if ended || (failed && !restarted) {
            if let Some((_, (_, end))) = self.assistant.turn_times.iter_mut().next_back() {
                end.get_or_insert_with(Instant::now);
            }
            self.assistant_answer_asked(Answer::Refused);
            // The selection the agent leaves is not the person's: no chip for it.
            self.assistant.piece_dismissed = self.selected_panels();
            self.assistant_send_queued(ctx);
        }
    }

    /// The stretch of text being shown is tidied once it is whole (the marks are cleaned from
    /// the whole stretch, not from each piece as it comes).
    fn acp_close_text(&mut self) {
        let Some(at) = self.acp().and_then(|acp| acp.open_model) else {
            return;
        };
        if let Some(Entry::Model(shown)) = self.assistant.entries.get_mut(at) {
            *shown = tidy(shown);
        }
        if let Some(last) = self.assistant.replies.last_mut() {
            *last = tidy(last);
        }
        if let Some(acp) = self.acp() {
            acp.open_model = None;
        }
    }

    /// A step of the agent is answered by the window: its card gets the window's own result,
    /// the pictures in particular. The agent's word of the call opens the card, by another
    /// way: when it has not come yet, the result waits for it (`agent_hub` calls this).
    pub(crate) fn acp_mirror(
        &mut self,
        ctx: &egui::Context,
        tool: &str,
        result: fashioncraft::agent::ToolResult,
    ) {
        // The latest open card of that tool: the agent may run several in a row.
        let open: Vec<usize> = self
            .assistant
            .acp
            .as_ref()
            .map(|acp| acp.open_tools.iter().map(|(_, at)| *at).collect())
            .unwrap_or_default();
        let found = open.iter().rposition(|at| {
            matches!(self.assistant.entries.get(*at), Some(Entry::Tool { name, .. }) if name == tool)
        });
        match found.map(|at| open[at]) {
            Some(at) => {
                if let Some(acp) = self.acp() {
                    acp.open_tools.retain(|(_, card)| *card != at);
                }
                self.acp_fill_card(ctx, at, result);
            }
            None => {
                let pictures = result
                    .content
                    .iter()
                    .filter(|c| matches!(c, fashioncraft::agent::Content::Image { .. }))
                    .count();
                self.assistant_log(
                    json!({"result_window": tool, "pictures": pictures, "before_its_card": true}),
                );
                if let Some(acp) = self.acp() {
                    // Only the last answer of a tool waits: an earlier one is a call the agent
                    // never reported.
                    acp.mirrors.retain(|(seen, _)| seen != tool);
                    acp.mirrors.push((tool.to_owned(), result));
                }
            }
        }
    }

    /// The card at `at` gets what the window answered: the outcome, the pictures, its time.
    fn acp_fill_card(
        &mut self,
        ctx: &egui::Context,
        at: usize,
        result: fashioncraft::agent::ToolResult,
    ) {
        let pictures: Vec<egui::TextureHandle> = result
            .content
            .iter()
            .enumerate()
            .filter_map(|(i, content)| match content {
                fashioncraft::agent::Content::Image { data, .. } => {
                    picture(ctx, data, format!("assistant-{at}-{i}"))
                }
                _ => None,
            })
            .collect();
        let is_error = result.is_error;
        let text = result.joined_text();
        self.assistant_log(
            json!({"result_window": at, "error": is_error, "pictures": pictures.len()}),
        );
        let template = &self.project.template;
        if let Some(Entry::Tool {
            name,
            outcome,
            pictures: shown,
            started,
            seconds,
            names,
            ..
        }) = self.assistant.entries.get_mut(at)
        {
            *outcome = Some((is_error, text));
            *shown = pictures;
            *seconds = Some(started.elapsed().as_secs_f32());
            if name == "check_garment" {
                *names = template
                    .panels
                    .iter()
                    .map(|p| (p.id.clone(), p.name.clone()))
                    .collect();
            }
        }
    }

    /// Picks one of the agent's settings (its model, its reasoning level): the agent confirms
    /// it with its next settings, and the header follows.
    pub(super) fn acp_set_config(&mut self, id: &str, value: &str) {
        let Some(acp) = self.acp() else { return };
        let mut problem = None;
        match acp.session.set_config(id, value) {
            None => problem = Some("The agent has no session to set.".to_owned()),
            Some(request) => {
                if let Some(process) = acp.process.as_mut()
                    && let Err(e) = process.send(&request)
                {
                    problem = Some(e);
                }
            }
        }
        if let Some(e) = problem {
            self.assistant.entries.push(Entry::Problem(e));
        }
    }

    /// A picture of the 3D view for the next message: asked of the window as the `screenshot`
    /// tool is (drawn for the purpose, whatever the window's state), attached when it comes.
    pub(super) fn acp_attach_view(&mut self) {
        if self
            .assistant
            .acp
            .as_ref()
            .is_none_or(|acp| acp.shot.is_some())
        {
            return; // no agent, or a picture is on its way
        }
        let (reply, answer) = mpsc::channel();
        let job = Job {
            name: "screenshot".into(),
            arguments: json!({"area": "view"}),
            reply,
            from: "Assistant",
            state: Arc::new(AtomicU8::new(QUEUED)),
            chat: false,
        };
        if self.agent.sender().send(job).is_err() {
            self.assistant
                .entries
                .push(Entry::Problem("FashionCraft is closing".into()));
            return;
        }
        if let Some(acp) = self.acp() {
            acp.shot = Some(answer);
        }
    }

    /// The agent's menus: its model and its reasoning level, as it offers them (nothing to pick
    /// before it is connected). `place` tells the header's from the ones beside the message box.
    pub(super) fn acp_menus(&mut self, ui: &mut egui::Ui, place: &str) {
        let Some(acp) = self.assistant.acp.as_ref() else {
            // Explicit opt-in before a first message, including unsaved projects. Do not
            // start Pi just because the user opened the settings page.
            if ui
                .button(format!("Pi · {}…", i18n::tr(self.prefs.language, "Model")))
                .clicked()
            {
                let opening = self.assistant_opening_notes(true);
                let at = self.assistant.entries.len();
                self.acp_start(ui.ctx(), &opening, at, false);
            }
            if place == "settings"
                && let Some(Entry::Problem(message)) = self.assistant.entries.last()
            {
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
            return;
        };
        if !acp.list_only && !acp.replay_done && acp.config.is_empty() {
            ui.spinner();
            return;
        }
        let lang = self.prefs.language;
        let (models, model) = acp.choices("model");
        let (levels, level) = acp.choices("thinkingLevel");
        let level = level.or_else(|| acp.thinking().map(str::to_owned));
        let mut picked = None;
        let own = i18n::tr(lang, "its own model");
        if models.is_empty() {
            let shown = model
                .as_deref()
                .map(fashioncraft::assistant::model_name)
                .unwrap_or_else(|| own.to_owned());
            ui.label(egui::RichText::new(shown).size(12.).weak());
        } else {
            let shown = model
                .as_deref()
                .map(fashioncraft::assistant::model_name)
                .unwrap_or_default();
            let search_id = egui::Id::new(("acp.model.search", place));
            egui::ComboBox::from_id_salt(("acp.model", place))
                .selected_text(shown)
                .width(if place == "settings" { 190. } else { 110. })
                .height(290.)
                .truncate()
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    ui.set_width((ui.ctx().content_rect().width() - 36.).clamp(150., 420.));
                    // Keep the search visible even hundreds of rows down the catalogue.
                    let mut search =
                        ui.data(|data| data.get_temp::<String>(search_id).unwrap_or_default());
                    ui.add(
                        egui::TextEdit::singleline(&mut search)
                            .desired_width(f32::INFINITY)
                            .hint_text(i18n::tr(lang, "Search…")),
                    );
                    ui.data_mut(|data| data.insert_temp(search_id, search.clone()));
                    let needle = search.trim().to_lowercase();
                    let filtered: Vec<_> = models
                        .iter()
                        .filter(|(id, name)| model_matches(id, name, &needle))
                        .collect();
                    ui.weak(format!("{} / {}", filtered.len(), models.len()));
                    let height = ui.spacing().interact_size.y.max(
                        ui.text_style_height(&egui::TextStyle::Button)
                            + 2. * ui.spacing().button_padding.y,
                    );
                    egui::ScrollArea::vertical()
                        .max_height(190.)
                        .id_salt((place, &needle))
                        .show_rows(ui, height, filtered.len(), |ui, rows| {
                            for row in rows {
                                let (value, name) = filtered[row];
                                if ui
                                    .add_sized(
                                        [ui.available_width(), height],
                                        egui::Button::selectable(
                                            model.as_deref() == Some(value.as_str()),
                                            name,
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(value)
                                    .clicked()
                                {
                                    picked = Some(("model", value.clone()));
                                    ui.data_mut(|d| d.remove_temp::<String>(search_id));
                                    ui.close();
                                }
                            }
                        });
                })
                .response
                .on_hover_text(model.as_deref().unwrap_or_default());
        }
        // The header of a narrow panel has no room for the level: it is under the message box.
        let narrow = place == "header" && ui.max_rect().width() < 420.;
        if !levels.is_empty() && !narrow {
            egui::ComboBox::from_id_salt(("acp.thinking", place))
                .selected_text(level.clone().unwrap_or_default())
                .show_ui(ui, |ui| {
                    for (value, name) in &levels {
                        if ui
                            .selectable_label(level.as_deref() == Some(value.as_str()), name)
                            .clicked()
                        {
                            picked = Some(("thinkingLevel", value.clone()));
                        }
                    }
                });
        }
        if let Some((id, value)) = picked {
            self.acp_set_config(id, &value);
        }
    }

    /// The picture the window drew becomes a file waiting on the chips, as a pasted one does.
    fn acp_attach_shot(&mut self, result: fashioncraft::agent::ToolResult) {
        let picture = result
            .content
            .into_iter()
            .find_map(|content| match content {
                fashioncraft::agent::Content::Image { data, .. } => {
                    fashioncraft::agent::unbase64(&data)
                }
                _ => None,
            });
        match picture {
            Some(bytes) => {
                self.assistant_attach(fashioncraft::attachments::from_bytes("view.png", &bytes));
            }
            None => self.assistant.entries.push(Entry::Problem(
                "The view could not be captured: nothing was attached.".into(),
            )),
        }
    }

    /// Asks the adapter for the conversations it kept for this project, and opens their list.
    pub(super) fn acp_history(&mut self, ctx: &egui::Context) {
        if self.assistant.acp.is_none() {
            // New chat ended the agent: it starts for the list alone, no conversation opens.
            let at = self.assistant.entries.len();
            if !self.acp_start(ctx, &[], at, true) {
                return;
            }
        }
        let Some(acp) = self.acp() else {
            return;
        };
        acp.history_open = true;
        acp.history_at = ctx.input(|i| i.time);
        // A project without a file has no conversation of its own: the adapter would answer with
        // every project's (no project to filter by), and none is this one's.
        if acp.project.is_empty() {
            acp.history.clear();
            return;
        }
        // The agent is starting: the list goes once it answered `initialize` (acp_poll).
        if acp.session.agent().is_empty() {
            acp.history_wanted = true;
            return;
        }
        match acp.session.history(Some(&acp.project)) {
            Ok(request) => {
                if let Some(process) = acp.process.as_mut() {
                    let _ = process.send(&request);
                }
            }
            Err(e) => self.assistant.entries.push(Entry::Problem(e)),
        }
    }

    /// The list of the project's past conversations: a click resumes one (the conversation
    /// comes back into the panel, and the agent keeps its memory of it).
    pub(super) fn acp_history_popup(&mut self, ui: &mut egui::Ui, at: egui::Pos2) {
        use fashioncraft::acp::Conversation;
        let lang = self.prefs.language;
        let history: Vec<Conversation> = self
            .assistant
            .acp
            .as_ref()
            .map(|acp| acp.history.clone())
            .unwrap_or_default();
        let mut resume = None;
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let mut any_clicked = false;
        egui::Area::new(egui::Id::new("assistant.acp.history"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                let response = egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(340.);
                    ui.set_min_width(240.);
                    ui.label(egui::RichText::new(i18n::tr(lang, "Past conversations")).strong());
                    if history.is_empty() {
                        ui.label(
                            egui::RichText::new(i18n::tr(
                                lang,
                                "No conversation of this project yet",
                            ))
                            .weak(),
                        );
                    }
                    egui::ScrollArea::vertical()
                        .max_height(260.)
                        .show(ui, |ui| {
                            for conversation in &history {
                                let title = if conversation.title.trim().is_empty() {
                                    i18n::tr(lang, "A conversation")
                                } else {
                                    conversation.title.as_str()
                                };
                                let text =
                                    format!("{} · {}", title, when(&conversation.last, lang));
                                if ui
                                    .selectable_label(false, text)
                                    .on_hover_text(truncate(&conversation.last, 25))
                                    .clicked()
                                {
                                    resume = Some(conversation.session_id.clone());
                                }
                            }
                        });
                });
                any_clicked = response.response.hovered() || response.response.clicked();
            });
        let opened_now = self
            .assistant
            .acp
            .as_ref()
            .is_some_and(|acp| acp.history_at == ui.input(|i| i.time));
        let area = ui
            .ctx()
            .memory(|m| m.area_rect(egui::Id::new("assistant.acp.history")));
        if let Some(area) = area
            && !opened_now
            && ui.input(|i| i.pointer.any_click())
            && !any_clicked
            && ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| !area.contains(p))
        {
            close = true;
        }
        if let Some(id) = resume {
            let ctx = ui.ctx().clone();
            self.acp_resume(&ctx, id);
        }
        if close && let Some(acp) = self.acp() {
            acp.history_open = false;
        }
        // An agent started for the list alone ends with it.
        if close && self.assistant.acp.as_ref().is_some_and(|acp| acp.list_only) {
            self.acp_end_process(false);
        }
    }

    /// Resumes a past conversation of this project: the panel forgets what it shows, the agent
    /// starts again on that session, and its replay fills the panel.
    pub(super) fn acp_resume(&mut self, ctx: &egui::Context, session_id: String) {
        let project = self.assistant_project_key();
        if project.is_empty() {
            return;
        }
        self.assistant_new_conversation();
        self.prefs.ai.agent_sessions.insert(project, session_id);
        self.prefs_dirty = true;
        let at = self.assistant.entries.len();
        let opening = self.assistant_opening_notes(true);
        self.acp_start(ctx, &opening, at, false);
    }

    /// Ends the agent's process: in the background while the window goes on (its stdin closes
    /// now, the rest on a thread that quits joins), or here when it quits. The conversation
    /// stays as shown either way; a later message starts the agent again.
    fn acp_end_process(&mut self, wait: bool) {
        let Some(mut acp) = self.assistant.acp.take() else {
            return;
        };
        if let Some(process) = acp.process.take() {
            if wait {
                let _ = process.stop();
            } else if let Ok(ending) = process.begin_stop() {
                ENDING
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(ending);
            }
            // A thread that could not be started dropped the process: its group was killed.
        }
    }

    /// New chat: the agent and its Pi end, the project forgets this conversation (the next
    /// message starts a fresh one), and the next message starts fresh ones.
    pub(super) fn acp_new_conversation(&mut self) {
        let project = self.assistant_project_key();
        if self.prefs.ai.agent_sessions.remove(&project).is_some() {
            self.prefs_dirty = true;
        }
        self.acp_end_process(false);
    }

    /// FashionCraft quits: the agent and everything it started end before the window goes,
    /// with the ones still being ended in the background.
    pub(super) fn acp_shutdown(&mut self) {
        self.acp_end_process(true);
        let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
        for handle in ending.drain(..) {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fashioncraft::attachments::{Kind, Payload};
    use std::ffi::{OsStr, OsString};

    /// The value a command gives `name`: `Some` when set, `None` when removed.
    fn env(command: &Command, name: &str) -> Option<OsString> {
        command
            .get_envs()
            .find(|(k, _)| *k == OsStr::new(name))
            .unwrap()
            .1
            .map(OsStr::to_owned)
    }

    #[test]
    fn a_message_with_a_picture_goes_as_text_and_an_image_block() {
        assert_eq!(
            prompt_parts("Draft this.", &[]),
            ("Draft this.".to_owned(), Vec::new())
        );
        let picture = Attachment {
            name: "look.png".into(),
            kind: Kind::Image,
            payload: Payload::Image {
                png_base64: "AA==".into(),
                width: 2,
                height: 1,
            },
            path: None,
        };
        // As for the other providers: the attachment's line, then the person's words.
        let (text, images) = prompt_parts("Draft this.", &[picture]);
        assert_eq!(
            text,
            "Attached: look.png (image, picture, 2 × 1 px) (the picture follows)\n\nDraft this."
        );
        assert_eq!(
            images,
            vec![Image {
                mime: "image/png".into(),
                base64: "AA==".into()
            }]
        );
    }

    #[test]
    fn the_adapter_runs_with_pi_and_node_first_and_only_the_agents_variables() {
        let programs = Programs {
            node: "/nvm/bin/node".into(),
            pi: "/nvm/bin/pi".into(),
            adapter: "/app/agent-pi/acp/fashioncraft-acp.mjs".into(),
            cli: "/app/fashioncraft-cli".into(),
            cli_args: vec![],
        };
        // The temporary folder is the caller's, alive for as long as the adapter runs.
        let temp = cli_process::tempdir().unwrap();
        let mut command = adapter_command(&programs, Path::new("/session/pi-agent"), temp.path());
        let tmp = env(&command, "TMPDIR")
            .or_else(|| env(&command, "TEMP"))
            .expect("a temporary folder");
        assert!(
            std::path::Path::new(&tmp).is_dir(),
            "the adapter's TMPDIR exists while it runs: {tmp:?}"
        );
        assert_eq!(command.get_program(), OsStr::new("/nvm/bin/node"));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["/app/agent-pi/acp/fashioncraft-acp.mjs"]);
        assert_eq!(
            command.get_current_dir(),
            Some(Path::new("/session/pi-agent/work"))
        );
        let path: Vec<PathBuf> = std::env::split_paths(&env(&command, "PATH").unwrap()).collect();
        assert_eq!(
            &path[..2],
            [PathBuf::from("/nvm/bin"), PathBuf::from("/nvm/bin")],
            "pi and node first"
        );
        assert_eq!(
            env(&command, "FASHIONCRAFT_ACP_DIR").as_deref(),
            Some(OsStr::new("/session/pi-agent"))
        );
        assert_eq!(
            env(&command, "FASHIONCRAFT_ACP_PROFILE").as_deref(),
            Some(OsStr::new("fashioncraft"))
        );
        // FashionCraft's other variables never reach the adapter, whichever are set here; only
        // the agent's own and the session folder do (the CLI finds the window through it).
        for (key, value) in command.get_envs() {
            let key = key.to_string_lossy();
            if key.starts_with("FASHIONCRAFT_") && value.is_some() {
                assert!(
                    key.starts_with("FASHIONCRAFT_ACP_") || key == "FASHIONCRAFT_DATA_DIR",
                    "{key} reaches the adapter"
                );
            }
        }
        command.env_remove("FASHIONCRAFT_DATA_DIR");
        assert_eq!(env(&command, "FASHIONCRAFT_DATA_DIR"), None);
    }

    #[test]
    fn catalogue_search_combines_provider_and_model_words() {
        assert!(model_matches(
            "provider/other/model",
            "Other Model",
            "model provider"
        ));
        assert!(!model_matches(
            "provider/other/model",
            "Other Model",
            "model missing"
        ));
        assert!(model_matches("a/b", "B", ""));
    }

    #[test]
    fn the_agent_tells_its_model_under_pi() {
        let mut chat = AcpChat {
            process: None,
            session: Session::new(),
            dir: PathBuf::new(),
            _temp: None,
            pending: None,
            work: String::new(),
            servers: Vec::new(),
            opening: String::new(),
            opened: true,
            started: Instant::now(),
            chat_checked: Instant::now(),
            chat_said: None,
            stopping: None,
            meta: json!({"pi": {"model": "zai/glm-5.4", "thinking": "high", "sessionId": "s"}}),
            config: Vec::new(),
            shot: None,
            mirrors: Vec::new(),
            project: String::new(),
            resume: None,
            show_replay: true,
            replay_at: 0,
            replayed: Vec::new(),
            replay_done: false,
            history: Vec::new(),
            history_open: false,
            history_at: 0.,
            history_wanted: false,
            list_only: false,
            open_model: None,
            open_tools: Vec::new(),
        };
        assert_eq!(chat.model(), Some("zai/glm-5.4"));
        assert_eq!(chat.thinking(), Some("high"));
        assert!(!chat.busy(), "no process, nothing runs");
        chat.meta = json!({"model": "flat/model", "thinking": "low"});
        assert_eq!(
            (chat.model(), chat.thinking()),
            (Some("flat/model"), Some("low")),
            "an agent that tells it flat"
        );
        chat.meta = Value::Null;
        assert_eq!((chat.model(), chat.thinking()), (None, None));
        // What the agent offered at Ready is what the header's menus pick from.
        chat.config = vec![acp::ConfigOption {
            id: "model".into(),
            name: "Model".into(),
            current: Some("zai/glm-5.4".into()),
            choices: vec![
                ("zai/glm-5.4".into(), "GLM-5.4".into()),
                ("zai/glm-5.3".into(), "GLM-5.3".into()),
            ],
        }];
        let (models, current) = chat.choices("model");
        assert_eq!((models.len(), current.as_deref()), (2, Some("zai/glm-5.4")));
        assert_eq!(chat.choices("thinkingLevel"), (Vec::new(), None));
    }

    #[test]
    fn a_resumed_conversation_comes_before_the_message_being_sent() {
        use std::collections::BTreeMap;
        // The panel: a chip and the message being sent (both from index 0), with its restore
        // point at the message.
        let mut live = vec![
            Entry::About(vec!["a dress".to_owned()]),
            Entry::You("Shorten the sleeve".to_owned()),
        ];
        let mut restore_points = BTreeMap::from([(1, "before"), (7, "later")]);
        let mut turn_times = BTreeMap::from([(1, (Instant::now(), None))]);
        let replayed = vec![
            Entry::You("Draft a dress".to_owned()),
            Entry::Model("Here it is.".to_owned()),
        ];
        let moved = place_replay(&mut live, replayed, 0, &mut restore_points, &mut turn_times);
        assert_eq!(moved, 2);
        // The resumed conversation first, the message after it: the agent's answer to it will
        // follow, in order.
        assert_eq!(live.len(), 4);
        assert!(matches!(&live[0], Entry::You(text) if text == "Draft a dress"));
        assert!(matches!(&live[1], Entry::Model(_)));
        assert!(matches!(&live[2], Entry::About(_)));
        assert!(matches!(&live[3], Entry::You(text) if text == "Shorten the sleeve"));
        // What was indexed from the message on follows it.
        assert_eq!(restore_points.keys().copied().collect::<Vec<_>>(), [3, 9]);
        assert_eq!(restore_points[&3], "before");
        assert_eq!(turn_times.keys().copied().collect::<Vec<_>>(), [3]);
        // A panel opened on nothing: the conversation goes at the end, nothing indexed moves.
        let mut empty: Vec<Entry> = Vec::new();
        let mut points = BTreeMap::<usize, &str>::new();
        let mut times = BTreeMap::<usize, (Instant, Option<Instant>)>::new();
        let moved = place_replay(
            &mut empty,
            vec![Entry::You("Draft a dress".to_owned())],
            0,
            &mut points,
            &mut times,
        );
        assert_eq!((moved, empty.len()), (1, 1));
        assert!(points.is_empty() && times.is_empty());
    }

    #[test]
    fn a_missing_program_is_named_with_its_fix() {
        // On this machine the lookup finds everything or names what is missing; never silent.
        let _ = acp_process::programs();
        assert!(
            acp_process::find_program("definitely-not-a-program", Some(OsStr::new("")), &[])
                .is_none()
        );
    }
}

/// A timestamp as the chat shows it: its date, or its time when it is today.
fn when(stamp: &str, _lang: i18n::Language) -> String {
    // The adapter writes ISO times; the date is enough to tell conversations apart.
    truncate(stamp, 10).replace('T', " ")
}

/// `text` cut at `max` characters, on a character boundary.
fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

/// Puts a replayed conversation back into the panel's entries, before the message being sent
/// (its entries begin at `at`): what was indexed from that message on moves after it. Returns
/// how many entries were placed.
fn place_replay<T>(
    live: &mut Vec<Entry>,
    replayed: Vec<Entry>,
    at: usize,
    restore_points: &mut std::collections::BTreeMap<usize, T>,
    turn_times: &mut std::collections::BTreeMap<usize, (Instant, Option<Instant>)>,
) -> usize {
    let at = at.min(live.len());
    let moved = replayed.len();
    live.splice(at..at, replayed);
    shift_keys(restore_points, at, moved);
    shift_keys(turn_times, at, moved);
    moved
}

/// Moves every key of `map` from `at` on by `moved`: entries were inserted at `at`.
fn shift_keys<T>(map: &mut std::collections::BTreeMap<usize, T>, at: usize, moved: usize) {
    let keys: Vec<usize> = map.range(at..).map(|(k, _)| *k).collect();
    for k in keys.into_iter().rev() {
        if let Some(value) = map.remove(&k) {
            map.insert(k + moved, value);
        }
    }
}
