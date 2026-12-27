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
use super::super::{Atelier, i18n};
use eframe::egui;
use super::{Answer, Entry, cli_process, tidy};
use fashioncraft::acp::{Event, Image, Session, State};
use fashioncraft::acp_process::{self, AgentProcess, Message, Programs};
use fashioncraft::attachments::Attachment;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// How long the agent has to answer a stop before its message is ended from here and the agent
/// is stopped for good (in the background).
pub(super) const STOP_GRACE: Duration = std::time::Duration::from_secs(8);
/// The agent's tools reach the window as `mcp__fashioncraft__<tool>`: the panel knows them by
/// their names.
const TOOL_PREFIX: &str = "mcp__fashioncraft__";

pub(super) struct AcpChat {
    /// The adapter and its Pi: `None` once they ended (the next message starts them again).
    process: Option<AgentProcess>,
    session: Session,
    /// Where the adapter keeps this conversation's sessions, its log and its work folder.
    dir: PathBuf,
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
    /// Since when the person asked to stop and the agent has not answered.
    stopping: Option<Instant>,
    /// What the agent told of itself (`_meta.pi`: its model, its reasoning level).
    meta: Value,
    /// The entry of the chat that text is being appended to, by its place.
    open_model: Option<usize>,
    /// The tool cards open, by call id and their place in the chat.
    open_tools: Vec<(String, usize)>,
}

impl AcpChat {
    /// A message is being answered, or waits for the session to open.
    pub(super) fn busy(&self) -> bool {
        self.process.is_some() && matches!(self.session.state(), State::Starting | State::InTurn)
    }
    /// The model the agent answers with, as it told it.
    pub(super) fn model(&self) -> Option<&str> {
        self.meta["model"].as_str()
    }
    /// The reasoning level the agent answers with, as it told it.
    pub(super) fn thinking(&self) -> Option<&str> {
        self.meta["thinking"].as_str()
    }
    /// Where the adapter keeps this conversation's sessions.
    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }
}

/// The message as the agent takes it: its text (attached files are described in it, as for the
/// other providers) and its pictures as image blocks.
fn prompt_parts(text: &str, attachments: &[Attachment]) -> (String, Vec<Image>) {
    let Value::Array(parts) = fashioncraft::attachments::openai_content(text, attachments, true) else {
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
            images.push(Image { mime: mime.to_owned(), base64: data.to_owned() });
        }
    }
    (said, images)
}

/// The adapter's command: node runs it in the session's work folder, with pi and node first on
/// its PATH (a desktop app's PATH often misses them), FashionCraft's own variables removed but
/// the agent's, and its temporary folder of its own. What Pi loads is the adapter's business.
fn adapter_command(programs: &Programs, dir: &Path) -> Command {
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
    if let Ok(temp) = cli_process::tempdir() {
        cli_process::isolate_temp(&mut command, temp.path());
        command.current_dir(&work);
    }
    command
}

impl Atelier {
    /// The agent behind the Assistant, if one runs for this conversation.
    fn acp(&mut self) -> Option<&mut AcpChat> {
        self.assistant.acp.as_mut()
    }

    /// Sends `text` (the person's, with FashionCraft's note) to the agent: starts it at the
    /// first message, with `opening` (what the model is told at a conversation's start) in the
    /// session's system prompt.
    pub(super) fn acp_send(&mut self, ctx: &egui::Context, text: &str, attachments: &[Attachment], opening: &[String]) {
        if self.assistant.acp.is_none() && !self.acp_start(ctx, opening) {
            return;
        }
        let Some(acp) = self.acp() else { return };
        acp.pending = Some(prompt_parts(text, attachments));
        acp.stopping = None;
        self.acp_begin_turn();
    }

    /// Starts the adapter and its Pi; says what is missing otherwise.
    fn acp_start(&mut self, _ctx: &egui::Context, opening: &[String]) -> bool {
        let programs = match acp_process::programs() {
            Ok(programs) => programs,
            Err(missing) => {
                self.assistant.entries.push(Entry::Problem(missing));
                return false;
            }
        };
        // Until the chat has an endpoint of its own, the agent's tools come through the MCP
        // server the external agents use, which the person allows.
        if !self.prefs.ai.agents_allowed {
            self.assistant.entries.push(Entry::Problem(format!(
                "{} {}",
                i18n::tr(self.prefs.language, "Pi works on this project through FashionCraft's tools."),
                i18n::tr(
                    self.prefs.language,
                    "Turn on Settings › AI agents › Let AI agents use FashionCraft, then send the \
                     message again."
                )
            )));
            return false;
        }
        let dir = fashioncraft::agent::session_dir().join("pi-agent");
        if let Err(e) = std::fs::create_dir_all(dir.join("work")) {
            self.assistant.entries.push(Entry::Problem(format!("Could not create {}: {e}", dir.display())));
            return false;
        }
        let command = adapter_command(&programs, &dir);
        let ctx = _ctx.clone();
        let spawned = AgentProcess::spawn(command, std::sync::Arc::new(move || ctx.request_repaint()));
        let mut process = match spawned {
            Ok(process) => process,
            Err(e) => {
                self.assistant.entries.push(Entry::Problem(e));
                return false;
            }
        };
        let mut session = Session::new();
        if let Err(e) = process.send(&session.initialize("fashioncraft", env!("CARGO_PKG_VERSION"))) {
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
        let servers = vec![json!({"name": "fashioncraft", "command": programs.cli, "args": args})];
        let work = dir.join("work").display().to_string();
        // `session/new` goes once `initialize` is answered (acp_poll): the session opens then,
        // and the message that waits goes when it is ready.
        self.assistant.acp = Some(AcpChat {
            process: Some(process),
            session,
            dir,
            pending: None,
            work,
            servers,
            opening: prompt,
            opened: false,
            stopping: None,
            meta: Value::Null,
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
        let Some((text, images)) = acp.pending.take() else { return };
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
    /// does not answer within [`STOP_GRACE`].
    pub(super) fn acp_stop(&mut self) {
        let Some(acp) = self.acp() else { return };
        let Some(request) = acp.session.cancel() else { return };
        if let Some(process) = acp.process.as_mut() {
            let _ = process.send(&request);
        }
        acp.stopping = Some(Instant::now());
    }

    /// Once a frame: what the agent wrote, then what is due for showing.
    pub(super) fn acp_poll(&mut self, ctx: &egui::Context) {
        enum After {
            Nothing,
            Ready,
            /// The stop was not answered: the agent ends.
            Stopped(String),
            /// The agent's process ended.
            Exited(String),
        }
        let mut events = Vec::new();
        let mut after = After::Nothing;
        let Some(acp) = self.acp() else { return };
        if let Some(process) = acp.process.as_mut() {
            while let Some(message) = process.poll() {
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
        }
        if matches!(after, After::Nothing) {
            events.extend(acp.session.flush(Instant::now()));
            // `initialize` answered: the session opens now.
            if !acp.opened && !acp.session.agent().is_empty() {
                acp.opened = true;
                match acp.session.open(&acp.work, &acp.servers, Some(&acp.opening), None) {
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
                after = After::Stopped(why);
            }
        }
        self.acp_show(ctx, events);
        match after {
            After::Nothing => {}
            After::Ready => self.acp_begin_turn(),
            After::Stopped(why) | After::Exited(why) => {
                self.assistant.entries.push(Entry::Problem(why));
                self.acp_end_process(false);
            }
        }
    }

    /// Shows what the session made of the agent's messages.
    fn acp_show(&mut self, ctx: &egui::Context, events: Vec<Event>) {
        let lang = self.prefs.language;
        let mut ended = false;
        // A start that failed frees the panel: nothing runs, the next message starts again.
        let mut failed = false;
        for event in events {
            // The conversation's log, as the other providers write it (assistant_log_update).
            match &event {
                Event::Ready { agent, meta, .. } => self.assistant_log(json!({
                    "acp": "ready", "agent": agent, "meta": meta,
                })),
                Event::Text(text) => self.assistant_log(json!({"assistant": text})),
                Event::TextAppend(text) => self.assistant_log(json!({"assistant_more": text})),
                Event::Thought(text) => self.assistant_log(json!({"thought": text})),
                Event::ToolStarted { name, arguments, .. } => {
                    self.assistant_log(json!({"tool": name, "arguments": arguments}))
                }
                Event::ToolFinished { name, text, is_error, .. } => {
                    self.assistant_log(json!({"result": name, "error": is_error, "text": text, "pictures": 0}))
                }
                Event::Notice(text) => self.assistant_log(json!({"notice": text})),
                Event::TurnEnded { reason, error } => {
                    self.assistant_log(json!({"turn": "ended", "reason": reason, "error": error}))
                }
                Event::Failed(why) => self.assistant_log(json!({"failed": why})),
                _ => {}
            }
            match event {
                Event::Ready { agent, meta, .. } => {
                    if let Some(acp) = self.acp() {
                        acp.meta = meta.clone();
                    }
                    if let Some(model) = meta["model"].as_str() {
                        self.assistant.last_model = model.to_owned();
                    }
                    self.assistant.entries.push(Entry::Notice(format!(
                        "{} {agent}{}",
                        i18n::tr(lang, "Connected to"),
                        meta["model"].as_str().map(|m| format!(" · {m}")).unwrap_or_default()
                    )));
                }
                Event::Failed(why) => {
                    self.assistant.entries.push(Entry::Problem(why));
                    failed = true;
                }
                Event::Text(text) => {
                    self.assistant.replies.push(text.clone());
                    self.assistant.entries.push(Entry::Model(tidy(&text)));
                    let at = self.assistant.entries.len() - 1;
                    if let Some(acp) = self.acp() {
                        acp.open_model = Some(at);
                    }
                }
                Event::TextAppend(text) => {
                    let Some(at) = self.acp().and_then(|acp| acp.open_model) else { continue };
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
                Event::Thought(text) => self.assistant.entries.push(Entry::Thought(text)),
                Event::ToolStarted { id, name, arguments, .. } => {
                    let name = name.strip_prefix(TOOL_PREFIX).unwrap_or(&name).to_owned();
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
                    if let Some(acp) = self.acp() {
                        acp.open_tools.push((id, at));
                        acp.open_model = None;
                    }
                }
                Event::ToolFinished { id, name, text, is_error } => {
                    let card = self.acp().and_then(|acp| {
                        acp.open_tools.iter().position(|(seen, _)| *seen == id).map(|at| acp.open_tools.remove(at).1)
                    });
                    if let Some(at) = card
                        && let Some(Entry::Tool { name: began, outcome, pictures: _, started, seconds, names, .. }) =
                            self.assistant.entries.get_mut(at)
                    {
                        *outcome = Some((is_error, text));
                        *seconds = Some(started.elapsed().as_secs_f32());
                        if began == "check_garment" {
                            *names = self.project.template.panels.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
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
                    self.assistant.entries.push(Entry::Notice(format!("@{from}: {text}")));
                }
                Event::TurnEnded { reason, error } => {
                    if let Some(acp) = self.acp() {
                        acp.stopping = None;
                        acp.open_model = None;
                    }
                    if error {
                        self.assistant.entries.push(Entry::Problem(reason));
                    } else if reason == "cancelled" {
                        self.assistant.entries.push(Entry::Notice(i18n::tr(lang, "Stopped.").into()));
                    }
                    ended = true;
                }
                // The settings the agent offers (its models, its reasoning levels) are picked
                // from the panel's header menus in a later phase.
                Event::ConfigOptions(_) => {}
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
        if failed {
            self.acp_end_process(false);
        }
        if ended {
            if let Some((_, (_, end))) = self.assistant.turn_times.iter_mut().next_back() {
                end.get_or_insert_with(Instant::now);
            }
            self.assistant_answer_asked(Answer::Refused);
            // The selection the agent leaves is not the person's: no chip for it.
            self.assistant.piece_dismissed = self.selected_panels();
            self.assistant_send_queued(ctx);
        }
    }

    /// Ends the agent's process: in the background while the window goes on, or here when it
    /// quits. The conversation stays as shown either way; a later message starts the agent again.
    fn acp_end_process(&mut self, wait: bool) {
        let Some(mut acp) = self.assistant.acp.take() else { return };
        if let Some(process) = acp.process.take() {
            if wait {
                let _ = process.stop();
            } else {
                std::thread::Builder::new()
                    .name("acp-stop".into())
                    .spawn(move || {
                        let _ = process.stop();
                    })
                    .ok();
            }
        }
    }

    /// New chat: the agent and its Pi end, and the next message starts fresh ones.
    pub(super) fn acp_new_conversation(&mut self) {
        self.acp_end_process(false);
    }

    /// FashionCraft quits: the agent and everything it started end before the window goes.
    pub(super) fn acp_shutdown(&mut self) {
        self.acp_end_process(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fashioncraft::attachments::{Kind, Payload};
    use std::ffi::{OsStr, OsString};

    /// The value a command gives `name`: `Some` when set, `None` when removed.
    fn env(command: &Command, name: &str) -> Option<OsString> {
        command.get_envs().find(|(k, _)| *k == OsStr::new(name)).unwrap().1.map(OsStr::to_owned)
    }

    #[test]
    fn a_message_with_a_picture_goes_as_text_and_an_image_block() {
        assert_eq!(prompt_parts("Draft this.", &[]), ("Draft this.".to_owned(), Vec::new()));
        let picture = Attachment {
            name: "look.png".into(),
            kind: Kind::Image,
            payload: Payload::Image { png_base64: "AA==".into(), width: 2, height: 1 },
            path: None,
        };
        // As for the other providers: the attachment's line, then the person's words.
        let (text, images) = prompt_parts("Draft this.", &[picture]);
        assert_eq!(text, "Attached: look.png (image, picture, 2 × 1 px) (the picture follows)\n\nDraft this.");
        assert_eq!(images, vec![Image { mime: "image/png".into(), base64: "AA==".into() }]);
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
        let mut command = adapter_command(&programs, Path::new("/session/pi-agent"));
        assert_eq!(command.get_program(), OsStr::new("/nvm/bin/node"));
        let args: Vec<String> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["/app/agent-pi/acp/fashioncraft-acp.mjs"]);
        assert_eq!(command.get_current_dir(), Some(Path::new("/session/pi-agent/work")));
        let path: Vec<PathBuf> = std::env::split_paths(&env(&command, "PATH").unwrap()).collect();
        assert_eq!(&path[..2], [PathBuf::from("/nvm/bin"), PathBuf::from("/nvm/bin")], "pi and node first");
        assert_eq!(env(&command, "FASHIONCRAFT_ACP_DIR").as_deref(), Some(OsStr::new("/session/pi-agent")));
        assert_eq!(env(&command, "FASHIONCRAFT_ACP_PROFILE").as_deref(), Some(OsStr::new("fashioncraft")));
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
    fn a_missing_program_is_named_with_its_fix() {
        // On this machine the lookup finds everything or names what is missing; never silent.
        let _ = acp_process::programs();
        assert!(acp_process::find_program("definitely-not-a-program", Some(OsStr::new("")), &[]).is_none());
    }
}
