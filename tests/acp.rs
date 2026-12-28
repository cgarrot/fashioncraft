//! The ACP session against recorded agent output: a whole message in the adapter's shapes
//! (`tests/fixtures/acp/`, written by hand from the contract of `docs/pi-agent-chat-plan.md`
//! §3.2; one line, `_auth/status_update`, is there for other adapters, ours sends none), through
//! the public `fashioncraft::acp` API, with no process. With `FASHIONCRAFT_ACP_REPLAY=<file>` the
//! same read replays a two-way session recorded from the real adapter, as the app drives it.

use fashioncraft::acp::{Event, Incoming, Session, State, parse};
use serde_json::json;
use std::time::Instant;

fn fixture_lines(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/acp/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_whole_message_from_the_adapter_shows_as_the_panel_expects() {
    let lines = fixture_lines("t-shirt-turn.jsonl");
    let frames: Vec<Incoming> = lines
        .iter()
        .map(|l| parse(l).expect("every fixture line is a frame"))
        .collect();
    assert_eq!(frames.len(), 23);

    let mut session = Session::new();
    let initialize = session.initialize("fashioncraft", "0.2.9");
    assert_eq!(initialize["method"], "initialize");
    let mut events = session.handle(frames[0].clone());
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(session.agent(), "Pi (fashioncraft)");
    assert_eq!(session.state(), State::Starting);

    let open = session
        .open(
            "/session/pi-agent/work",
            &[json!({"name": "fashioncraft", "command": "fashioncraft-cli", "args": ["mcp", "--chat"]})],
            Some("FashionCraft's note"),
            None,
            None,
        )
        .unwrap();
    assert_eq!(open["method"], "session/new");
    events.extend(session.handle(frames[1].clone()));
    events.extend(session.handle(frames[2].clone()));
    assert!(matches!(&events[0], Event::AuthStatus(label) if label == "zai: signed in"));
    let Some(Event::Ready {
        session_id,
        agent,
        meta,
        config,
    }) = events.get(1)
    else {
        panic!("{events:?}");
    };
    assert_eq!(session_id, "6f1c9a2e");
    assert_eq!(agent, "Pi (fashioncraft)");
    assert_eq!(meta["pi"]["model"], "zai/glm-5.4");
    assert_eq!(meta["pi"]["thinking"], "max");
    assert_eq!(config.len(), 2);
    assert_eq!(config[0].id, "model");
    assert_eq!(config[1].current.as_deref(), Some("max"));
    assert_eq!(session.state(), State::Ready);
    assert_eq!(session.id(), Some("6f1c9a2e"));

    let prompt = session
        .begin_turn("Draft a t-shirt, simulate it and show me.", &[])
        .unwrap();
    assert_eq!(prompt["id"], 3);
    assert_eq!(
        prompt["params"]["prompt"][0]["text"],
        "Draft a t-shirt, simulate it and show me."
    );
    events.clear();
    for frame in &frames[3..] {
        events.extend(session.handle(frame.clone()));
    }

    let kind = |e: &Event| -> &'static str {
        match e {
            Event::Ready { .. } => "ready",
            Event::Failed(_) => "failed",
            Event::Meta(_) => "meta",
            Event::Text(_) => "text",
            Event::TextAppend(_) => "text+",
            Event::Thought(_) => "thought",
            Event::ToolStarted { .. } => "tool-start",
            Event::ToolFinished { is_error: true, .. } => "tool-failed",
            Event::ToolFinished { .. } => "tool-done",
            Event::Notice(_) => "notice",
            Event::TurnEnded { .. } => "turn-ended",
            Event::User(_) => "user",
            Event::ConfigOptions(_) => "config",
            Event::History(_) => "history",
            Event::ModelChanged(_) => "model",
            Event::AuthStatus(_) => "auth",
            Event::Peer { .. } => "peer",
            Event::Permission { .. } => "permission",
            Event::Unsupported { .. } => "unsupported",
        }
    };
    let shown: Vec<&str> = events.iter().map(kind).collect();
    assert_eq!(
        shown,
        vec![
            "thought",
            "text",
            "tool-start",
            "tool-done",
            "text",
            "text+",
            "tool-start",
            "tool-done",
            "tool-start",
            "tool-failed",
            "tool-start",
            "tool-failed",
            "notice",
            "text",
            "text+",
            "turn-ended",
        ],
        "reasoning, then text, each card found by its id, the loop breaker as a notice once, the end"
    );

    // What the cards say.
    let cards: Vec<&Event> = events
        .iter()
        .filter(|e| kind(e).starts_with("tool-"))
        .collect();
    let Event::ToolStarted {
        id,
        name,
        title,
        arguments,
    } = cards[2]
    else {
        panic!()
    };
    assert_eq!(
        (id.as_str(), name.as_str()),
        ("call_02", "mcp__fashioncraft__draft_garment")
    );
    assert_eq!(title, "Drafting a tshirt");
    assert_eq!(*arguments, json!({"kind": "tshirt"}));
    let Event::ToolFinished {
        id, text, is_error, ..
    } = cards[5]
    else {
        panic!()
    };
    assert_eq!(id, "call_03");
    assert!(text.contains("cloth starts inside the body"));
    assert!(*is_error);
    let Some(Event::Notice(said)) = events.iter().find(|e| kind(e) == "notice") else {
        panic!()
    };
    assert!(said.starts_with("The same mcp__fashioncraft__simulate call failed twice."));
    assert_eq!(
        events
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) | Event::TextAppend(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<String>(),
        "Let me look at the scene first.An empty scene on a 175 cm avatar. Drafting the t-shirt.Done, with one thing to check by hand."
    );
    assert!(
        matches!(events.last(), Some(Event::TurnEnded { reason, error: false }) if reason == "end_turn")
    );
    assert_eq!(session.state(), State::Ready);
    assert!(
        session.open_tools().next().is_none(),
        "every card is closed at the end"
    );
    assert!(events.iter().all(|e| !matches!(e, Event::Failed(_))));
}

#[test]
fn a_stopped_message_through_the_public_api() {
    let lines = fixture_lines("t-shirt-turn.jsonl");
    let frames: Vec<Incoming> = lines.iter().map(|l| parse(l).unwrap()).collect();
    let mut session = Session::new();
    session.initialize("fashioncraft", "0.2.9");
    session.handle(frames[0].clone());
    session.open("/work", &[], None, None, None).unwrap();
    session.handle(frames[2].clone());
    session.begin_turn("Draft.", &[]).unwrap();
    // Text, then a tool call that is still running when the person stops the agent.
    session.handle(frames[5].clone());
    session.handle(frames[6].clone());
    let cancel = session.cancel().expect("a message is in flight");
    assert_eq!(cancel["method"], "session/cancel");
    let events = session.handle(Incoming::Reply {
        id: 3,
        result: Ok(json!({"stopReason": "cancelled"})),
    });
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        matches!(&events[0], Event::ToolFinished { is_error: true, text, .. } if text == fashioncraft::acp::OUTCOME_UNKNOWN)
    );
    assert!(
        matches!(&events[1], Event::TurnEnded { reason, error: false } if reason == "cancelled")
    );
    assert_eq!(session.state(), State::Ready);
}

#[test]
fn streaming_through_the_public_api_flushes_by_time() {
    use fashioncraft::acp::State;
    let mut session = Session::new();
    session.initialize("fashioncraft", "0.2.9");
    session.handle(Incoming::Reply {
        id: 1,
        result: Ok(json!({"agentInfo": {"title": "Pi (fashioncraft)"}})),
    });
    session.open("/work", &[], None, None, None).unwrap();
    session.handle(Incoming::Reply {
        id: 2,
        result: Ok(json!({"sessionId": "s"})),
    });
    assert_eq!(session.state(), State::Ready);
    session.begin_turn("Hi", &[]).unwrap();
    let t0 = Instant::now();
    let chunk = |text: &str| Incoming::Text {
        thought: false,
        text: text.into(),
    };
    assert_eq!(
        session.handle_at(chunk("Hel"), t0),
        vec![Event::Text("Hel".into())]
    );
    assert!(session.handle_at(chunk("lo, "), t0).is_empty());
    assert!(
        session
            .flush(t0 + std::time::Duration::from_millis(30))
            .is_empty(),
        "not due yet"
    );
    assert_eq!(
        session.flush(t0 + std::time::Duration::from_millis(60)),
        vec![Event::TextAppend("lo, ".into())]
    );
    assert!(
        session
            .flush(t0 + std::time::Duration::from_millis(61))
            .is_empty(),
        "nothing more waiting"
    );
}

/// Opt-in: a whole session with the real adapter, recorded both ways
/// (`FASHIONCRAFT_ACP_REPLAY=<file>`, one `{"dir":"out"|"in","msg":…}` per line, as
/// `agent-pi/test` and the Phase 0 spike record it). The app's side is replayed as a host would
/// drive it: every recorded request is rebuilt through `Session` (same method, same shape),
/// every recorded answer is fed to it, and the conversation it shows is counted.
#[test]
fn a_recorded_session_with_the_real_adapter_replays_as_the_app_drives_it() {
    let Ok(file) = std::env::var("FASHIONCRAFT_ACP_REPLAY") else {
        eprintln!("FASHIONCRAFT_ACP_REPLAY is not set: no recorded adapter transcript to replay");
        return;
    };
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
    let mut session = Session::new();
    let mut events: Vec<Event> = Vec::new();
    let mut messages = 0usize;
    for (n, line) in text.lines().enumerate() {
        let record: serde_json::Value =
            serde_json::from_str(line).unwrap_or_else(|e| panic!("{file}:{}: {e}", n + 1));
        let msg = record["msg"].clone();
        let at = format!("{file}:{}", n + 1);
        if record["dir"] == "out" {
            let params = &msg["params"];
            let text_of = |params: &serde_json::Value| {
                params["prompt"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "text")
                    .map(|b| b["text"].as_str().unwrap_or("").to_owned())
                    .collect::<String>()
            };
            let images_of = |params: &serde_json::Value| -> Vec<fashioncraft::acp::Image> {
                params["prompt"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "image")
                    .map(|b| fashioncraft::acp::Image {
                        mime: b["mimeType"].as_str().unwrap_or("").to_owned(),
                        base64: b["data"].as_str().unwrap_or("").to_owned(),
                    })
                    .collect()
            };
            let built = match (
                msg["method"].as_str().unwrap_or(""),
                params["_meta"]["steer"].as_bool(),
            ) {
                ("initialize", _) => session.initialize("fashioncraft", "0.2.9"),
                ("session/new", _) => session
                    .open(
                        params["cwd"].as_str().unwrap(),
                        params["mcpServers"].as_array().unwrap(),
                        params["systemPrompt"]["content"][0]["text"].as_str(),
                        None,
                        params["params"]
                            .get("_meta")
                            .and_then(|m| m.get("project"))
                            .and_then(|p| p.as_str()),
                    )
                    .unwrap(),
                ("session/prompt", Some(true)) => session
                    .steer(&text_of(params))
                    .unwrap_or_else(|e| panic!("{at}: {e}")),
                ("session/prompt", _) => {
                    messages += 1;
                    session
                        .begin_turn(&text_of(params), &images_of(params))
                        .unwrap_or_else(|e| panic!("{at}: {e}"))
                }
                ("session/set_config_option", _) => session
                    .set_config(
                        params["configId"].as_str().unwrap(),
                        params["value"].as_str().unwrap(),
                    )
                    .unwrap(),
                ("session/cancel", _) => session
                    .cancel()
                    .unwrap_or_else(|| panic!("{at}: nothing to cancel")),
                (other, _) => panic!("{at}: the app sends no {other}"),
            };
            assert_eq!(built["method"], msg["method"], "{at}");
            if msg["method"] == "session/prompt" {
                assert_eq!(
                    built["params"]["prompt"], params["prompt"],
                    "{at}: the same content blocks"
                );
            }
            if msg["method"] == "session/new" {
                assert_eq!(
                    built["params"]["systemPrompt"], params["systemPrompt"],
                    "{at}: the same session system prompt"
                );
                assert_eq!(
                    built["params"]["mcpServers"], params["mcpServers"],
                    "{at}: the server handed over unchanged"
                );
            }
            continue;
        }
        let Some(incoming) = parse(&msg.to_string()) else {
            panic!("{at}: the agent wrote a line that is no frame: {msg}");
        };
        events.extend(session.handle(incoming));
    }
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for event in &events {
        let kind = match event {
            Event::Text(_) | Event::TextAppend(_) => "text",
            Event::Thought(_) => "thought",
            Event::ToolStarted { .. } => "tool-start",
            Event::ToolFinished { is_error: true, .. } => "tool-failed",
            Event::ToolFinished { .. } => "tool-done",
            Event::TurnEnded { error: true, .. } => "turn-failed",
            Event::TurnEnded { .. } => "turn-ended",
            other => {
                let name = match other {
                    Event::Ready { .. } => "ready",
                    Event::Failed(_) => "failed",
                    Event::Notice(_) => "notice",
                    Event::ConfigOptions(_) => "config",
                    Event::History(_) => "history",
                    _ => "other",
                };
                name
            }
        };
        match kinds.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    eprintln!(
        "{file}: {messages} messages, {} events: {kinds:?}",
        events.len()
    );
    assert!(messages >= 3, "the transcript holds {messages} messages");
    assert_eq!(session.state(), State::Ready, "the last message ended");
    assert!(session.open_tools().next().is_none(), "no card left open");
    // Every card names its tool: a notice never opens an empty one.
    for event in &events {
        if let Event::ToolStarted { id, name, .. } = event {
            assert!(!name.is_empty(), "a card with no tool ({file}): {event:?}");
            assert!(
                !id.starts_with("loop-"),
                "the loop breaker is a notice, not a card: {event:?}"
            );
        }
    }
    let count = |kind: &str| {
        kinds
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or(0, |(_, n)| *n)
    };
    // The transcript: `tool` (two calls), `loop` (four failures, one notice), `big` (one), a
    // message that waits and is stopped, and a Pi that dies mid-call (its card, closed unknown).
    assert_eq!(
        (
            count("tool-start"),
            count("tool-done"),
            count("tool-failed")
        ),
        (8, 3, 5),
        "{kinds:?}"
    );
    assert_eq!(count("notice"), 1, "{kinds:?}");
    assert_eq!(
        count("turn-failed"),
        2,
        "the refused login and the Pi that died: {kinds:?}"
    );
    assert!(
        events.iter().any(
            |e| matches!(e, Event::TurnEnded { reason, error: true } if reason.contains("exited"))
        ),
        "a Pi that dies mid-call ends its message with that error: {kinds:?}"
    );
    assert!(
        events.iter().any(
            |e| matches!(e, Event::TurnEnded { reason, error: false } if reason == "cancelled")
        ),
        "a stop ends the message as cancelled"
    );
    assert!(
        events.iter().all(|e| !matches!(e, Event::Failed(_))),
        "the session itself never failed"
    );
}
