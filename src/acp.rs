//! The Agent Client Protocol on FashionCraft's side (https://agentclientprotocol.com): JSON-RPC
//! 2.0, one message per line, the app the client and the agent a subprocess it starts. The first
//! agent is the Pi adapter of `agent-pi/`; the contract both honour is
//! `docs/pi-agent-chat-plan.md` §3.2. Here: what the agent says ([`Incoming`]), what the app asks
//! ([`Session`]) and what the panel shows ([`Event`]). No egui and no process: `acp_process` runs
//! the agent, `atelier/assistant_acp` draws the events.
//!
//! The agent owns the tool loop: its tool calls reach the open window through the MCP server the
//! app hands over in `session/new`, so nothing here runs a tool. What a turn shows is the agent's
//! text as it streams, its reasoning, a card per tool call (found again by `toolCallId`, whatever
//! came between), and how the message ended.

use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// ACP's protocol version.
pub const PROTOCOL_VERSION: u64 = 1;
/// The agent's text and thoughts are shown at most this often: the panel repaints per flush.
pub const FLUSH_EVERY: Duration = Duration::from_millis(40);
/// …or as soon as this many characters wait.
pub const FLUSH_CHARS: usize = 200;
/// The longest tool output kept for a card.
pub const MAX_OUTPUT: usize = 2000;
/// What a tool card says when the turn ended before the agent reported its result.
pub const OUTCOME_UNKNOWN: &str = "No result was reported for this call: the outcome is unknown. Check the project before \
     retrying.";

/// The status of a tool call as the agent reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl ToolStatus {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
    fn ended(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// One choice the agent offers for a session setting (its model, its reasoning level).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    /// The value in effect, as the agent last confirmed it.
    pub current: Option<String>,
    /// `(value, name)` of each choice.
    pub choices: Vec<(String, String)>,
}

/// One answer an agent accepts to a permission question of its own: `allow_once`, `allow_always`,
/// `reject_once` or `reject_always`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// A past conversation the agent kept (an adapter extension, `history`): its id at the agent,
/// the first line of the message that began it, when it was last used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub session_id: String,
    pub title: String,
    pub last: String,
}

/// A picture sent with a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub mime: String,
    /// Base64, without line breaks.
    pub base64: String,
}

/// One message read from the agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// The reply to one of our requests: `result`, or the error's code and message.
    Reply {
        id: u64,
        result: Result<Value, (i64, String)>,
    },
    /// Text the agent streams (`thought`: its reasoning).
    Text {
        thought: bool,
        text: String,
    },
    /// A message the person sent, as the agent replays a session it resumed.
    UserText {
        text: String,
    },
    /// A tool call, or news about one. `name` is `_meta.tool.name` (the adapter's contract), else
    /// the title; `title` is what the card shows; `input` its arguments; `output` what it
    /// returned so far; `notice`: a card with no tool behind it (the adapter's loop breaker).
    Tool {
        id: String,
        status: ToolStatus,
        name: Option<String>,
        title: Option<String>,
        input: Option<Value>,
        output: Option<String>,
        notice: bool,
    },
    /// A message from another agent that set this one to work (a mesh extension).
    Peer {
        from: String,
        text: String,
    },
    /// A turn the agent started on its own ended (`stopReason`).
    TurnEnded {
        reason: String,
    },
    /// The agent asks before running one of its own tools.
    Permission {
        id: Value,
        title: String,
        options: Vec<PermissionOption>,
    },
    ConfigOptions(Vec<ConfigOption>),
    ModelChanged(String),
    /// What the agent says of its login.
    AuthStatus(String),
    /// A request the app does not serve (file system, terminal): it answers "method not found".
    Unsupported {
        id: Value,
        method: String,
    },
    /// Anything else the app has no use for.
    Ignored,
}

/// Reads one line of the agent. `None` when it is not a JSON object (a diagnostic is not a
/// frame); [`Incoming::Ignored`] for a frame the app does not act on.
pub fn parse(line: &str) -> Option<Incoming> {
    let message: Value = serde_json::from_str(line.trim()).ok()?;
    if !message.is_object() {
        return None;
    }
    let method = message.get("method").and_then(Value::as_str);
    match (method, message.get("id")) {
        (None, Some(id)) => {
            // The app numbers its requests; a reply to anything else is not ours.
            let id = id.as_u64()?;
            let result = match message.get("error") {
                Some(error) => Err((
                    error.get("code").and_then(Value::as_i64).unwrap_or(0),
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("error")
                        .to_owned(),
                )),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            Some(Incoming::Reply { id, result })
        }
        (Some("session/update"), None) => Some(session_update(message.pointer("/params/update")?)),
        (Some("session/request_permission"), Some(id)) => {
            let call = message.pointer("/params/toolCall");
            let title = call
                .and_then(|c| c.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let options = message
                .pointer("/params/options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(16)
                .filter_map(|o| {
                    Some(PermissionOption {
                        id: o.get("optionId")?.as_str()?.to_owned(),
                        name: o
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        kind: o
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    })
                })
                .collect();
            Some(Incoming::Permission {
                id: id.clone(),
                title,
                options,
            })
        }
        (Some("_auth/status_update"), None) => Some(
            message
                .pointer("/params/authStatus/label")
                .and_then(Value::as_str)
                .map(|l| Incoming::AuthStatus(l.to_owned()))
                .unwrap_or(Incoming::Ignored),
        ),
        (Some(method), Some(id)) => Some(Incoming::Unsupported {
            id: id.clone(),
            method: method.to_owned(),
        }),
        _ => Some(Incoming::Ignored),
    }
}

fn session_update(update: &Value) -> Incoming {
    let text = |key: &str| update.get(key).and_then(Value::as_str).map(str::to_owned);
    match update.get("sessionUpdate").and_then(Value::as_str) {
        Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
            match update.get("content").and_then(content_text) {
                Some(text) => Incoming::Text {
                    thought: kind == "agent_thought_chunk",
                    text,
                },
                None => Incoming::Ignored,
            }
        }
        Some("user_message_chunk") => match update.get("content").and_then(content_text) {
            Some(text) => Incoming::UserText { text },
            None => Incoming::Ignored,
        },
        Some("tool_call" | "tool_call_update") => {
            let Some(id) = text("toolCallId") else {
                return Incoming::Ignored;
            };
            // A `tool_call` opens pending unless it says more; an update without a status says
            // nothing new about it.
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .and_then(ToolStatus::parse)
                .unwrap_or(if update["sessionUpdate"] == "tool_call" {
                    ToolStatus::Pending
                } else {
                    ToolStatus::InProgress
                });
            let name = update
                .pointer("/_meta/tool/name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let title = update
                .pointer("/_meta/title")
                .and_then(Value::as_str)
                .or_else(|| update.get("title").and_then(Value::as_str))
                .map(str::to_owned);
            let input = update.get("rawInput").filter(|v| v.is_object()).cloned();
            let notice = update
                .pointer("/_meta/notice")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Incoming::Tool {
                id,
                status,
                // Without the contract's `_meta.tool`, a title with no space is the tool's name.
                name: name.or_else(|| {
                    update
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|t| !t.contains(' '))
                        .map(str::to_owned)
                }),
                title,
                input,
                output: tool_output(update),
                notice,
            }
        }
        Some("peer_message") => {
            let from = update
                .get("peer")
                .and_then(|peer| {
                    peer.get("name")
                        .and_then(Value::as_str)
                        .filter(|n| !n.trim().is_empty())
                        .or_else(|| peer.get("id").and_then(Value::as_str))
                })
                .map(str::to_owned);
            match (from, update.get("content").and_then(content_text)) {
                (Some(from), Some(text)) => Incoming::Peer { from, text },
                _ => Incoming::Ignored,
            }
        }
        Some("turn_ended") => Incoming::TurnEnded {
            reason: text("stopReason").unwrap_or_default(),
        },
        Some("config_option_update") => match update
            .get("configOptions")
            .or_else(|| update.get("options"))
            .and_then(|value| config_options(Some(value)))
        {
            Some(options) => Incoming::ConfigOptions(options),
            None => Incoming::Ignored,
        },
        Some("current_model_update") => match text("currentModelId").or_else(|| text("modelId")) {
            Some(model) => Incoming::ModelChanged(model),
            None => Incoming::Ignored,
        },
        // Plans, usage, available commands: nothing the panel shows today.
        _ => Incoming::Ignored,
    }
}

/// The text of one content block, or of a tool call's content item wrapping one.
fn content_text(content: &Value) -> Option<String> {
    let block = if content.get("type").and_then(Value::as_str) == Some("content") {
        content.get("content")?
    } else {
        content
    };
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block.get("text").and_then(Value::as_str).map(str::to_owned),
        Some("image") => Some("[image]".into()),
        Some("audio") => Some("[audio]".into()),
        Some("resource_link") => block
            .get("uri")
            .and_then(Value::as_str)
            .map(|u| format!("[{u}]")),
        Some("diff") => block
            .get("path")
            .and_then(Value::as_str)
            .map(|p| format!("[diff {p}]")),
        Some("terminal") => Some("[terminal]".into()),
        _ => None,
    }
}

fn tool_output(update: &Value) -> Option<String> {
    let mut text = update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(16)
        .filter_map(content_text)
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        // Some adapters only send `rawOutput`: read the diagnostic, not the payload (it may hold
        // attachments or credentials).
        if update["status"] != "failed" {
            return None;
        }
        let raw = update.get("rawOutput")?;
        text = [
            raw.pointer("/error/message"),
            raw.get("error"),
            raw.get("message"),
            Some(raw),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|s| !s.trim().is_empty())?
        .to_owned();
    }
    Some(shorten(&text, MAX_OUTPUT))
}

/// `text` cut to at most `max` characters, on a character boundary, with an ellipsis. A cut
/// between the two halves of an emoji would make invalid Unicode for the panel's strings.
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut = text
        .char_indices()
        .nth(max)
        .map_or(text.len(), |(at, _)| at);
    format!("{}…", &text[..cut])
}

fn config_options(value: Option<&Value>) -> Option<Vec<ConfigOption>> {
    let options = value?.as_array()?;
    Some(
        options
            .iter()
            .filter(|o| o.get("type").and_then(Value::as_str) == Some("select"))
            .filter_map(|o| {
                Some(ConfigOption {
                    id: o.get("id")?.as_str()?.to_owned(),
                    name: o
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    current: o
                        .get("currentValue")
                        .and_then(Value::as_str)
                        .filter(|v| !v.is_empty())
                        .map(str::to_owned),
                    choices: o
                        .get("options")?
                        .as_array()?
                        .iter()
                        .filter_map(|c| {
                            Some((
                                c.get("value")?.as_str()?.to_owned(),
                                c.get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_owned(),
                            ))
                        })
                        .collect(),
                })
            })
            .collect(),
    )
}

/// What the panel shows, in order, as the agent works. Built by [`Session`] from the agent's
/// lines: text in stretches ([`Event::Text`] opens one, [`Event::TextAppend`] grows it), a card
/// per tool call, and how the message ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The session is open: its id at the agent, the agent's name, the `_meta` of its reply
    /// (for a Pi adapter, `_meta.pi`), and the settings it offers.
    Ready {
        session_id: String,
        agent: String,
        meta: Value,
        config: Vec<ConfigOption>,
    },
    /// Starting failed, or the agent refused a request.
    Failed(String),
    /// A stretch of the agent's text begins.
    Text(String),
    /// More of the stretch that is open: the deltas since the last flush.
    TextAppend(String),
    /// Its reasoning since the last flush, never between a tool card and its result.
    Thought(String),
    ToolStarted {
        id: String,
        name: String,
        title: String,
        arguments: Value,
    },
    ToolFinished {
        id: String,
        name: String,
        text: String,
        is_error: bool,
    },
    /// Something to say in the conversation that changes no state.
    Notice(String),
    /// The message is answered (`reason`: ACP's `stopReason`, or the error; `error`: it failed).
    TurnEnded {
        reason: String,
        error: bool,
    },
    /// The conversations the agent kept, newest first ([`Session::history`]).
    History(Vec<Conversation>),
    /// A message the person sent, replayed by an agent that resumed its session.
    User(String),
    ConfigOptions(Vec<ConfigOption>),
    /// What the agent tells of itself with a reply (`_meta`: for a Pi adapter, its model and
    /// reasoning level as they are now).
    Meta(Value),
    ModelChanged(String),
    AuthStatus(String),
    /// A message from another agent that set this one to work: a turn of its own begins.
    Peer {
        from: String,
        text: String,
    },
    /// The agent asks before running one of its own tools (ours never does: answered cancelled).
    Permission {
        id: Value,
        title: String,
        options: Vec<PermissionOption>,
    },
    /// A request the app does not serve: it answers "method not found".
    Unsupported {
        id: Value,
        method: String,
    },
}

/// Where the session stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// `initialize` is out, its reply not in.
    Starting,
    /// Open and idle: a message can go.
    Ready,
    /// A message is being answered (the person's, or a peer's).
    InTurn,
}

#[derive(Clone, Debug, PartialEq)]
enum Expected {
    Initialize,
    NewSession,
    Load,
    Prompt,
    Steer,
    Config(String),
    History,
}

#[derive(Debug)]
struct OpenTool {
    id: String,
    name: String,
}

/// One session with an agent: numbers the app's requests, follows what is in flight, and turns
/// what comes back into [`Event`]s. Pure: the process is [`crate::acp_process`]'s.
#[derive(Debug)]
pub struct Session {
    next_id: u64,
    state: State,
    expecting: Vec<(u64, Expected)>,
    id: Option<String>,
    agent: String,
    /// The stretch of text being shown: what has not been flushed yet, and when it last was.
    text: Option<Segment>,
    /// Reasoning not shown yet, and when it last was.
    thought: String,
    thought_at: Option<Instant>,
    tools: Vec<OpenTool>,
    /// Notice cards already shown, by call id (they come twice on the wire).
    noticed: Vec<String>,
    /// Notice cards seen, by call id: the flag is on the opening card only, and the update
    /// that brings the text carries none, so the id is what makes it a notice still.
    notice_ids: Vec<String>,
    /// Notice cards that ended before their text came: said by their title when the turn ends.
    pending_notices: Vec<(String, String)>,
}

#[derive(Debug)]
struct Segment {
    buffer: String,
    since: Instant,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            next_id: 0,
            state: State::Starting,
            expecting: Vec::new(),
            id: None,
            agent: String::new(),
            text: None,
            thought: String::new(),
            thought_at: None,
            tools: Vec::new(),
            noticed: Vec::new(),
            notice_ids: Vec::new(),
            pending_notices: Vec::new(),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }
    /// The session's id at the agent, once open: to resume it when the design reopens.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
    /// The agent's name, as it told it at `initialize`.
    pub fn agent(&self) -> &str {
        &self.agent
    }
    /// The tool calls open (started, not ended), by id.
    pub fn open_tools(&self) -> impl Iterator<Item = &str> {
        self.tools.iter().map(|t| t.id.as_str())
    }

    fn request(&mut self, method: &str, mut params: Value, meta: Option<Value>) -> Value {
        self.next_id += 1;
        if let Some(meta) = meta {
            // ACP keeps a request's metadata inside `params`: that is where adapters read it (the
            // Claude adapter's `_meta.claudeCode`, our adapter's `_meta.steer`).
            params["_meta"] = meta;
        }
        json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
    }

    /// First: declares no file system and no terminal, so the agent's only view of the project
    /// is the MCP server the app hands over at [`Session::open`].
    pub fn initialize(&mut self, app: &str, version: &str) -> Value {
        self.expecting
            .push((self.next_id + 1, Expected::Initialize));
        self.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                "clientInfo": {"name": app, "version": version},
            }),
            None,
        )
    }

    /// Opens the session: `session/load` for a session to resume the agent had on this project,
    /// else `session/new`. `mcp_servers` go as the app wrote them (`{name, command, args, env}`);
    /// `system_prompt` is the app's note for the agent.
    pub fn open(
        &mut self,
        cwd: &str,
        mcp_servers: &[Value],
        system_prompt: Option<&str>,
        resume: Option<&str>,
        project: Option<&str>,
    ) -> Result<Value, String> {
        if self.state != State::Starting || self.agent.is_empty() {
            return Err("The agent is not initialized yet".into());
        }
        let (method, expected) = match resume {
            Some(_) => ("session/load", Expected::Load),
            None => ("session/new", Expected::NewSession),
        };
        self.expecting.push((self.next_id + 1, expected));
        let mut params = json!({"cwd": cwd, "mcpServers": mcp_servers});
        if let Some(text) = system_prompt {
            // ACP's session system prompt: appended to the agent's own, as content blocks.
            params["systemPrompt"] =
                json!({"mode": "append", "content": [{"type": "text", "text": text}]});
        }
        if let Some(id) = resume {
            params["sessionId"] = json!(id);
        }
        // The project the conversation belongs to, as the FashionCraft adapter keeps it: what
        // `history` filters by.
        let meta = project.map(|project| json!({"project": project}));
        Ok(self.request(method, params, meta))
    }

    /// Asks the adapter for the conversations it kept for `project` (newest first): an extension
    /// of ACP, answered with [`Event::History`]. Needs the agent, not a session.
    pub fn history(&mut self, project: Option<&str>) -> Result<Value, String> {
        if self.agent.is_empty() {
            return Err("The agent is not initialized yet".into());
        }
        // An empty project would be no filter at all: every project's conversations.
        if project == Some("") {
            return Err("A project without a file has no conversation of its own".into());
        }
        self.expecting.push((self.next_id + 1, Expected::History));
        let mut params = json!({"limit": 50});
        if let Some(project) = project {
            params["project"] = json!(project);
        }
        Ok(self.request("history", params, None))
    }

    /// Sends the person's message: Ready → InTurn. A picture goes as an image block.
    pub fn begin_turn(&mut self, text: &str, images: &[Image]) -> Result<Value, String> {
        if self.state != State::Ready {
            return Err("A message is already being answered".into());
        }
        self.state = State::InTurn;
        self.expecting.push((self.next_id + 1, Expected::Prompt));
        Ok(self.request(
            "session/prompt",
            json!({"sessionId": self.id, "prompt": content_blocks(text, images)}),
            None,
        ))
    }

    /// Says something to the agent while it works, between its tool calls, without ending the
    /// message. The agent answers at once; the turn goes on.
    pub fn steer(&mut self, text: &str) -> Result<Value, String> {
        if self.state != State::InTurn {
            return Err("The agent is not working on a message".into());
        }
        self.expecting.push((self.next_id + 1, Expected::Steer));
        Ok(self.request(
            "session/prompt",
            json!({"sessionId": self.id, "prompt": content_blocks(text, &[])}),
            Some(json!({"steer": true})),
        ))
    }

    /// Asks the agent to stop; the reply to the message in flight ends the turn.
    pub fn cancel(&mut self) -> Option<Value> {
        if self.state != State::InTurn {
            return None;
        }
        Some(
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.id}}),
        )
    }

    /// Picks one of the settings the agent offered ([`Event::Ready`], [`Event::ConfigOptions`]).
    pub fn set_config(&mut self, id: &str, value: &str) -> Option<Value> {
        self.id.as_deref()?;
        self.expecting
            .push((self.next_id + 1, Expected::Config(id.to_owned())));
        Some(self.request(
            "session/set_config_option",
            json!({"sessionId": self.id, "configId": id, "value": value}),
            None,
        ))
    }

    /// Answers a permission question of the agent's: one of its options, or `None` to cancel.
    pub fn permission_reply(&mut self, id: Value, option: Option<&str>) -> Value {
        let outcome = match option {
            Some(option_id) => json!({"outcome": "selected", "optionId": option_id}),
            None => json!({"outcome": "cancelled"}),
        };
        json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
    }

    fn message_in_flight(&self) -> bool {
        self.expecting
            .iter()
            .any(|(_, e)| matches!(e, Expected::Prompt))
    }
    /// Whether a replay is under way (a `session/load` whose reply did not come yet): the agent
    /// then streams the conversation it resumes before it answers.
    fn replaying(&self) -> bool {
        self.expecting
            .iter()
            .any(|(_, e)| matches!(e, Expected::Load))
    }
    /// Text and reasoning are shown while a message is answered or a conversation replayed.
    fn shows_text(&self) -> bool {
        self.state == State::InTurn || self.replaying()
    }

    /// [`Session::handle_at`] now.
    pub fn handle(&mut self, incoming: Incoming) -> Vec<Event> {
        self.handle_at(incoming, Instant::now())
    }

    /// One message from the agent, and what to show for it.
    pub fn handle_at(&mut self, incoming: Incoming, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        match incoming {
            Incoming::Ignored => {}
            Incoming::Reply { id, result } => {
                let Some(at) = self.expecting.iter().position(|(i, _)| *i == id) else {
                    return events; // not ours
                };
                let (_, expected) = self.expecting.remove(at);
                match (expected, result) {
                    (Expected::Initialize, Ok(result)) => {
                        self.agent = result
                            .pointer("/agentInfo/title")
                            .or_else(|| result.pointer("/agentInfo/name"))
                            .and_then(Value::as_str)
                            .unwrap_or("agent")
                            .to_owned();
                    }
                    (Expected::Initialize, Err((_, message))) => {
                        events.push(Event::Failed(format!("The agent did not start: {message}")));
                    }
                    (Expected::NewSession | Expected::Load, Ok(result)) => {
                        let Some(id) = result.get("sessionId").and_then(Value::as_str) else {
                            events.push(Event::Failed("The agent opened no session".into()));
                            return events;
                        };
                        // A replayed conversation may leave a card without its result: closed now.
                        for tool in self.tools.drain(..) {
                            events.push(Event::ToolFinished {
                                id: tool.id,
                                name: tool.name,
                                text: OUTCOME_UNKNOWN.to_owned(),
                                is_error: true,
                            });
                        }
                        self.id = Some(id.to_owned());
                        self.state = State::Ready;
                        if let Some(title) =
                            result.pointer("/agentInfo/title").and_then(Value::as_str)
                        {
                            self.agent = title.to_owned();
                        }
                        let config =
                            config_options(result.get("configOptions")).unwrap_or_default();
                        events.push(Event::Ready {
                            session_id: id.to_owned(),
                            agent: self.agent.clone(),
                            meta: result.get("_meta").cloned().unwrap_or(Value::Null),
                            config,
                        });
                    }
                    (Expected::NewSession | Expected::Load, Err((_, message))) => {
                        events.push(Event::Failed(format!(
                            "The agent could not open a session: {message}"
                        )));
                    }
                    (Expected::Prompt, result) => {
                        let (reason, error) = match result {
                            Ok(result) => (
                                result
                                    .get("stopReason")
                                    .and_then(Value::as_str)
                                    .unwrap_or("end_turn")
                                    .to_owned(),
                                false,
                            ),
                            Err((_, message)) => (message, true),
                        };
                        events.extend(self.finish_turn(reason, error, now));
                    }
                    (Expected::Steer, Ok(_)) => {}
                    (Expected::Steer, Err((_, message))) => {
                        events.push(Event::Notice(format!(
                            "The agent could not be told this while it works: {message}"
                        )));
                    }
                    (Expected::History, Ok(result)) => {
                        let conversations = result
                            .get("sessions")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|s| {
                                Some(Conversation {
                                    session_id: s.get("sessionId")?.as_str()?.to_owned(),
                                    title: s
                                        .get("title")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned(),
                                    last: s
                                        .get("last")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned(),
                                })
                            })
                            .collect();
                        events.push(Event::History(conversations));
                    }
                    (Expected::Config(_), Ok(result)) => {
                        // The complete snapshot confirms the change; the `_meta` says the agent
                        // as it is now.
                        if let Some(options) = config_options(result.get("configOptions")) {
                            events.push(Event::ConfigOptions(options));
                        }
                        if let Some(meta) = result.get("_meta").filter(|m| m.is_object()) {
                            events.push(Event::Meta(meta.clone()));
                        }
                    }
                    (Expected::History, Err((_, message))) => {
                        events.push(Event::Notice(format!(
                            "The agent could not list its conversations: {message}"
                        )));
                    }
                    (Expected::Config(_), Err((_, message))) => {
                        events.push(Event::Notice(format!(
                            "The agent refused the setting: {message}"
                        )));
                    }
                }
            }
            Incoming::Text {
                thought: false,
                text,
            } => {
                if !self.shows_text() {
                    return events; // text outside a turn of ours or a replay is nothing to show
                }
                if let Some(segment) = &mut self.text {
                    segment.buffer.push_str(&text);
                    if segment.buffer.chars().count() >= FLUSH_CHARS {
                        events.append(&mut self.flush_text(now));
                    }
                } else {
                    if self.tools.is_empty() {
                        events.append(&mut self.take_thought(now));
                    }
                    events.push(Event::Text(text));
                    self.text = Some(Segment {
                        buffer: String::new(),
                        since: now,
                    });
                }
            }
            Incoming::Text {
                thought: true,
                text,
            } => {
                if !self.shows_text() {
                    return events;
                }
                self.thought_at = Some(self.thought_at.unwrap_or(now));
                self.thought.push_str(&text);
            }
            Incoming::UserText { text } => {
                // A message of the person's ends the stretch of text (a replayed conversation
                // alternates them): the answer that follows is a stretch of its own.
                events.append(&mut self.take_text());
                if self.tools.is_empty() {
                    events.append(&mut self.take_thought(now));
                }
                events.push(Event::User(text));
            }
            Incoming::Tool {
                id,
                status,
                name,
                title,
                input,
                output,
                notice,
            } => {
                if notice && !self.notice_ids.contains(&id) {
                    self.notice_ids.push(id.clone());
                }
                if self.notice_ids.contains(&id) {
                    // The adapter's loop breaker: a card with no tool behind it. The flag is on
                    // the opening card only; the text comes in a second update that carries none,
                    // so the id is what keeps it a notice. Said once, when its text is in; a card
                    // that never gets one is said by its title when the turn ends.
                    if status.ended() && !self.noticed.contains(&id) {
                        match output {
                            Some(text) => {
                                self.noticed.push(id.clone());
                                self.pending_notices.retain(|(seen, _)| seen != &id);
                                events.push(Event::Notice(text));
                            }
                            None if title.is_some()
                                && !self.pending_notices.iter().any(|(seen, _)| seen == &id) =>
                            {
                                self.pending_notices.push((id, title.unwrap_or_default()));
                            }
                            None => {}
                        }
                    }
                    return events;
                }
                let name = name.unwrap_or_default();
                let title = title.unwrap_or_else(|| name.clone());
                let known = self.tools.iter().position(|t| t.id == id);
                match status {
                    ToolStatus::Pending if known.is_some() => {
                        // Said twice on the wire: keep the first card, take the name if it came.
                        let at = known.unwrap_or(0);
                        if self.tools[at].name.is_empty() {
                            self.tools[at].name = name;
                        }
                    }
                    ToolStatus::InProgress if known.is_some() => {
                        let at = known.unwrap_or(0);
                        if self.tools[at].name.is_empty() {
                            self.tools[at].name = name;
                        }
                    }
                    ToolStatus::Pending | ToolStatus::InProgress => {
                        events.extend(self.start_tool(&id, &name, &title, input, now));
                    }
                    ToolStatus::Completed | ToolStatus::Failed => {
                        let tool = match known {
                            Some(at) => self.tools.remove(at),
                            None => {
                                // Its start never came (a line lost): it opens, then ends.
                                events.extend(self.start_tool(&id, &name, &title, input, now));
                                self.tools.pop().unwrap_or(OpenTool {
                                    id: id.clone(),
                                    name: name.clone(),
                                })
                            }
                        };
                        events.push(Event::ToolFinished {
                            id,
                            name: tool.name,
                            text: output.unwrap_or_default(),
                            is_error: status == ToolStatus::Failed,
                        });
                        if self.tools.is_empty() {
                            events.append(&mut self.take_thought(now));
                        }
                    }
                }
            }
            Incoming::Peer { from, text } => {
                // While no message of the person's is in progress, a peer's message is a turn of
                // its own; during one, it is shown where it arrives and changes nothing.
                if self.state == State::Ready && !self.message_in_flight() {
                    self.state = State::InTurn;
                }
                events.push(Event::Peer { from, text });
            }
            Incoming::TurnEnded { reason } => {
                // A turn the agent began on its own: ended by its reason, `error` when it failed.
                let failed = reason == "error";
                if self.state == State::InTurn && !self.message_in_flight() {
                    events.extend(self.finish_turn(reason, failed, now));
                }
            }
            Incoming::Permission { id, title, options } => {
                events.push(Event::Permission { id, title, options })
            }
            Incoming::ConfigOptions(options) => events.push(Event::ConfigOptions(options)),
            Incoming::ModelChanged(model) => events.push(Event::ModelChanged(model)),
            Incoming::AuthStatus(status) => events.push(Event::AuthStatus(status)),
            Incoming::Unsupported { id, method } => events.push(Event::Unsupported { id, method }),
        }
        events
    }

    /// Opens a tool card: the stretch of text before it and the reasoning so far are shown first.
    fn start_tool(
        &mut self,
        id: &str,
        name: &str,
        title: &str,
        input: Option<Value>,
        now: Instant,
    ) -> Vec<Event> {
        let mut events = self.take_text();
        if self.tools.is_empty() {
            events.append(&mut self.take_thought(now));
        }
        self.tools.push(OpenTool {
            id: id.to_owned(),
            name: name.to_owned(),
        });
        events.push(Event::ToolStarted {
            id: id.to_owned(),
            name: name.to_owned(),
            title: title.to_owned(),
            arguments: input.unwrap_or_else(|| json!({})),
        });
        events
    }

    /// Ends the turn: the open stretch of text, the reasoning and every card still open are
    /// closed, then the message is answered.
    fn finish_turn(&mut self, reason: String, error: bool, now: Instant) -> Vec<Event> {
        let mut events = self.take_text();
        // The cards still open close first: reasoning never shows between a card and its end.
        for tool in self.tools.drain(..) {
            events.push(Event::ToolFinished {
                id: tool.id,
                name: tool.name,
                text: OUTCOME_UNKNOWN.to_owned(),
                is_error: true,
            });
        }
        events.append(&mut self.take_thought(now));
        for (_, title) in self.pending_notices.drain(..) {
            events.push(Event::Notice(title));
        }
        self.noticed.clear();
        self.notice_ids.clear();
        self.state = State::Ready;
        events.push(Event::TurnEnded { reason, error });
        events
    }

    /// Ends the turn from our side (the agent did not answer a stop): everything still open is
    /// closed as unknown and the message ends with `reason`.
    pub fn abandon(&mut self, reason: &str) -> Vec<Event> {
        if self.state != State::InTurn {
            return Vec::new();
        }
        self.expecting
            .retain(|(_, e)| !matches!(e, Expected::Prompt | Expected::Steer));
        self.finish_turn(reason.to_owned(), true, Instant::now())
    }

    /// Shows what has waited long enough: text every [`FLUSH_EVERY`] or [`FLUSH_CHARS`], reasoning
    /// likewise but only while no tool call is open. Never blocks.
    pub fn flush(&mut self, now: Instant) -> Vec<Event> {
        let mut events = self.flush_text(now);
        if self.tools.is_empty() && self.thought_due(now) {
            events.append(&mut self.take_thought(now));
        }
        events
    }

    /// The text due for showing: what waited [`FLUSH_EVERY`] since the last flush, or
    /// [`FLUSH_CHARS`] in all.
    fn flush_text(&mut self, now: Instant) -> Vec<Event> {
        let Some(segment) = &mut self.text else {
            return Vec::new();
        };
        if segment.buffer.is_empty()
            || (now.saturating_duration_since(segment.since) < FLUSH_EVERY
                && segment.buffer.chars().count() < FLUSH_CHARS)
        {
            return Vec::new();
        }
        segment.since = now;
        vec![Event::TextAppend(std::mem::take(&mut segment.buffer))]
    }

    /// Closes the stretch of text: whatever still waits is shown, whatever its age.
    fn take_text(&mut self) -> Vec<Event> {
        let Some(mut segment) = self.text.take() else {
            return Vec::new();
        };
        if segment.buffer.is_empty() {
            Vec::new()
        } else {
            segment.buffer.shrink_to_fit();
            vec![Event::TextAppend(std::mem::take(&mut segment.buffer))]
        }
    }

    fn thought_due(&self, now: Instant) -> bool {
        !self.thought.is_empty()
            && self.thought_at.is_some_and(|at| {
                now.saturating_duration_since(at) >= FLUSH_EVERY
                    || self.thought.chars().count() >= FLUSH_CHARS
            })
    }

    fn take_thought(&mut self, now: Instant) -> Vec<Event> {
        self.thought_at = Some(now);
        if self.thought.is_empty() {
            Vec::new()
        } else {
            vec![Event::Thought(std::mem::take(&mut self.thought))]
        }
    }
}

/// A message's parts as ACP content blocks.
pub fn content_blocks(text: &str, images: &[Image]) -> Vec<Value> {
    let mut blocks = Vec::with_capacity(images.len() + 1);
    if !text.is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    for image in images {
        blocks.push(json!({"type": "image", "mimeType": image.mime, "data": image.base64}));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    /// One instant for a test's whole timeline, so "due" and "not yet" are decided by the
    /// instants passed, not by the clock.
    fn t0() -> Instant {
        static T0: OnceLock<Instant> = OnceLock::new();
        *T0.get_or_init(Instant::now)
    }
    fn line(text: &str) -> Incoming {
        parse(text).expect("a frame")
    }
    fn update(kind: &str, fields: Value) -> Incoming {
        let mut u = json!({"sessionUpdate": kind});
        for (k, v) in fields.as_object().unwrap() {
            u[k] = v.clone();
        }
        line(&json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}}).to_string())
    }
    fn chunk(text: &str) -> Incoming {
        update(
            "agent_message_chunk",
            json!({"content": {"type": "text", "text": text}}),
        )
    }
    fn thought(text: &str) -> Incoming {
        update(
            "agent_thought_chunk",
            json!({"content": {"type": "text", "text": text}}),
        )
    }
    /// A tool call as the FashionCraft adapter sends it (`docs/pi-agent-chat-plan.md` §3.2).
    fn tool_call(id: &str, name: &str, args: Value) -> Incoming {
        update(
            "tool_call",
            json!({
                "toolCallId": id, "title": name, "kind": "other", "status": "pending",
                "rawInput": args, "_meta": {"tool": {"name": name}, "title": format!("Running {name}")}
            }),
        )
    }
    fn tool_update(id: &str, name: &str, status: &str, text: &str) -> Incoming {
        update(
            "tool_call_update",
            json!({
                "toolCallId": id, "status": status, "title": name,
                "content": [{"type": "content", "content": {"type": "text", "text": text}}],
                "_meta": {"tool": {"name": name}}
            }),
        )
    }
    const SCENE: &str = "mcp__fashioncraft__scene_summary";
    fn started(id: &str, name: &str, arguments: Value) -> Event {
        Event::ToolStarted {
            id: id.into(),
            name: name.into(),
            title: format!("Running {name}"),
            arguments,
        }
    }
    fn finished(id: &str, name: &str, text: &str, is_error: bool) -> Event {
        Event::ToolFinished {
            id: id.into(),
            name: name.into(),
            text: text.into(),
            is_error,
        }
    }
    /// A session through `initialize` and `session/new`: Ready, `pi-1` at the agent.
    fn ready() -> Session {
        let mut session = Session::new();
        let initialize = session.initialize("fashioncraft", "0.2.9");
        assert_eq!(initialize["id"], 1);
        let events = session.handle_at(
            Incoming::Reply {
                id: 1,
                result: Ok(json!({"agentInfo": {"name": "fashioncraft-pi", "title": "Pi (fashioncraft)"}, "authMethods": []})),
            },
            t0(),
        );
        assert!(events.is_empty());
        let open = session
            .open(
                "/work",
                &[json!({"name": "fashioncraft", "command": "fashioncraft-cli", "args": ["mcp", "--chat"]})],
                Some("note"),
                None,
                None,
            )
            .unwrap();
        assert_eq!(open["id"], 2);
        let events = session.handle_at(
            Incoming::Reply {
                id: 2,
                result: Ok(json!({
                    "sessionId": "pi-1",
                    "configOptions": [{"type": "select", "id": "thinkingLevel", "name": "Raisonnement", "currentValue": "max", "options": [{"value": "max", "name": "max"}]}],
                    "_meta": {"pi": {"sessionId": "abc", "model": "zai/glm-5.4", "thinking": "max"}}
                })),
            },
            t0(),
        );
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Event::Ready { session_id, .. } if session_id == "pi-1"));
        assert_eq!(session.state(), State::Ready);
        session
    }

    #[test]
    fn a_line_that_is_not_json_is_not_a_frame() {
        assert!(parse("running 1 test").is_none());
        assert!(parse("[1, 2]").is_none());
        assert!(parse("").is_none());
        assert_eq!(
            parse(
                "  {\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"plan\",\"entries\":[]}}} "
            ),
            Some(Incoming::Ignored)
        );
        // A CRLF line is a frame too.
        assert_eq!(
            parse(
                "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"turn_ended\",\"stopReason\":\"end_turn\"}}}\r\n"
            ),
            Some(Incoming::TurnEnded {
                reason: "end_turn".into()
            })
        );
    }

    #[test]
    fn replies_find_their_request_and_errors_keep_their_code() {
        assert_eq!(
            line(r#"{"jsonrpc":"2.0","id":7,"result":{"stopReason":"end_turn"}}"#),
            Incoming::Reply {
                id: 7,
                result: Ok(json!({"stopReason": "end_turn"}))
            }
        );
        assert_eq!(
            line(
                r#"{"jsonrpc":"2.0","id":8,"error":{"code":-32000,"message":"Authentication required"}}"#
            ),
            Incoming::Reply {
                id: 8,
                result: Err((-32000, "Authentication required".into()))
            }
        );
        assert!(
            parse(r#"{"jsonrpc":"2.0","id":"theirs","result":{}}"#).is_none(),
            "a reply to a request the app did not number is dropped"
        );
    }

    #[test]
    fn text_streams_in_stretches_that_flush_by_time_or_size() {
        let mut session = ready();
        let prompt = session
            .begin_turn(
                "Draft a t-shirt.",
                &[Image {
                    mime: "image/png".into(),
                    base64: "AA==".into(),
                }],
            )
            .unwrap();
        assert_eq!(
            prompt["params"]["prompt"][0],
            json!({"type": "text", "text": "Draft a t-shirt."})
        );
        assert_eq!(
            prompt["params"]["prompt"][1],
            json!({"type": "image", "mimeType": "image/png", "data": "AA=="})
        );
        assert_eq!(session.state(), State::InTurn);

        let events = session.handle_at(chunk("Done: "), t0());
        assert_eq!(
            events,
            vec![Event::Text("Done: ".into())],
            "the first delta opens the stretch"
        );
        let events = session.handle_at(chunk("8 seams "), t0() + Duration::from_millis(10));
        assert!(events.is_empty(), "a delta inside the flush interval waits");
        assert!(
            session.flush(t0() + Duration::from_millis(30)).is_empty(),
            "not due yet"
        );
        assert_eq!(
            session.flush(t0() + Duration::from_millis(60)),
            vec![Event::TextAppend("8 seams ".into())]
        );
        let long = "x".repeat(FLUSH_CHARS + 1);
        assert_eq!(
            session.handle_at(chunk(&long), t0() + Duration::from_millis(61)),
            vec![Event::TextAppend(long)],
            "a buffer at FLUSH_CHARS goes at once"
        );
        assert!(
            session.flush(t0() + Duration::from_millis(62)).is_empty(),
            "and only once"
        );
    }

    #[test]
    fn tool_cards_carry_the_tools_name_and_close_by_id() {
        let mut session = ready();
        session.begin_turn("Draft a t-shirt.", &[]).unwrap();
        session.handle_at(chunk("Let me look. "), t0());
        let events = session.handle_at(
            tool_call("c1", SCENE, json!({})),
            t0() + Duration::from_millis(1),
        );
        assert_eq!(
            events,
            vec![started("c1", SCENE, json!({}))],
            "the card takes its name from _meta.tool; the first delta of a stretch is shown as it is, so nothing waits behind it"
        );
        assert_eq!(session.open_tools().collect::<Vec<_>>(), ["c1"]);
        // A second card, and text, between the first card and its result.
        session.handle_at(
            tool_call(
                "c2",
                "mcp__fashioncraft__draft_garment",
                json!({"kind": "tshirt"}),
            ),
            t0(),
        );
        session.handle_at(chunk("Drafting. "), t0());
        session.handle_at(chunk("Again. "), t0());
        assert_eq!(
            session.handle_at(
                tool_update("c1", SCENE, "completed", "{\"avatar\":{}}"),
                t0()
            ),
            vec![finished("c1", SCENE, "{\"avatar\":{}}", false)],
            "c1 is found by its id, not as the last card, and the text after c2 is left open"
        );
        assert_eq!(session.open_tools().collect::<Vec<_>>(), ["c2"]);
        let events = session.handle_at(
            tool_update("c2", "mcp__fashioncraft__draft_garment", "failed", ""),
            t0(),
        );
        assert_eq!(
            events,
            vec![finished("c2", "mcp__fashioncraft__draft_garment", "", true)],
            "the stretch of text after c2's card stays open for more"
        );
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "end_turn"})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![
                Event::TextAppend("Again. ".into()),
                Event::TurnEnded {
                    reason: "end_turn".into(),
                    error: false
                }
            ]
        );
        assert!(session.open_tools().next().is_none());
    }

    #[test]
    fn a_tool_whose_start_never_came_opens_then_ends() {
        let mut session = ready();
        session.begin_turn("Simulate.", &[]).unwrap();
        let events = session.handle_at(
            tool_update("c9", "mcp__fashioncraft__simulate", "completed", "settled"),
            t0(),
        );
        assert_eq!(events.len(), 2);
        assert!(
            matches!(&events[0], Event::ToolStarted { id, name, .. } if id == "c9" && name == "mcp__fashioncraft__simulate")
        );
        assert!(
            matches!(&events[1], Event::ToolFinished { id, is_error: false, text, .. } if id == "c9" && text == "settled")
        );
        assert!(session.open_tools().next().is_none());
    }

    #[test]
    fn a_card_said_twice_is_one_card() {
        let mut session = ready();
        session.begin_turn("Look.", &[]).unwrap();
        let events = session.handle_at(tool_call("c1", SCENE, json!({})), t0());
        assert_eq!(events, vec![started("c1", SCENE, json!({}))]);
        let again = update(
            "tool_call",
            json!({"toolCallId": "c1", "title": SCENE, "status": "in_progress"}),
        );
        assert!(session.handle_at(again, t0()).is_empty());
        assert_eq!(session.open_tools().collect::<Vec<_>>(), ["c1"]);
    }

    #[test]
    fn thoughts_never_show_inside_a_tool_call() {
        let mut session = ready();
        session.begin_turn("Look.", &[]).unwrap();
        session.handle_at(thought("I should read the scene first. "), t0());
        let events = session.handle_at(
            tool_call("c1", SCENE, json!({})),
            t0() + Duration::from_millis(1),
        );
        assert_eq!(
            events,
            vec![
                Event::Thought("I should read the scene first. ".into()),
                started("c1", SCENE, json!({}))
            ],
            "reasoning before the card"
        );
        session.handle_at(thought("While it runs…"), t0() + Duration::from_millis(2));
        assert!(
            session.flush(t0() + Duration::from_secs(1)).is_empty(),
            "reasoning during a tool call waits"
        );
        let events = session.handle_at(
            tool_update("c1", SCENE, "completed", "ok"),
            t0() + Duration::from_secs(2),
        );
        assert_eq!(
            events,
            vec![
                finished("c1", SCENE, "ok", false),
                Event::Thought("While it runs…".into())
            ],
            "then shows after the result"
        );
    }

    #[test]
    fn a_turn_that_fails_closes_open_cards_as_unknown() {
        let mut session = ready();
        let prompt = session.begin_turn("Draft a t-shirt.", &[]).unwrap();
        assert_eq!(prompt["id"], 3);
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["sessionId"], "pi-1");
        session.handle_at(
            tool_call("c1", "mcp__fashioncraft__simulate", json!({})),
            t0(),
        );
        assert_eq!(
            session.handle_at(chunk("Simulating…"), t0()),
            vec![Event::Text("Simulating…".into())],
            "text after a card opens a new stretch"
        );
        assert!(session.cancel().is_some());
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Err((-32000, "Pi exited (1)".into())),
            },
            t0() + Duration::from_millis(2),
        );
        assert_eq!(
            events,
            vec![
                finished("c1", "mcp__fashioncraft__simulate", OUTCOME_UNKNOWN, true),
                Event::TurnEnded {
                    reason: "Pi exited (1)".into(),
                    error: true
                }
            ]
        );
        assert_eq!(session.state(), State::Ready);
        assert!(
            session.cancel().is_none(),
            "nothing to cancel once the turn ended"
        );
        assert!(
            session.begin_turn("Continue.", &[]).is_ok(),
            "the next message can go"
        );
    }

    #[test]
    fn a_normal_end_names_its_stop_reason() {
        let mut session = ready();
        session.begin_turn("Simulate.", &[]).unwrap();
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "cancelled"})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![Event::TurnEnded {
                reason: "cancelled".into(),
                error: false
            }]
        );
    }

    #[test]
    fn the_loop_breakers_card_is_a_notice_shown_once() {
        let mut session = ready();
        session.begin_turn("Fix it.", &[]).unwrap();
        let notice = |status: &str, text: &str| {
            update(
                "tool_call",
                json!({"toolCallId": "loop-1", "title": "The same call failed twice: change approach", "status": status,
                       "content": [{"type": "content", "content": {"type": "text", "text": text}}],
                       "_meta": {"notice": true}}),
            )
        };
        assert!(
            session.handle_at(notice("completed", ""), t0()).is_empty(),
            "no text yet: nothing to say"
        );
        let said = "The same simulate call failed twice. Do not repeat it.";
        assert_eq!(
            session.handle_at(notice("completed", said), t0()),
            vec![Event::Notice(said.into())]
        );
        assert!(
            session
                .handle_at(notice("completed", said), t0())
                .is_empty(),
            "and not twice"
        );
        assert!(
            session.open_tools().next().is_none(),
            "a notice is not a tool card"
        );
        // One that never gets its text is said by its title when the turn ends.
        let title = "The same call failed twice: change approach";
        session.handle_at(
            update("tool_call", json!({"toolCallId": "loop-2", "title": title, "status": "completed", "content": [], "_meta": {"notice": true}})),
            t0(),
        );
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "end_turn"})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![
                Event::Notice(title.into()),
                Event::TurnEnded {
                    reason: "end_turn".into(),
                    error: false
                }
            ]
        );
    }

    #[test]
    fn the_loop_breakers_text_update_carries_no_flag_as_the_adapter_sends_it() {
        // The two lines the real adapter writes (recorded session, lines 30-31): the flag is on
        // the opening card only; the update that brings the text has neither flag nor title.
        let said = "The same mcp__fashioncraft__scene_summary call failed twice. Do not repeat it. Change approach or ask the person.";
        let opening = update(
            "tool_call",
            json!({"toolCallId": "loop-k4", "title": said, "kind": "other", "status": "completed", "content": [], "_meta": {"notice": true}}),
        );
        let text = update(
            "tool_call_update",
            json!({"toolCallId": "loop-k4", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": said}}]}),
        );
        let mut session = ready();
        session.begin_turn("Fix it.", &[]).unwrap();
        assert!(session.handle_at(opening, t0()).is_empty());
        assert_eq!(
            session.handle_at(text, t0()),
            vec![Event::Notice(said.into())],
            "a notice, never an empty card"
        );
        assert!(session.open_tools().next().is_none());
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "end_turn"})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![Event::TurnEnded {
                reason: "end_turn".into(),
                error: false
            }],
            "and not said twice at the end"
        );
    }

    #[test]
    fn thoughts_stay_out_of_an_open_card_even_when_text_or_the_end_comes() {
        let mut session = ready();
        session.begin_turn("Look.", &[]).unwrap();
        session.handle_at(tool_call("c1", SCENE, json!({})), t0());
        session.handle_at(thought("Still thinking while it runs. "), t0());
        // Text that opens a new stretch while the card is open: no reasoning leaks before it.
        assert_eq!(
            session.handle_at(chunk("Here is what I found. "), t0()),
            vec![Event::Text("Here is what I found. ".into())]
        );
        // A cancelled turn: the card closes first, the reasoning shows after it.
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "cancelled"})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![
                finished("c1", SCENE, OUTCOME_UNKNOWN, true),
                Event::Thought("Still thinking while it runs. ".into()),
                Event::TurnEnded {
                    reason: "cancelled".into(),
                    error: false
                }
            ]
        );
        // And when the card ends normally, the reasoning follows the result.
        let mut session = ready();
        session.begin_turn("Look.", &[]).unwrap();
        session.handle_at(tool_call("c1", SCENE, json!({})), t0());
        session.handle_at(thought("Wait for it."), t0());
        assert_eq!(
            session.handle_at(tool_update("c1", SCENE, "completed", "ok"), t0()),
            vec![
                finished("c1", SCENE, "ok", false),
                Event::Thought("Wait for it.".into())
            ]
        );
    }

    #[test]
    fn a_steer_is_answered_at_once_and_the_turn_goes_on() {
        let mut session = ready();
        session.begin_turn("Draft a dress.", &[]).unwrap();
        let steer = session.steer("Ask for the simpler way.").unwrap();
        assert_eq!(steer["method"], "session/prompt");
        assert_eq!(
            steer["params"]["_meta"]["steer"], true,
            "ACP's _meta is a member of params"
        );
        assert!(steer.get("_meta").is_none());
        assert_eq!(
            steer["params"]["prompt"][0]["text"],
            "Ask for the simpler way."
        );
        let events = session.handle_at(
            Incoming::Reply {
                id: steer["id"].as_u64().unwrap(),
                result: Ok(json!({"stopReason": "end_turn", "_meta": {"steered": true}})),
            },
            t0(),
        );
        assert!(events.is_empty(), "a steered prompt's reply ends nothing");
        assert_eq!(session.state(), State::InTurn);
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "end_turn"})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![Event::TurnEnded {
                reason: "end_turn".into(),
                error: false
            }]
        );
        assert!(session.steer("late").is_err(), "nothing to steer once idle");
    }

    #[test]
    fn a_refused_setting_and_an_unserved_request_are_told_not_hidden() {
        let mut session = Session::new();
        session.initialize("fashioncraft", "0.2.9");
        session.handle_at(
            Incoming::Reply {
                id: 1,
                result: Ok(
                    json!({"agentInfo": {"name": "fashioncraft-pi", "title": "Pi (fashioncraft)"}}),
                ),
            },
            t0(),
        );
        session.open("/work", &[], None, None, None).unwrap();
        let events = session.handle_at(
            Incoming::Reply {
                id: 2,
                result: Ok(json!({"sessionId": "pi-1", "configOptions": [{"type": "select", "id": "thinkingLevel", "name": "Raisonnement", "currentValue": "max", "options": [{"value": "max", "name": "max"}]}], "_meta": {"pi": {"model": "zai/glm-5.4"}}})),
            },
            t0(),
        );
        let [
            Event::Ready {
                session_id,
                agent,
                meta,
                config,
            },
        ] = events.as_slice()
        else {
            panic!("{events:?}");
        };
        assert_eq!(session_id, "pi-1");
        assert_eq!(agent, "Pi (fashioncraft)");
        assert_eq!(meta["pi"]["model"], "zai/glm-5.4");
        assert_eq!(config[0].id, "thinkingLevel");
        assert_eq!(config[0].current.as_deref(), Some("max"));
        assert_eq!(session.agent(), "Pi (fashioncraft)");

        let set = session.set_config("thinkingLevel", "low").unwrap();
        assert_eq!(set["method"], "session/set_config_option");
        assert_eq!(
            set["params"],
            json!({"sessionId": "pi-1", "configId": "thinkingLevel", "value": "low"})
        );
        let events = session.handle_at(
            Incoming::Reply {
                id: set["id"].as_u64().unwrap(),
                result: Err((-32602, "unsupported reasoning level".into())),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![Event::Notice(
                "The agent refused the setting: unsupported reasoning level".into()
            )]
        );
        // A confirmed setting: the snapshot, then what the agent is now.
        let set = session.set_config("thinkingLevel", "low").unwrap();
        let events = session.handle_at(
            Incoming::Reply {
                id: set["id"].as_u64().unwrap(),
                result: Ok(json!({"configOptions": [{"type": "select", "id": "thinkingLevel", "name": "R", "currentValue": "low", "options": [{"value": "low", "name": "low"}, {"value": "max", "name": "max"}]}], "_meta": {"pi": {"model": "zai/glm-5.4", "thinking": "low"}}})),
            },
            t0(),
        );
        assert!(
            matches!(&events[0], Event::ConfigOptions(options) if options[0].current.as_deref() == Some("low"))
        );
        assert_eq!(
            events[1],
            Event::Meta(json!({"pi": {"model": "zai/glm-5.4", "thinking": "low"}}))
        );
        let events = session.handle_at(line(r#"{"jsonrpc":"2.0","id":5,"method":"fs/read_text_file","params":{"path":"/etc/passwd"}}"#), t0());
        assert_eq!(
            events,
            vec![Event::Unsupported {
                id: json!(5),
                method: "fs/read_text_file".into()
            }]
        );
        assert_eq!(
            session.permission_reply(json!(5), None),
            json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": {"outcome": "cancelled"}}})
        );
        assert_eq!(
            session.permission_reply(json!("q"), Some("allow")),
            json!({"jsonrpc": "2.0", "id": "q", "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}})
        );
    }

    #[test]
    fn a_session_that_cannot_open_fails_and_a_stale_reply_is_not_ours() {
        let mut session = Session::new();
        assert!(
            session.open("/", &[], None, None, None).is_err(),
            "not initialized"
        );
        session.initialize("fashioncraft", "0.2.9");
        assert_eq!(
            session.handle_at(
                Incoming::Reply {
                    id: 1,
                    result: Err((-32603, "Pi did not start".into()))
                },
                t0()
            ),
            vec![Event::Failed(
                "The agent did not start: Pi did not start".into()
            )]
        );
        assert_eq!(session.state(), State::Starting);
        let mut session = ready();
        assert!(
            session
                .handle_at(
                    Incoming::Reply {
                        id: 99,
                        result: Ok(json!({"stopReason": "end_turn"}))
                    },
                    t0()
                )
                .is_empty()
        );
        assert!(session.begin_turn("x", &[]).is_ok());
        let events = session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"stopReason": "end_turn"})),
            },
            t0(),
        );
        assert!(matches!(
            events.as_slice(),
            [Event::TurnEnded { error: false, .. }]
        ));
    }

    #[test]
    fn a_session_load_replays_before_its_reply() {
        let mut session = Session::new();
        session.initialize("fashioncraft", "0.2.9");
        session.handle_at(
            Incoming::Reply {
                id: 1,
                result: Ok(json!({"agentInfo": {"title": "Pi (fashioncraft)"}})),
            },
            t0(),
        );
        let load = session
            .open("/work", &[], Some("note"), Some("pi-7"), None)
            .unwrap();
        assert_eq!(load["method"], "session/load");
        assert_eq!(load["params"]["sessionId"], "pi-7");
        // The agent replays what was said before it answers the load.
        let events = session.handle_at(
            Incoming::UserText {
                text: "Draft a skirt.".into(),
            },
            t0(),
        );
        assert_eq!(events, vec![Event::User("Draft a skirt.".into())]);
        assert_eq!(
            session.handle_at(chunk("Skirt drafted."), t0()),
            vec![Event::Text("Skirt drafted.".into())]
        );
        // The next message of the person's ends that answer: what waits goes, and the answer
        // that follows opens a stretch of its own (in place of growing the first one).
        assert!(session.handle_at(chunk(" With a waist."), t0()).is_empty());
        assert_eq!(
            session.handle_at(
                Incoming::UserText {
                    text: "And a collar.".into()
                },
                t0()
            ),
            vec![
                Event::TextAppend(" With a waist.".into()),
                Event::User("And a collar.".into())
            ]
        );
        assert_eq!(
            session.handle_at(chunk("Collar added."), t0()),
            vec![Event::Text("Collar added.".into())],
            "another answer, not a part of the first"
        );
        // A card the replay opened and never closed is closed before the session is Ready.
        session.handle_at(tool_call("c5", SCENE, json!({})), t0());
        let events = session.handle_at(
            Incoming::Reply {
                id: 2,
                result: Ok(json!({"sessionId": "pi-7"})),
            },
            t0(),
        );
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0], finished("c5", SCENE, OUTCOME_UNKNOWN, true));
        assert!(matches!(&events[1], Event::Ready { session_id, .. } if session_id == "pi-7"));
        assert_eq!(session.state(), State::Ready);
        assert!(session.open_tools().next().is_none());
    }

    #[test]
    fn requests_have_the_contract_shape() {
        let mut session = Session::new();
        let initialize = session.initialize("fashioncraft", "0.2.9");
        assert_eq!(initialize["params"]["protocolVersion"], 1);
        assert_eq!(
            initialize["params"]["clientCapabilities"],
            json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false})
        );
        assert_eq!(initialize["params"]["clientInfo"]["name"], "fashioncraft");
        assert!(initialize.get("_meta").is_none());
        session.handle_at(
            Incoming::Reply {
                id: 1,
                result: Ok(json!({"agentInfo": {"name": "x", "title": "X"}})),
            },
            t0(),
        );
        let servers = [
            json!({"name": "fashioncraft", "command": "/bin/fashioncraft-cli", "args": ["mcp", "--chat"], "env": {"A": "1"}}),
        ];
        let new = session
            .open("/work", &servers, Some("FashionCraft: …"), None, None)
            .unwrap();
        assert_eq!(new["method"], "session/new");
        assert_eq!(new["params"]["cwd"], "/work");
        assert_eq!(new["params"]["mcpServers"], json!(servers));
        assert_eq!(
            new["params"]["systemPrompt"],
            json!({"mode": "append", "content": [{"type": "text", "text": "FashionCraft: …"}]})
        );
        let load = session
            .open("/work", &servers, None, Some("pi-1"), None)
            .unwrap();
        assert_eq!(load["method"], "session/load");
        assert_eq!(load["params"]["sessionId"], "pi-1");
        assert!(load["params"].get("systemPrompt").is_none());
        // The project goes in the request's metadata, for the adapter's history.
        let mut again = Session::new();
        again.initialize("fashioncraft", "0.2.9");
        again.handle_at(
            Incoming::Reply {
                id: 1,
                result: Ok(json!({"agentInfo": {"title": "Pi (fashioncraft)"}})),
            },
            t0(),
        );
        let with_project = again
            .open(
                "/work",
                &[],
                None,
                Some("pi-1"),
                Some("/designs/dress.fcraft"),
            )
            .unwrap();
        assert_eq!(
            with_project["params"]["_meta"]["project"],
            "/designs/dress.fcraft"
        );
        assert!(
            with_project.get("_meta").is_none(),
            "ACP keeps a request's metadata inside params"
        );
        let fresh = again
            .open("/work", &[], None, None, Some("/designs/dress.fcraft"))
            .unwrap();
        assert_eq!(fresh["params"]["_meta"]["project"], "/designs/dress.fcraft");
        // The adapter's history: the agent's, not a session's; it needs the agent known.
        let mut stranger = Session::new();
        assert!(stranger.history(None).is_err(), "no agent yet");
        stranger.initialize("fashioncraft", "0.2.9");
        stranger.handle_at(
            Incoming::Reply {
                id: 1,
                result: Ok(json!({"agentInfo": {"title": "Pi (fashioncraft)"}})),
            },
            t0(),
        );
        assert!(
            stranger.history(None).is_ok(),
            "the agent known, no session yet"
        );
        assert!(
            stranger.history(Some("")).is_err(),
            "a project without a file has no conversation of its own"
        );
        again.handle_at(
            Incoming::Reply {
                id: 2,
                result: Ok(json!({"sessionId": "pi-2"})),
            },
            t0(),
        );
        let history = again.history(Some("/designs/dress.fcraft")).unwrap();
        assert_eq!(history["method"], "history");
        assert_eq!(
            history["params"],
            json!({"limit": 50, "project": "/designs/dress.fcraft"})
        );
        let events = again.handle_at(
            Incoming::Reply {
                id: history["id"].as_u64().unwrap(),
                result: Ok(json!({"sessions": [
                    {"sessionId": "pi-2", "title": "Draft a dress", "last": "2026-12-28T10:00:00.000Z", "project": "/designs/dress.fcraft"},
                    {"sessionId": "pi-1", "title": "", "last": "2026-12-27T09:00:00.000Z"},
                    {"title": "no id: skipped"}
                ]})),
            },
            t0(),
        );
        assert_eq!(
            events,
            vec![Event::History(vec![
                Conversation {
                    session_id: "pi-2".into(),
                    title: "Draft a dress".into(),
                    last: "2026-12-28T10:00:00.000Z".into()
                },
                Conversation {
                    session_id: "pi-1".into(),
                    title: String::new(),
                    last: "2026-12-27T09:00:00.000Z".into()
                },
            ])]
        );
        assert_eq!(again.state(), State::Ready, "a history changes nothing");
        session.handle_at(
            Incoming::Reply {
                id: 3,
                result: Ok(json!({"sessionId": "pi-1"})),
            },
            t0(),
        );
        session.begin_turn("x", &[]).unwrap();
        let cancel = session.cancel().unwrap();
        assert_eq!(
            cancel,
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "pi-1"}})
        );
        assert!(cancel.get("id").is_none(), "a notification gets no id");
    }

    #[test]
    fn a_permission_question_parses_with_its_options() {
        assert_eq!(
            line(
                r#"{"jsonrpc":"2.0","id":"q1","method":"session/request_permission","params":{"toolCall":{"toolCallId":"c1","title":"Read a file","kind":"read"},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"reject","name":"Deny","kind":"reject_once"}]}}"#
            ),
            Incoming::Permission {
                id: json!("q1"),
                title: "Read a file".into(),
                options: vec![
                    PermissionOption {
                        id: "allow".into(),
                        name: "Allow".into(),
                        kind: "allow_once".into()
                    },
                    PermissionOption {
                        id: "reject".into(),
                        name: "Deny".into(),
                        kind: "reject_once".into()
                    }
                ]
            }
        );
    }

    #[test]
    fn a_peer_message_opens_a_turn_that_turn_ended_closes() {
        let mut session = ready();
        let peer = update(
            "peer_message",
            json!({"peer": {"id": "agent-1", "name": "@agent-1"}, "content": {"type": "text", "text": "Check the seams."}}),
        );
        assert_eq!(
            session.handle_at(peer, t0()),
            vec![Event::Peer {
                from: "@agent-1".into(),
                text: "Check the seams.".into()
            }]
        );
        assert_eq!(
            session.state(),
            State::InTurn,
            "a peer's message is a turn of its own"
        );
        assert!(
            session.begin_turn("mine", &[]).is_err(),
            "the person's message meanwhile steers, it does not start a turn"
        );
        assert!(session.steer("wait, use the back view").is_ok());
        let ended = update("turn_ended", json!({"stopReason": "end_turn"}));
        assert_eq!(
            session.handle_at(ended, t0()),
            vec![Event::TurnEnded {
                reason: "end_turn".into(),
                error: false
            }]
        );
        assert_eq!(session.state(), State::Ready);
        // A peer's turn that fails is said to have failed.
        session.handle_at(update("peer_message", json!({"peer": {"id": "agent-1"}, "content": {"type": "text", "text": "Try again."}})), t0());
        let failed = update("turn_ended", json!({"stopReason": "error"}));
        assert_eq!(
            session.handle_at(failed, t0()),
            vec![Event::TurnEnded {
                reason: "error".into(),
                error: true
            }]
        );
        // A nameless peer goes by its id.
        assert!(
            matches!(update("peer_message", json!({"peer": {"id": "watch"}, "content": {"type": "text", "text": "Still there?"}})), Incoming::Peer { from, .. } if from == "watch")
        );
    }

    #[test]
    fn abandoning_a_turn_closes_it_from_our_side() {
        let mut session = ready();
        session.begin_turn("Draft.", &[]).unwrap();
        session.handle_at(
            tool_call("c1", "mcp__fashioncraft__draft_garment", json!({})),
            t0(),
        );
        let events = session.abandon("Pi did not confirm the stop");
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            finished(
                "c1",
                "mcp__fashioncraft__draft_garment",
                OUTCOME_UNKNOWN,
                true
            )
        );
        assert_eq!(
            events[1],
            Event::TurnEnded {
                reason: "Pi did not confirm the stop".into(),
                error: true
            }
        );
        assert_eq!(session.state(), State::Ready);
        assert!(session.abandon("again").is_empty());
    }

    #[test]
    fn tool_output_is_capped_on_a_character_boundary() {
        let mut session = ready();
        session.begin_turn("x", &[]).unwrap();
        let events = session.handle_at(
            tool_update("c1", "t", "completed", &"é".repeat(MAX_OUTPUT + 50)),
            t0(),
        );
        // A result whose start never came opens its card first.
        let [Event::ToolStarted { .. }, Event::ToolFinished { text, .. }] = events.as_slice()
        else {
            panic!("{events:?}");
        };
        assert_eq!(text.chars().count(), MAX_OUTPUT + 1);
        assert!(text.ends_with('…'));
        assert_eq!(shorten("ééé", 2), "éé…");
        assert_eq!(shorten("ok", 2), "ok");
        // A failed call whose text is only in rawOutput still explains itself.
        let failed = update(
            "tool_call_update",
            json!({"toolCallId": "c2", "status": "failed", "rawOutput": {"error": {"message": "spawn ENOENT"}}}),
        );
        assert!(matches!(failed, Incoming::Tool { output: Some(t), .. } if t == "spawn ENOENT"));
        let image = update(
            "tool_call_update",
            json!({"toolCallId": "c3", "status": "completed", "content": [{"type": "image", "data": "AA==", "mimeType": "image/png"}]}),
        );
        assert!(matches!(image, Incoming::Tool { output: Some(t), .. } if t == "[image]"));
    }

    #[test]
    fn without_the_contract_a_bare_title_is_the_tools_name() {
        assert!(matches!(
            update("tool_call", json!({"toolCallId": "c1", "title": "mcp__fashioncraft__simulate", "status": "pending"})),
            Incoming::Tool { name: Some(n), title: Some(t), .. } if n == "mcp__fashioncraft__simulate" && t == "mcp__fashioncraft__simulate"
        ));
        assert!(matches!(
            update(
                "tool_call",
                json!({"toolCallId": "c2", "title": "Running the simulation", "status": "pending"})
            ),
            Incoming::Tool { name: None, .. }
        ));
    }

    #[test]
    fn replayed_user_text_and_status_pass_through() {
        assert_eq!(
            update(
                "user_message_chunk",
                json!({"content": {"type": "text", "text": "Draft a skirt."}})
            ),
            Incoming::UserText {
                text: "Draft a skirt.".into()
            }
        );
        assert_eq!(
            line(
                r#"{"jsonrpc":"2.0","method":"_auth/status_update","params":{"authStatus":{"label":"Not logged in"}}}"#
            ),
            Incoming::AuthStatus("Not logged in".into())
        );
        assert_eq!(
            update(
                "current_model_update",
                json!({"currentModelId": "zai/glm-5.4"})
            ),
            Incoming::ModelChanged("zai/glm-5.4".into())
        );
        assert_eq!(
            update(
                "config_option_update",
                json!({"configOptions": [{"type": "select", "id": "model", "name": "Modèle", "currentValue": "a", "options": [{"value": "a", "name": "A"}, {"value": "b", "name": "B"}]}]})
            ),
            Incoming::ConfigOptions(vec![ConfigOption {
                id: "model".into(),
                name: "Modèle".into(),
                current: Some("a".into()),
                choices: vec![("a".into(), "A".into()), ("b".into(), "B".into())]
            }])
        );
        let mut session = ready();
        let events = session.handle_at(
            Incoming::UserText {
                text: "Draft a skirt.".into(),
            },
            t0(),
        );
        assert_eq!(events, vec![Event::User("Draft a skirt.".into())]);
        assert!(
            session
                .handle_at(chunk("text with no turn open"), t0())
                .is_empty(),
            "text outside a turn is nothing to show"
        );
        assert!(session.handle_at(thought("nor a thought"), t0()).is_empty());
    }
}
