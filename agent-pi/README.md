# FashionCraft Pi agent adapter (`agent-pi/`)

Pi as an **ACP agent** (Agent Client Protocol, JSON-RPC 2.0 over stdio) for FashionCraft's
Assistant panel: the connection **Pi (agent, ACP)**. The app starts this adapter as a child
process and speaks ACP to it; each chat session is one `pi --mode rpc` process whose tools are
FashionCraft's own MCP server. Rewritten from the owner's MIT `vibecad` adapter, parametrised for
FashionCraft: no lab path, no hard-coded provider or key, no swarm.

The contract both sides honour is §3.2 of `docs/pi-agent-chat-plan.md` (in the repository).

```
FashionCraft window ──(child, own process group, ACP over stdio)──> fashioncraft-acp.mjs ──(one `pi --mode rpc` per session)──> Pi
      ▲                                                                     │ registers, from session/new.mcpServers            │
      └──────────── chat-owned loopback endpoint (0600 token file) ◄────────┴──────────────────────────────────────────────────┘
                                                            fashioncraft-cli mcp --chat  (the model's tools: mcp__fashioncraft__*)
```

## Requirements

- **Node.js 22 or newer** and **Pi** (`@earendil-works/pi-coding-agent`, tested with 1.12.0) on
  the person's machine. The adapter installs nothing and holds no dependency; the app says how
  to install Node and Pi and installs nothing itself.
- A pi provider logged in (Pi's own login), or an API key in Pi's environment — the adapter
  never stores or forwards a key.

## Install (human seat / launcher)

```sh
node agent-pi/bin/install.mjs
```

It writes **`agent-pi/bin/fashioncraft-acp`** (a `.cmd` beside it on Windows) with the node and
pi paths found now — a desktop app does not read your shell's PATH — and prepares the isolated
Pi agent dir: the app's session folder, then `pi-agent` — `~/Library/Application Support/FashionCraft/session/pi-agent`
on macOS, `%LOCALAPPDATA%\FashionCraft\session\pi-agent` on Windows, `~/.local/share/fashioncraft/session/pi-agent`
on Linux, and under `$FASHIONCRAFT_DATA_DIR/session` when the app is given one. The Assistant sets this
folder up by itself at its first message (the logins and the default model below); this script is for
other ACP hosts. It copies `models.json`, `models-store.json` and `auth.json` from `~/.pi/agent` with
mode `0600`, when present, and writes the isolated `settings.json` with the default provider and model
of your own Pi's settings (never your packages), so the agent answers with the model you use.
Options: `--dir <path>`, `--bin <path>`, `--profile <name>`, `--generic` (a portable launcher that
resolves node and pi at run time; the committed `bin/fashioncraft-acp` is that launcher), `--no-logins`.

When the app starts the adapter itself it passes its session folder in
`FASHIONCRAFT_ACP_DIR`, which wins over the launcher's default.

Every package ships `acp/`, `bin/`, `package.json` and this README beside the program (the
installer's `agent-pi` folder, the app's `Contents/MacOS/agent-pi`, the tarball's and the
AppImage's `bin/agent-pi`): the app looks for the adapter next to its executable. `test/` is not
shipped. Node and Pi are the person's to install; the settings page names what is missing.

## Profiles (`FASHIONCRAFT_ACP_PROFILE`)

| profile | Pi dir | tools | for |
|---|---|---|---|
| `fashioncraft` *(default)* | isolated: `PI_CODING_AGENT_DIR = $FASHIONCRAFT_ACP_DIR` (own sessions, models, logins copied by `install.mjs`) | `read_text,view_image,pdf_to_images,mcp__fashioncraft__*`; flags `--no-extensions -e builtin:mcp -e fashioncraft-acp-bridge.ts --no-skills --no-prompt-templates --no-context-files` | the chat seat: nothing of the person's Pi loads but the copied logins |
| `user` | the person's own Pi dir (`~/.pi/agent`), same flags | same allowlist | an explicit choice; **residual**: Pi connects the servers of the person's own `mcp.json` at session start (their processes run); `--tools` only filters which tools are *declared*, so only `mcp__fashioncraft__*` reach the model but the other servers are up |
| `full` | the person's own Pi dir, discovery on, no allowlist | the person's whole Pi | **ungated**: bash, edit and write run outside Settings › Permissions and the project's undo history |

`--no-extensions` alone disables Pi's built-in MCP support too (measured on Pi 1.12.0: no server
started, `extension_error: … no loaded extension connects MCP servers`); `-e builtin:mcp` keeps
it and nothing else. The picture/PDF readers (`view_image`, `pdf_to_images`, from
`pi-file-vision`) are not loaded by default (no lab path); a person who wants them passes their
extension through `FASHIONCRAFT_ACP_EXTRA_EXTENSIONS`; a name in `--tools` that does not exist is
harmless.

## Environment

| Variable | Meaning |
|---|---|
| `FASHIONCRAFT_ACP_DIR` | base of everything the adapter writes: `sessions/`, `acp-sessions.json`, `preferences.json`, `acp.log`, `work/`, `mesh/`. **Nothing is written inside `agent-pi/` nor under `~/.pi` by the adapter.** |
| `FASHIONCRAFT_ACP_PROFILE` | `fashioncraft` (default), `user`, `full` |
| `FASHIONCRAFT_ACP_TOOLS` | overrides the tool allowlist |
| `FASHIONCRAFT_ACP_EXTRA_EXTENSIONS` | `path.delimiter`-separated `-e` paths, each optionally `path|prompt-file.md`; the prompt file is appended to the system prompt before the host's |
| `FASHIONCRAFT_ACP_READ_ROOTS` | `path.delimiter`-separated roots `read_text` may read (replaces the defaults) |
| `FASHIONCRAFT_ACP_MODEL` / `FASHIONCRAFT_ACP_THINKING` | defaults; the model and reasoning the person picked in the panel are remembered (in `$FASHIONCRAFT_ACP_DIR/preferences.json`) and win |
| `FASHIONCRAFT_ACP_LOG=1` | trace on stderr (the log file is always written, redacted) |
| `MESH_ALIAS` / `MESH_ROOMS` | only when a lab launcher sets them: the session's name and rooms on Pi Mesh; inert without a mesh extension |

The Pi child gets every `PI_*` variable removed except `PI_OFFLINE` (and `PI_CODING_AGENT_DIR`,
set only by the isolated profile), and every `FASHIONCRAFT_*` variable removed except
`FASHIONCRAFT_ACP_*`; the chat token is never passed in the environment or on a command line.

## What the adapter does

- **ACP**: `initialize`, `session/new`, `session/load`, `session/prompt`, `session/cancel`,
  `session/set_config_option`, and the `history` extension (past conversations). Unknown methods
  → `-32601`; unknown `sessionUpdate` kinds are ignored.
- **Tool cards**: `tool_call.title` is the tool name alone; `rawInput` the arguments (≤ 32 KB,
  else omitted); `_meta.tool = {name}`, `_meta.title = "<name> <args summary>"`; `kind` is `read`
  for `read_text`, `other` otherwise; `status` ∈ `pending|in_progress|completed|failed`; the
  result text holds ≤ 2 000 chars and `[image]` where the result had pictures (pictures are shown
  by the app from its own window result). Every card is correlated by `toolCallId`. A card with
  no tool behind it (the loop breaker) carries `_meta.notice: true`.
- **Steer**: `session/prompt` with `_meta.steer: true` → Pi `steer`, answered at once
  `{stopReason: "end_turn", _meta: {steered: true}}`, never counted as a prompt and never waiting
  for `agent_settled`. Any other second `session/prompt` while one runs is refused `-32602`.
- **Turn end**: resolved on `agent_settled`, not `agent_end` (retries, compaction, steering and
  follow-up can follow `agent_end`); `disposition: "handled"` ends at once.
- **Stop**: `session/cancel` → Pi `clear_queue` then `abort`; an unconfirmed cancellation is
  reported in the chat. An open tool call without a result is marked failed *outcome unknown*.
- **Model and reasoning**: `configOptions` (`model` with every provider/model Pi has, current
  provider first; `thinkingLevel`), `session/set_config_option` confirmed by the returned
  snapshot. A refused model goes back to the one that worked; the error is worded without "auth"
  words.
- **Resume**: `session/load` → `switch_session`, verified (`get_state` must name the file and Pi
  id), then the active branch replays `user_message_chunk` / `agent_message_chunk` /
  `tool_call*` updates. No replayed call executes; a forked transcript shows the confirmed
  branch only.
- **System prompt**: Pi sends the model nothing of an MCP server's own `instructions` with
  `direct` exposure (measured on 1.12.0). The adapter appends `acp/INSTRUCTIONS.md` first, then
  any extra prompt files, then the host's `session/new.systemPrompt` (or
  `_meta.systemPrompt.append`) through `--append-system-prompt`.
- **Bridge** (`acp/fashioncraft-acp-bridge.ts`): registers the handed-over MCP server under the
  fixed name `fashioncraft` with `exposure: "direct"`, its arguments unchanged (`mcp --chat`),
  nothing written to Pi's or MCP configuration; waits in `before_agent_start` until
  `mcp__fashioncraft__*` are declared (returns at once in practice; fails with a message after
  180 s); registers `read_text`.
- **Peers**: a message from another agent (Pi Mesh inbound, when a mesh extension is loaded) is
  shown as `peer_message` and a turn no prompt began is closed by `turn_ended`.
- **Log**: `$FASHIONCRAFT_ACP_DIR/acp.log`, with bearer tokens and token/secret/password/key
  fields masked; prompt text is never written.

## Limits

- `read_text`, `view_image` and `pdf_to_images` are the adapter's own tools: **outside** Settings ›
  Permissions and the project's undo history. `read_text` reads text files only inside its roots
  (the session's `work/`, `Documents/FashionCraft`, the temporary folders — or
  `FASHIONCRAFT_ACP_READ_ROOTS`) and refuses hidden paths, Pi's and the adapter's private folders,
  binaries and files over 256 KiB. A peer naming a file is not permission to read it.
- The Permissions and the one-undo-step-per-message cover the `mcp__fashioncraft__*` tools only.
- Profile `full` is ungated (see above). None of this is a sandbox: the allowlist is not one.
- The chat progresses only while the window paints (the app's reader thread requests repaints).
- Pi's RPC is not stable across major versions: the tested Pi version is written here (1.12.0);
  re-record the fixtures on a bump.

## Tests

```sh
node --test agent-pi/test/*.test.mjs
```

No credentials, no window, no network: the adapter is driven by a deterministic scripted Pi RPC
peer (`test/fake-pi.mjs`) and a scripted ACP agent (`test/acp-test-agent.mjs`) that runs the MCP
server it is given (`test/fake-mcp.mjs`). `FASHIONCRAFT_TEST_PI=1` additionally runs the real Pi
(no model, no credentials) to check that the bridge loads under the restricted flags; it is
skipped by default. `test/acp-test-agent.mjs` can be driven by hand on stdio (its header shows
the lines to send).

CI runs these tests in the desktop job of `.github/workflows/cpu.yml` (Node 22); they are never
part of `scripts/check-cpu.ps1`.

## Provenance

Rewritten from the owner's `vibecad` ACP adapter (MIT: `vibecad-acp.mjs`, `pi-rpc.mjs`,
`vibecad-acp-bridge.ts`, `INSTRUCTIONS.md`). The behaviour (RPC framing, settle
semantics, replay, peer turns, login wording, redaction) is kept; the app name, the MCP contract
(`_meta.tool`, `_meta.title`, `_meta.notice`, `_meta.steer`, `kind`), the profiles, the isolated
dir and the paths are FashionCraft's. MIT, like the repository.
