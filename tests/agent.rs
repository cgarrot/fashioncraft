//! The agent tools, the window's connection file and the MCP server of `fashioncraft-cli mcp`.
use fashioncraft::agent::{
    AppLink, Connection, Content, SessionPlatform, ToolResult, handle_mcp, plain_name,
    project_copy_path, resolve_session_dir, same_token, serve_mcp, tools,
};
use serde_json::{Value, json};

/// Records the calls it gets and answers each with its name.
#[derive(Default)]
struct FakeWindow {
    calls: Vec<(String, Value)>,
}
impl AppLink for FakeWindow {
    fn call(&mut self, name: &str, arguments: &Value) -> ToolResult {
        self.calls.push((name.to_owned(), arguments.clone()));
        ToolResult::text(format!("ran {name}"))
    }
}

#[test]
fn every_tool_has_a_unique_name_and_an_object_schema() {
    let tools = tools();
    let mut names: Vec<_> = tools.iter().map(|t| t.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), tools.len());
    for t in &tools {
        assert!(!t.description.is_empty(), "{}", t.name);
        assert_eq!(t.input_schema["type"], "object", "{}", t.name);
        assert_eq!(t.input_schema["additionalProperties"], false, "{}", t.name);
        for required in t.input_schema["required"].as_array().into_iter().flatten() {
            let key = required.as_str().unwrap();
            assert!(
                t.input_schema["properties"].get(key).is_some(),
                "{}: {key}",
                t.name
            );
        }
    }
    // The fabric presets the tool offers are the app's own.
    let fabric = tools.iter().find(|t| t.name == "set_fabric").unwrap();
    let offered = fabric.input_schema["properties"]["preset"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(offered.len(), fashioncraft::fabrics::PRESETS.len());
}

#[test]
fn the_mcp_server_initializes_lists_tools_and_forwards_calls() {
    let mut window = FakeWindow::default();
    let init = handle_mcp(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
        &mut window,
    )
    .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "fashioncraft");
    // A notification gets no answer.
    assert!(
        handle_mcp(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            &mut window
        )
        .is_none()
    );
    let list = handle_mcp(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        &mut window,
    )
    .unwrap();
    let listed = list["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), tools().len());
    assert!(listed.iter().all(|t| t["inputSchema"]["type"] == "object"));
    // A tool that writes a file, the project's notes or a setting is never read-only.
    let read_only = |name: &str| {
        listed.iter().find(|t| t["name"] == name).unwrap()["annotations"]["readOnlyHint"]
            .as_bool()
            .unwrap()
    };
    for writes in [
        "save_project",
        "export_garment",
        "render",
        "project_notes",
        "render_settings",
        "camera",
        "measure_fabric",
        "points_of_measure",
        "sew",
    ] {
        assert!(!read_only(writes), "{writes} is listed as read-only");
    }
    for reads in [
        "scene_summary",
        "piece_detail",
        "screenshot",
        "check_garment",
        "guide",
    ] {
        assert!(read_only(reads), "{reads} is not listed as read-only");
    }
    let call = handle_mcp(
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "simulate", "arguments": {"seconds": 3}}}),
        &mut window,
    )
    .unwrap();
    assert_eq!(call["result"]["content"][0]["text"], "ran simulate");
    assert_eq!(call["result"]["isError"], false);
    assert_eq!(
        window.calls,
        vec![("simulate".to_owned(), json!({"seconds": 3}))]
    );
    // An unknown tool or method is an error, and the window is not asked.
    let unknown = handle_mcp(
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "rm_rf"}}),
        &mut window,
    )
    .unwrap();
    assert_eq!(unknown["error"]["code"], -32602);
    let missing = handle_mcp(
        &json!({"jsonrpc": "2.0", "id": 5, "method": "nope"}),
        &mut window,
    )
    .unwrap();
    assert_eq!(missing["error"]["code"], -32601);
    assert_eq!(window.calls.len(), 1);
}

#[test]
fn the_stdio_loop_answers_one_line_per_request() {
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        "\n\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        "not json\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"screenshot"}}"#,
        "\n"
    );
    let mut output = Vec::new();
    serve_mcp(input.as_bytes(), &mut output, &mut FakeWindow::default());
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"], json!({}));
    assert_eq!(lines[1]["error"]["code"], -32700);
    assert_eq!(lines[2]["result"]["content"][0]["text"], "ran screenshot");
}

#[test]
fn the_connection_file_round_trips_and_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let connection = Connection {
        port: 4242,
        token: fashioncraft::agent::new_token(),
        pid: 7,
        version: "0.1.0".into(),
    };
    assert_eq!(connection.token.len(), 32);
    connection.write(dir.path()).unwrap();
    assert_eq!(Connection::read(dir.path()), Some(connection));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(fashioncraft::agent::CONNECTION_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
    Connection::remove(dir.path());
    assert_eq!(Connection::read(dir.path()), None);
}

#[test]
fn a_closed_window_answers_with_how_to_open_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut link = fashioncraft::agent::WindowLink::new(dir.path().to_path_buf());
    let result = link.call("scene_summary", &json!({}));
    assert!(result.is_error);
    assert!(result.joined_text().contains("AI agents"));
}

#[test]
fn names_and_tokens_are_checked() {
    assert_eq!(plain_name(" vest ").unwrap(), "vest");
    for bad in ["", "../x", "a/b", "a\\b", ".hidden", "c:x"] {
        assert!(plain_name(bad).is_err(), "{bad}");
    }
    assert!(same_token("abc", "abc"));
    assert!(!same_token("abc", "abd"));
    assert!(!same_token("abc", "abcd"));
    let image = ToolResult {
        content: vec![
            Content::Text { text: "a".into() },
            Content::Image {
                data: "AA==".into(),
                mime_type: "image/png".into(),
            },
        ],
        is_error: false,
    };
    let wire = serde_json::to_value(&image).unwrap();
    assert_eq!(wire["content"][1]["type"], "image");
    assert_eq!(wire["content"][1]["mimeType"], "image/png");
    assert_eq!(image.joined_text(), "a");
}

#[test]
fn base64_matches_the_standard_alphabet_and_padding() {
    use fashioncraft::agent::base64;
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    use fashioncraft::agent::unbase64;
    for bytes in [
        &b""[..],
        b"f",
        b"fo",
        b"foo",
        b"foobar",
        &[0xff, 0xfe, 0xfd, 0, 7],
    ] {
        assert_eq!(unbase64(&base64(bytes)).as_deref(), Some(bytes));
    }
    assert_eq!(unbase64("Zm9v").unwrap(), b"foo");
    assert_eq!(unbase64("Zg").unwrap(), b"f");
    assert!(unbase64("Z").is_none() && unbase64("Zm9*").is_none());
}

#[test]
fn save_project_never_replaces_a_file_unless_told() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = project_copy_path(dir.path(), "summer-tee", false).unwrap();
    assert_eq!(fresh, dir.path().join("summer-tee.json"));
    assert_eq!(
        project_copy_path(dir.path(), "summer-tee.json", false).unwrap(),
        fresh
    );
    std::fs::write(&fresh, "{}").unwrap();
    let refused = project_copy_path(dir.path(), "summer-tee", false).unwrap_err();
    assert!(
        refused.contains("already exists") && refused.contains("overwrite true"),
        "{refused}"
    );
    assert_eq!(
        project_copy_path(dir.path(), "summer-tee", true).unwrap(),
        fresh
    );
    assert!(project_copy_path(dir.path(), "../elsewhere", true).is_err());
    assert_eq!(
        project_copy_path(dir.path(), "summer-tee.FCRAFT", false).unwrap(),
        dir.path().join("summer-tee.fcraft")
    );
    assert!(project_copy_path(dir.path(), ".fcraft", false).is_err());
    let save = tools()
        .into_iter()
        .find(|t| t.name == "save_project")
        .unwrap();
    assert_eq!(
        save.input_schema["properties"]["overwrite"]["type"],
        "boolean"
    );
    assert_eq!(save.input_schema["required"], json!(["name"]));
}

#[test]
fn resolve_session_dir_honors_bundle_plist_and_preview_app_names() {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    let fake_env = |pairs: &[(&str, &str)]| {
        let pairs: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    };
    let home = fake_env(&[("HOME", "/Users/a"), ("APPDATA", "C:/AppData")]);
    let prod = PathBuf::from("/Users/a/Library/Application Support/FashionCraft/session");

    // 1. Real macOS Preview bundle with Info.plist LSEnvironment FASHIONCRAFT_DATA_DIR is picked up
    // by fashioncraft-cli even when launched outside LaunchServices.
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("FashionCraft 0.2.7 Preview.app");
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    let cli = macos.join("fashioncraft-cli");
    std::fs::write(&cli, b"").unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>LSEnvironment</key>
  <dict>
    <key>FASHIONCRAFT_DATA_DIR</key><string>/Users/a/Library/Application Support/Custom-Preview</string>
  </dict>
</dict></plist>"#,
    )
    .unwrap();
    assert_eq!(
        resolve_session_dir(&home, Some(&cli), SessionPlatform::MacOs),
        (
            PathBuf::from("/Users/a/Library/Application Support/Custom-Preview/session"),
            Some(prod.clone())
        )
    );

    // 2. Env var takes precedence over Info.plist.
    let env_override = fake_env(&[("HOME", "/Users/a"), ("FASHIONCRAFT_DATA_DIR", "/override")]);
    assert_eq!(
        resolve_session_dir(&env_override, Some(&cli), SessionPlatform::MacOs),
        (PathBuf::from("/override/session"), None)
    );

    // 3. Preview bundle without Info.plist slugifies `<Stem>.app` cleanly.
    let preview_no_plist =
        Path::new("/Applications/FashionCraft 0.2.7 Preview.app/Contents/MacOS/fashioncraft-cli");
    assert_eq!(
        resolve_session_dir(&home, Some(preview_no_plist), SessionPlatform::MacOs),
        (
            PathBuf::from(
                "/Users/a/Library/Application Support/FashionCraft-0.2.7-Preview/session"
            ),
            Some(prod)
        )
    );
}

#[test]
fn agent_piece_edit_rename_dispatches_rename_panel_preserving_physics() {
    use fashioncraft::{
        agent_ops,
        authoring::{self, Command},
        garment::presets::{self, GarmentKind},
    };
    let template = presets::basic(GarmentKind::Tshirt, 0);
    let id = template.panels[0].id.clone();
    let plan = agent_ops::plan(
        &template,
        "piece_edit",
        &json!({
            "piece": id,
            "operation": "rename",
            "name": "  Front Bodice  "
        }),
    )
    .unwrap();
    match &plan.command {
        Command::RenamePanel { panel, name } => {
            assert_eq!(panel, &template.panels[0].id);
            assert_eq!(name, "Front Bodice");
        }
        other => panic!("expected Command::RenamePanel, got {}", other.name()),
    }
    assert_eq!(plan.command.name(), "Rename piece");
    let edit = authoring::apply(&template, plan.command).unwrap();
    assert_eq!(edit.template.panels[0].name, "Front Bodice");
    assert!(!edit.reset_simulation);
    assert!(authoring::same_physics(&template, &edit.template));
    assert!(authoring::only_appearance_changed(
        &template,
        &edit.template
    ));
}

/// A fake window on loopback for the two connection files: answers each call with `<tool> ok`
/// when the token matches, else with the window's refusal, and records the tokens it was sent.
struct FakeLoopback {
    port: u16,
    tokens: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeLoopback {
    fn start(token: &str) -> Self {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected = Arc::new(Mutex::new(token.to_owned()));
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (expected2, tokens2, stop2) = (expected, tokens.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Some platforms inherit the listener's nonblocking flag. Accept
                        // can precede the first request byte; do not drop a valid client.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                            .unwrap();
                        let mut line = String::new();
                        let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut line);
                        let Ok(request) =
                            serde_json::from_str::<fashioncraft::agent::LinkRequest>(&line)
                        else {
                            continue;
                        };
                        tokens2.lock().unwrap().push(request.token.clone());
                        let result = if same_token(&request.token, &expected2.lock().unwrap()) {
                            ToolResult::text(format!("{} ok", request.name))
                        } else {
                            ToolResult::error("Wrong token: restart the MCP server or FashionCraft")
                        };
                        let answer = serde_json::to_string(&fashioncraft::agent::LinkResponse {
                            id: request.id,
                            result,
                        })
                        .unwrap();
                        let mut writer = stream;
                        let _ = writer.write_all(answer.as_bytes());
                        let _ = writer.write_all(b"\n");
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            tokens,
            stop,
            thread: Some(thread),
        }
    }
    fn tokens(&self) -> Vec<String> {
        self.tokens.lock().unwrap().clone()
    }
}

impl Drop for FakeLoopback {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn connection_to(port: u16, token: &str) -> Connection {
    Connection {
        port,
        token: token.to_owned(),
        pid: 7,
        version: "0.1.0".into(),
    }
}

#[test]
fn the_chat_connection_file_is_read_by_chat_links_only() {
    use fashioncraft::agent::{CHAT_CONNECTION_FILE, WindowLink};
    let dir = tempfile::tempdir().unwrap();
    let token = fashioncraft::agent::new_token();
    let window = FakeLoopback::start(&token);
    connection_to(window.port, &token)
        .write_to(dir.path(), CHAT_CONNECTION_FILE)
        .unwrap();

    // The external agents' link does not see the chat's file, and nothing is sent.
    let mut external = WindowLink::new(dir.path().to_path_buf());
    let refused = external.call("scene_summary", &json!({}));
    assert!(refused.is_error, "{}", refused.joined_text());
    assert!(
        refused.joined_text().contains("AI agents"),
        "{}",
        refused.joined_text()
    );
    assert!(window.tokens().is_empty());

    // The chat link reaches the chat's endpoint with the file's token.
    let mut chat = WindowLink::chat(dir.path().to_path_buf());
    let result = chat.call("scene_summary", &json!({}));
    assert!(!result.is_error, "{}", result.joined_text());
    assert_eq!(result.joined_text(), "scene_summary ok");
    assert_eq!(window.tokens(), vec![token.clone()]);

    // The file is read before every call: a restarted window (new token and port) answers too.
    let restarted = fashioncraft::agent::new_token();
    let window = {
        let second = FakeLoopback::start(&restarted);
        connection_to(second.port, &restarted)
            .write_to(dir.path(), CHAT_CONNECTION_FILE)
            .unwrap();
        second
    };
    let result = chat.call("piece_detail", &json!({}));
    assert_eq!(result.joined_text(), "piece_detail ok");
    assert_eq!(window.tokens(), vec![restarted.clone()]);

    // A stale token (the file names one the window no longer accepts) gets the window's refusal.
    let stale = "0".repeat(32);
    connection_to(window.port, &stale)
        .write_to(dir.path(), CHAT_CONNECTION_FILE)
        .unwrap();
    let wrong = chat.call("scene_summary", &json!({}));
    assert!(wrong.is_error);
    assert!(
        wrong.joined_text().contains("Wrong token"),
        "{}",
        wrong.joined_text()
    );
    assert_eq!(window.tokens().last().unwrap(), &stale);

    // Without the chat's file, the message says what to connect (not "AI agents are off").
    fashioncraft::agent::Connection::remove_named(dir.path(), CHAT_CONNECTION_FILE);
    let gone = chat.call("scene_summary", &json!({}));
    assert!(gone.is_error);
    let text = gone.joined_text();
    assert!(text.contains("Assistant has no agent connected"), "{text}");
    assert!(text.contains("Connect Pi (agent, ACP)"), "{text}");
    assert!(!text.contains("AI agents are off"), "{text}");
}

#[test]
fn the_external_connection_file_is_read_by_external_links_only() {
    use fashioncraft::agent::WindowLink;
    let dir = tempfile::tempdir().unwrap();
    let token = fashioncraft::agent::new_token();
    let window = FakeLoopback::start(&token);
    connection_to(window.port, &token)
        .write(dir.path())
        .unwrap();

    let mut external = WindowLink::new(dir.path().to_path_buf());
    let result = external.call("scene_summary", &json!({}));
    assert!(!result.is_error, "{}", result.joined_text());
    assert_eq!(result.joined_text(), "scene_summary ok");

    let mut chat = WindowLink::chat(dir.path().to_path_buf());
    let refused = chat.call("scene_summary", &json!({}));
    assert!(refused.is_error);
    assert!(
        refused
            .joined_text()
            .contains("Assistant has no agent connected"),
        "{}",
        refused.joined_text()
    );
    assert_eq!(window.tokens(), vec![token]);
}

#[test]
fn the_chat_connection_file_round_trips_and_is_private() {
    use fashioncraft::agent::{CHAT_CONNECTION_FILE, Connection};
    let dir = tempfile::tempdir().unwrap();
    let connection = connection_to(4243, &fashioncraft::agent::new_token());
    connection
        .write_to(dir.path(), CHAT_CONNECTION_FILE)
        .unwrap();
    assert_eq!(
        Connection::read_from(dir.path(), CHAT_CONNECTION_FILE),
        Some(connection.clone())
    );
    assert_eq!(
        Connection::read(dir.path()),
        None,
        "the external read does not see the chat's file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(CHAT_CONNECTION_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
    Connection::remove_named(dir.path(), CHAT_CONNECTION_FILE);
    assert_eq!(
        Connection::read_from(dir.path(), CHAT_CONNECTION_FILE),
        None
    );
    assert!(!dir.path().join(CHAT_CONNECTION_FILE).exists());
}
