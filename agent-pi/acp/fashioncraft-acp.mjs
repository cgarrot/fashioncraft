#!/usr/bin/env node
// fashioncraft-acp — Pi as an ACP agent for FashionCraft's Assistant panel (Pi (agent, ACP)).
// Rewritten from the owner's MIT vibecad adapter, parametrised for FashionCraft: no lab path,
// no hard-coded provider or key.
//
//   node fashioncraft-acp.mjs        (ACP JSON-RPC 2.0 over stdin/stdout, protocol version 1)
//
// The app starts this program, calls initialize, session/new {cwd, mcpServers, systemPrompt},
// then session/prompt with text and pictures. Each session runs one `pi --mode rpc` process with:
//   - the FashionCraft MCP server the app handed over in session/new.mcpServers (its args, `mcp
//     --chat`, unchanged), registered by fashioncraft-acp-bridge.ts under `fashioncraft` with
//     direct exposure, so the model sees mcp__fashioncraft__*;
//   - acp/INSTRUCTIONS.md, then the host's systemPrompt, appended to Pi's system prompt (Pi sends
//     the model nothing of the MCP server's own instructions with direct exposure);
//   - an isolated Pi agent dir ($FASHIONCRAFT_ACP_DIR) in the default `fashioncraft` profile.
// Nothing is written inside this package or under ~/.pi by this adapter.
//
// Environment (all optional except that the app sets FASHIONCRAFT_ACP_DIR):
//   FASHIONCRAFT_ACP_DIR        base of everything written (sessions, index, preferences, log, work/)
//   FASHIONCRAFT_ACP_PROFILE    fashioncraft (default) | user | full
//   FASHIONCRAFT_ACP_TOOLS      overrides the tool allowlist
//   FASHIONCRAFT_ACP_EXTRA_EXTENSIONS  path.delimiter-separated `-e` paths, each optionally `|prompt.md`
//   FASHIONCRAFT_ACP_READ_ROOTS passed to the bridge for read_text (path.delimiter-separated)
//   FASHIONCRAFT_ACP_MODEL / _THINKING  defaults; remembered choices win
//   FASHIONCRAFT_ACP_LOG=1      trace on stderr (the log file is always written, redacted)
// Node 22 or newer, no dependency.
import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { diagnostic, promptUntilSettled, records, Requests, turnOutcome } from "./pi-rpc.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PKG = path.resolve(HERE, "..");
const BRIDGE = path.join(HERE, "fashioncraft-acp-bridge.ts");
const INSTRUCTIONS_MD = path.join(HERE, "INSTRUCTIONS.md");
const VERSION = JSON.parse(fs.readFileSync(path.join(PKG, "package.json"), "utf8")).version;

const APP = "fashioncraft";
const DEFAULT_TOOLS = "read_text,view_image,pdf_to_images,mcp__fashioncraft__*";
const THINKING_LEVELS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const DIGEST = (text) => createHash("sha256").update(text).digest("hex");

// --------------------------------------------------------------------------- where things live
/** Base of everything this adapter writes: sessions, index, preferences, log and work/. */
const DIR = path.resolve(process.env.FASHIONCRAFT_ACP_DIR || path.join(os.homedir(), ".fashioncraft", "pi-agent"));
const SESSIONS = path.join(DIR, "sessions");
const WORK = path.join(DIR, "work");
const INDEX = path.join(DIR, "acp-sessions.json");
const PREFERENCES = path.join(DIR, "preferences.json");
const LOGFILE = path.join(DIR, "acp.log");
const ALIASES = path.join(DIR, "mesh", "mesh-aliases.json");

const rawProfile = (process.env.FASHIONCRAFT_ACP_PROFILE || "fashioncraft").trim().toLowerCase();
const PROFILE = ["fashioncraft", "user", "full"].includes(rawProfile) ? rawProfile : "fashioncraft";
const TOOLS = (process.env.FASHIONCRAFT_ACP_TOOLS || "").trim();
const EXTRA_EXTENSIONS = (process.env.FASHIONCRAFT_ACP_EXTRA_EXTENSIONS || "").split(path.delimiter).map((s) => s.trim()).filter(Boolean);
const READ_ROOTS_ENV = (process.env.FASHIONCRAFT_ACP_READ_ROOTS || "").trim();
const DEFAULT_MODEL = (process.env.FASHIONCRAFT_ACP_MODEL || "").trim();
const DEFAULT_THINKING = (process.env.FASHIONCRAFT_ACP_THINKING || "").trim();
const TRACE = !!process.env.FASHIONCRAFT_ACP_LOG;

fs.mkdirSync(SESSIONS, { recursive: true });
fs.mkdirSync(WORK, { recursive: true });

// --------------------------------------------------------------------------- logging (redacted)
/** A line of the log with its secrets masked: bearer tokens, and the values of fields whose
 * name says token, secret, password, key or authorization. */
function redact(text) {
  return String(text)
    .replace(/Bearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, "Bearer …")
    .replace(/("([^"]*(?:token|secret|password|passwd|api[_-]?key|authorization)[^"]*)"\s*:\s*")([^"]{3,})(")/gi, "$1…$4")
    .replace(/\b((?:[A-Z_]*(?:TOKEN|SECRET|PASSWORD|API_KEY))\s*[=:]\s*)\S+/g, "$1…");
}
const log = (...a) => {
  const line = `[${new Date().toISOString()}] ${a.map((x) => redact(x)).join(" ")}`;
  if (TRACE) process.stderr.write("[fashioncraft-acp] " + line + "\n");
  try { fs.appendFileSync(LOGFILE, line + "\n"); } catch { /* no log */ }
};

/** A one-line, bounded piece of text: shown in cards and summaries; never splits an emoji. */
function short(value, n = 160) {
  const text = typeof value === "string" ? value : JSON.stringify(value) ?? "";
  return text.length > n ? text.slice(0, n - 1).replace(/[\uD800-\uDBFF]$/, "") + "…" : text;
}

// --------------------------------------------------------------------------- preferences (model, thinking)
function preferencesRead() {
  try {
    const all = JSON.parse(fs.readFileSync(PREFERENCES, "utf8"));
    return all && typeof all === "object" && !Array.isArray(all) ? all : {};
  } catch { return {}; }
}
function preference(key, fallback) {
  const chosen = preferencesRead()[APP]?.[key];
  return chosen === undefined || chosen === null || chosen === "" ? fallback : chosen;
}
function preferenceRemember(key, value) {
  const all = preferencesRead();
  all[APP] = { ...(all[APP] || {}), [key]: value };
  try {
    fs.mkdirSync(DIR, { recursive: true });
    const temp = `${PREFERENCES}.${process.pid}.tmp`;
    fs.writeFileSync(temp, JSON.stringify(all, null, 1), { mode: 0o600 });
    fs.renameSync(temp, PREFERENCES);
  } catch (e) { log("preferences write failed", e.message); }
}

// --------------------------------------------------------------------------- session index (resume, history)
function locked(file, fn) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const lock = `${file}.lock`;
  let fd;
  for (let i = 0; i < 100 && fd === undefined; i++) {
    try { fd = fs.openSync(lock, "wx"); } catch {
      // A lock older than 10 s was left by an adapter that died: break it.
      try { if (Date.now() - fs.statSync(lock).mtimeMs > 10_000) { fs.unlinkSync(lock); continue; } } catch { /* gone */ }
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 40);
    }
  }
  if (fd === undefined) throw new Error(`Busy: ${path.basename(file)}`);
  try { fs.closeSync(fd); return fn(); }
  finally { try { fs.unlinkSync(lock); } catch { /* gone */ } }
}
function indexRead() {
  try {
    const index = JSON.parse(fs.readFileSync(INDEX, "utf8"));
    if (!index || typeof index !== "object" || Array.isArray(index)) throw new Error("invalid session index");
    return index;
  } catch (e) {
    if (e.code === "ENOENT") return {};
    throw e; // never replace an unreadable index with a single entry
  }
}
/** The real Pi session file when it is a regular file inside SESSIONS; null otherwise. */
function sessionFile(file) {
  try {
    if (typeof file !== "string" || !file.endsWith(".jsonl") || fs.lstatSync(file).isSymbolicLink()) return null;
    const real = fs.realpathSync(file);
    return path.dirname(real) === fs.realpathSync(SESSIONS) && fs.statSync(real).isFile() ? real : null;
  } catch { return null; }
}
function appOf(entry) { return entry?.app || ""; }
/** Note the session `id` runs in `s`, for when the app asks for it again; `title`: the first line
 * of the message that began it, for the panel's list of past conversations. */
function remember(id, s, title) {
  const file = sessionFile(s.state?.sessionFile), pi = s.state?.sessionId;
  if (!file) return;
  try {
    locked(INDEX, () => {
      const index = indexRead();
      // A load by Pi id must not add a duplicate conversation to the panel.
      const key = Object.keys(index).find((k) => index[k]?.file && appOf(index[k]) === APP && sessionFile(index[k].file) === file) || id;
      const previous = index[key] || {};
      if (previous.file && appOf(previous) !== APP) throw new Error("session belongs to another app");
      index[key] = {
        ...previous, pi, file, cwd: s.cwd, app: APP, last: new Date().toISOString(),
        // The project the conversation belongs to, as the app names it (its file): what `history`
        // filters by, so a project reopens on its own conversations.
        ...(s.project || previous.project ? { project: s.project || previous.project } : {}),
        ...(title && !previous.title ? { title } : {}),
      };
      const temp = `${INDEX}.${process.pid}.tmp`;
      fs.writeFileSync(temp, JSON.stringify(index, null, 1), { mode: 0o600 });
      fs.renameSync(temp, INDEX);
    });
  } catch (e) { log("index write failed", e.message); }
}
/** The title a conversation gets from its first message: its first line, short. */
function titleOf(prompt) {
  for (const block of prompt || []) {
    if (block?.type === "text") {
      const line = String(block.text || "").split("\n").find((l) => l.trim());
      if (line) return Array.from(line.trim()).slice(0, 80).join("");
    }
  }
  return "";
}
/** Past conversations of this app, newest first: what the panel lists to resume one. */
function history(params = {}) {
  const cwd = typeof params.cwd === "string" ? params.cwd : "";
  const project = typeof params.project === "string" ? params.project : "";
  const index = indexRead();
  const rows = new Map();
  for (const [sessionId, e] of Object.entries(index)) {
    if (!e?.file || appOf(e) !== APP || (cwd && e.cwd !== cwd)) continue;
    // With a project: only its conversations (an entry without one belongs to none).
    if (project && e.project !== project) continue;
    const file = sessionFile(e.file);
    if (file && !rows.has(file)) rows.set(file, { sessionId, title: e.title || "", file, cwd: e.cwd || "", last: e.last || "", pi: e.pi || null, project: e.project || "" });
  }
  return [...rows.values()].sort((a, b) => String(b.last).localeCompare(String(a.last)))
    .slice(0, Math.max(0, Math.min(Number(params.limit) || 50, 500)));
}
/** The session file for `id`: one this adapter ran (by its ACP id) or one Pi wrote (by its Pi id). */
function locate(id) {
  if (!/^[\w-]{1,128}$/.test(id)) return null;
  const index = indexRead();
  const known = Object.hasOwn(index, id) ? index[id] : Object.values(index).find((e) => e?.pi === id);
  if (known) {
    const file = sessionFile(known.file);
    return file && appOf(known) === APP ? { ...known, file } : null;
  }
  return null;
}

// --------------------------------------------------------------------------- replay (session/load)
/** The person's text in a replayed message: without the note FashionCraft appends to it. */
function requestText(text) {
  let t = String(text || "");
  t = t.replace(/\n\n\(FashionCraft: [\s\S]*\)$/, "");
  return t.trim();
}
/** Sessions are append-only trees. Keep just the parent links, not a second copy of all
 * messages and images. For a fork, ask Pi which leaf it actually resumed. */
async function activeBranch(s, file) {
  const parents = new Map();
  let last = null, branched = false;
  for await (const rec of records(fs.createReadStream(file))) {
    if (rec.type === "session" || !rec.id || !("parentId" in rec)) continue;
    if (parents.has(rec.id)) throw new Error("duplicate Pi entry id");
    if (rec.parentId !== last) branched = true;
    parents.set(rec.id, rec.parentId);
    last = rec.id;
  }
  if (!branched) return null; // linear or legacy file
  // A cursor at the last entry avoids transferring the whole transcript over RPC.
  const reply = await s.rpc("get_entries", { since: last });
  if (!reply.success || !reply.data || !("leafId" in reply.data)) throw new Error("Pi did not confirm the active branch");
  const ids = new Set();
  for (let id = reply.data.leafId; id !== null; id = parents.get(id)) {
    if (!parents.has(id) || ids.has(id)) throw new Error("inconsistent Pi session branch");
    ids.add(id);
  }
  return ids;
}
/** An interrupted call cannot stay in progress indefinitely. It is the report that failed: the
 * tool may have made changes before its response was lost. */
function missingResult(sessionId, toolCallId) {
  const text = "No Pi tool result was recorded; the outcome is unknown. Check the current state before retrying.";
  update(sessionId, { sessionUpdate: "tool_call_update", toolCallId, status: "failed",
    content: [{ type: "content", content: { type: "text", text } }] });
}
/** Replay only the active branch. Thoughts and abandoned tool calls stay out; old calls are
 * shown, never executed. */
async function replay(s, file) {
  const branch = await activeBranch(s, file);
  const pending = new Set();
  let n = 0;
  for await (const rec of records(fs.createReadStream(file))) {
    if (branch && !branch.has(rec.id)) continue;
    if (rec.type !== "message" || !rec.message) {
      // A message from another agent, as it came then.
      if (rec.type === "custom_message" && rec.display !== false) peerUpdates(s.id, rec.content, rec.customType);
      continue;
    }
    const m = rec.message;
    const blocks = Array.isArray(m.content) ? m.content : [];
    if (m.role === "user") {
      for (const b of (blocks.length ? blocks : [{ type: "text", text: m.content }])) {
        if (b?.type !== "text") continue;
        const t = requestText(b.text);
        if (t) { update(s.id, { sessionUpdate: "user_message_chunk", content: { type: "text", text: t } }); n++; }
      }
    } else if (m.role === "assistant") {
      for (const b of blocks) {
        if (b.type === "text" && b.text) {
          update(s.id, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: b.text } });
          n++;
        } else if (b.type === "toolCall" && b.id) {
          pending.add(b.id);
          cardToolStart(s.id, b.id, b.name, b.arguments);
          n += 2;
        }
      }
    } else if (m.role === "toolResult" && m.toolCallId) {
      pending.delete(m.toolCallId);
      const { failed, text } = resultOf(blocks, !!m.isError);
      cardToolEnd(s.id, m.toolCallId, text, failed);
      n++;
    }
  }
  for (const id of pending) missingResult(s.id, id);
  return n + pending.size;
}

// --------------------------------------------------------------------------- names on the mesh
// The alias this session holds on the lab's mesh, claimed only when MESH_ALIAS / MESH_ROOMS are
// set by the launcher (inert without a mesh extension). Kept under DIR, never under ~/.pi.
const running = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
function withAliases(fn) {
  return locked(ALIASES, () => {
    let reg = {};
    try { reg = JSON.parse(fs.readFileSync(ALIASES, "utf8")) || {}; } catch { /* none */ }
    for (const [name, pid] of Object.entries(reg)) if (!Number.isInteger(pid) || !running(pid)) delete reg[name];
    const out = fn(reg);
    try { fs.writeFileSync(ALIASES, JSON.stringify(reg)); } catch { /* best effort */ }
    return out;
  });
}
function claimAlias(base) {
  return withAliases((reg) => {
    let name = base;
    for (let n = 2; reg[name]; n++) name = `${base}-${n}`;
    reg[name] = process.pid;
    return name;
  });
}
function releaseAlias(name) {
  if (!name) return;
  withAliases((reg) => { if (reg[name] === process.pid) delete reg[name]; });
}

// --------------------------------------------------------------------------- messages from other agents
/** The messages in what Pi Mesh hands the agent: "[mesh batch — 2 messages]\n1) [mesh] @name 17:35 text…\n2) [mesh] …",
 * or one "[mesh] @name 17:40 text…"; anything else is one message from `customType`. */
function peerMessages(content, customType) {
  const text = String(content || "");
  const marker = /(?:^|\n)[ \t]*(?:\d+\)[ \t]*)?\[mesh\][ \t]+([^\s]+)[ \t]+(\d{1,2}:\d{2}(?::\d{2})?)[ \t]*/g;
  const found = [];
  for (let m; (m = marker.exec(text));) found.push({ head: m.index, at: m.index + m[0].length, from: m[1] });
  if (!found.length) return text.trim() ? [{ from: customType || "message", text: text.trim() }] : [];
  return found
    .map((f, i) => ({ from: f.from, text: text.slice(f.at, i + 1 < found.length ? found[i + 1].head : text.length).trim() }))
    .filter((p) => p.text);
}
function peerUpdates(sessionId, content, customType) {
  for (const { from, text } of peerMessages(content, customType)) {
    update(sessionId, { sessionUpdate: "peer_message", peer: { id: from.replace(/^@/, ""), name: from }, content: { type: "text", text } });
  }
}

// --------------------------------------------------------------------------- login wording
// Whether a failed turn is the provider's login (an expired or reused token, a key refused) rather
// than the model's own mistake.
function isLoginFailure(text) {
  return /oauth|authoriz|unauthoris|authenticat|\bauth\b|refresh token|sign(ing)? in again|api key|\b40[13]\b|invalid_request_error/i.test(String(text ?? ""));
}
// A provider's login failure said so the host does not take it for the agent's own sign-in
// request (the app shows it as a problem with the model's name, not a sign-in card).
function loginWords(text) {
  const words = { oauth: "login", authorization: "login", authenticate: "login", authentication: "login", authenticated: "logged in", auth: "login" };
  return String(text ?? "").replace(/oauth|authorization|authenticate|authentication|authenticated|auth/ig, (m) => words[m.toLowerCase()]);
}

// --------------------------------------------------------------------------- model helpers
/** "provider/model" (the app's form) → [provider, id]; a bare id → [undefined, id]. */
function parseModel(text) {
  const value = String(text ?? "").trim();
  if (!value) return [undefined, ""];
  const at = value.indexOf("/");
  return at < 0 ? [undefined, value] : [value.slice(0, at), value.slice(at + 1)];
}
function splitModel(text) {
  const [provider, id] = parseModel(text);
  return [provider || "unknown", id];
}
function modelLabel(m) {
  if (!m || !m.provider || !m.id || m.provider === "unknown" || m.id === "unknown") return null;
  return `${m.provider}/${m.id}`;
}

// --------------------------------------------------------------------------- the ACP contract shapes
/** What the host shows about this agent: its Pi session, its model, its place on the mesh. */
function piMeta(s) {
  const rooms = [...(s.meshRooms || []), ...(process.env.MESH_ROOMS || "").split(",").map((x) => x.trim()).filter(Boolean)]
    .filter((v, i, a) => v && a.indexOf(v) === i);
  const meta = {
    sessionId: s.state?.sessionId || null,
    sessionFile: s.state?.sessionFile || null,
    model: modelLabel(s.state?.model),
    thinking: s.state?.thinkingLevel || null,
  };
  if (s.meshAlias) meta.meshAlias = s.meshAlias;
  if (rooms.length) meta.meshRooms = rooms;
  return meta;
}
function configOptions(s) {
  const current = modelLabel(s.state?.model) || "";
  const models = s.models?.length ? s.models : (modelLabel(s.state?.model) ? [s.state.model] : []);
  return [
    { type: "select", id: "model", name: "Model", category: "model", currentValue: current,
      options: models.map((m) => ({ value: modelLabel(m), name: `${m.provider} — ${m.name && m.name !== m.id ? `${m.name} (${m.id})` : m.id}${m.input?.includes("image") ? " · vision" : ""}` })) },
    { type: "select", id: "thinkingLevel", name: "Reasoning", category: "thought_level",
      currentValue: s.state?.thinkingLevel || "", options: (s.levels || THINKING_LEVELS).map((v) => ({ value: v, name: v })) },
  ];
}
const toolKind = (name) => (name === "read_text" ? "read" : "other");
/** rawInput is the arguments object (≤ 32 KB, else omitted). */
const boundedInput = (args) => (args && Buffer.byteLength(JSON.stringify(args)) <= 32_000 ? args : undefined);
function toolSummary(name, args) {
  const has = args && typeof args === "object" && Object.keys(args).length > 0;
  return has ? `${name} ${short(args, 140)}` : name;
}
function cardToolStart(sessionId, toolCallId, name, args) {
  const rawInput = boundedInput(args);
  update(sessionId, {
    sessionUpdate: "tool_call", toolCallId, title: name, kind: toolKind(name), status: "pending", content: [],
    ...(rawInput !== undefined ? { rawInput } : {}),
    _meta: { tool: { name }, title: toolSummary(name, args) },
  });
  update(sessionId, { sessionUpdate: "tool_call_update", toolCallId, status: "in_progress" });
}
function cardToolEnd(sessionId, toolCallId, text, failed) {
  update(sessionId, {
    sessionUpdate: "tool_call_update", toolCallId, status: failed ? "failed" : "completed",
    content: [{ type: "content", content: { type: "text", text: short(text || (failed ? "error" : "ok"), 2000) } }],
  });
}
/** A card with no tool behind it (the loop breaker): the app shows it as a notice. */
function cardNotice(sessionId, id, text) {
  update(sessionId, { sessionUpdate: "tool_call", toolCallId: id, title: text, kind: "other", status: "completed", content: [], _meta: { notice: true } });
  update(sessionId, { sessionUpdate: "tool_call_update", toolCallId: id, status: "completed",
    content: [{ type: "content", content: { type: "text", text } }] });
}
/** The text of a tool result, with [image] where the result carries pictures. */
function resultOf(blocks, isError) {
  const parts = (blocks || []).filter((c) => c?.type === "text").map((c) => c.text);
  if ((blocks || []).some((c) => c?.type === "image")) parts.push("[image]");
  const failed = !!isError;
  return { failed, text: parts.join("\n") || (failed ? "error" : "ok") };
}

// --------------------------------------------------------------------------- one Pi session
class PiSession {
  constructor(sessionId, { cwd, servers, systemNote, model, thinking, project = "" }) {
    this.id = sessionId;
    this.cwd = cwd;
    this.project = project;
    this.listeners = [];
    this.calls = new Map(); // Pi supplies arguments at tool_execution_start, not necessarily at the end
    this.outcome = turnOutcome();
    this.state = null;
    this.models = [];
    this.levels = THINKING_LEVELS;
    this.intersections = 0;
    this.lastFailure = null;    // warn on the second consecutive identical failure
    this.sameFailures = 0;
    this.prompts = 0;           // prompts of FashionCraft's in flight: their own reply ends the message
    this.peerActive = false;    // only a turn begun by a peer needs a separate end on process exit
    this.shown = new Set();     // messages from other agents already shown
    this.textReader = PROFILE !== "full";
    this.meshAlias = null;
    this.meshRooms = [];
    this.exited = false;
    this.ready = this.start({ cwd, servers, systemNote, model, thinking });
  }

  async start({ cwd, servers, systemNote, model, thinking }) {
    fs.mkdirSync(SESSIONS, { recursive: true });
    try { fs.mkdirSync(cwd, { recursive: true }); } catch { /* the host gave a folder */ }
    const args = ["--mode", "rpc"];
    const [provider, modelId] = parseModel(model || "");
    if (modelId) {
      if (provider) args.push("--provider", provider);
      args.push("--model", modelId);
    }
    if (PROFILE === "full") {
      args.push("--no-context-files");
    } else {
      // --no-extensions alone disables Pi's built-in MCP support too (measured on 1.12.0: no
      // server started, `extension_error`); `-e builtin:mcp` keeps it and nothing else.
      args.push("--no-extensions", "-e", "builtin:mcp", "--no-skills", "--no-prompt-templates", "--no-context-files");
    }
    args.push("-e", BRIDGE);
    const prompts = [INSTRUCTIONS_MD];
    for (const entry of EXTRA_EXTENSIONS) {
      const [ext, promptFile] = entry.split("|").map((s) => (s || "").trim());
      if (ext) args.push("-e", path.resolve(ext));
      if (promptFile) prompts.push(path.resolve(promptFile));
    }
    const toolsArg = TOOLS || (PROFILE === "full" ? "" : DEFAULT_TOOLS);
    if (toolsArg) args.push("--tools", toolsArg);
    for (const p of prompts) args.push("--append-system-prompt", p);
    if (systemNote) args.push("--append-system-prompt", systemNote);
    args.push("--session-dir", SESSIONS, "--name", "FashionCraft");
    if (thinking && THINKING_LEVELS.includes(thinking)) args.push("--thinking", thinking);

    // The child's environment: every PI_* removed except PI_OFFLINE (PI_CODING_AGENT_DIR is set
    // only for the isolated profile), every FASHIONCRAFT_* removed except FASHIONCRAFT_ACP_*.
    const env = {};
    for (const [k, v] of Object.entries(process.env)) {
      if (k.startsWith("PI_") && k !== "PI_OFFLINE") continue;
      // FASHIONCRAFT_DATA_DIR stays: `fashioncraft-cli mcp`, started by Pi, finds the window's
      // connection file through it, as the window does (an isolated session folder in tests).
      if (k.startsWith("FASHIONCRAFT_") && !k.startsWith("FASHIONCRAFT_ACP_") && k !== "FASHIONCRAFT_DATA_DIR") continue;
      env[k] = v;
    }
    if (PROFILE === "fashioncraft") env.PI_CODING_AGENT_DIR = DIR;
    env.FASHIONCRAFT_ACP_DIR = DIR;
    env.FASHIONCRAFT_ACP_PROFILE = PROFILE;
    env.FASHIONCRAFT_ACP_MCP_SERVERS = JSON.stringify(servers || []);
    env.FASHIONCRAFT_ACP_WORKDIR = cwd;
    env.FASHIONCRAFT_ACP_SESSIONS_DIR = SESSIONS;
    if (READ_ROOTS_ENV) env.FASHIONCRAFT_ACP_READ_ROOTS = READ_ROOTS_ENV;
    if (process.env.MESH_ALIAS || process.env.MESH_ROOMS) {
      env.MESH_STATE_DIR = path.join(DIR, "mesh");
      env.MESH_ALIAS = claimAlias(process.env.MESH_ALIAS || "fashioncraft");
      this.meshAlias = env.MESH_ALIAS;
      this.meshRooms = (process.env.MESH_ROOMS || "").split(",").map((x) => x.trim()).filter(Boolean);
    }
    log("spawn pi", PROFILE, "prompts", prompts.length);
    this.proc = spawn("pi", args, { cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    children.add(this);
    this.requests = new Requests(this.proc.stdin);
    this.proc.stderr.on("data", (d) => { if (TRACE) log("[pi stderr]", String(d).slice(0, 600)); });
    const finish = (error) => {
      if (this.exited) return;
      this.exited = true;
      children.delete(this);
      this.requests.close(error);
      this.emit({ type: "pi_exit", error });
      try { releaseAlias(this.meshAlias); } catch (e) { log("alias release", e.message); }
    };
    this.proc.once("error", (e) => finish(e.message));
    this.proc.once("close", (code, signal) => finish(`Pi exited (${signal || code})`));
    this.readReplies().catch((e) => { finish(e.message); this.stop(); });
    const state = await this.rpc("get_state");
    if (!state.success || !state.data) throw new Error(diagnostic(state.error, "Pi did not return its state"));
    this.state = state.data;
    // Everything Pi does reaches the app as it happens.
    this.onEvent((ev) => this.forward(ev));
    await this.refreshCapabilities();
    // A model the person picked for this app (remembered) is put back when this Pi has it.
    const chosenModel = preference("model", null);
    if (chosenModel) {
      const [p, m] = parseModel(String(chosenModel));
      if (m && chosenModel !== modelLabel(this.state.model || {}) && (!this.models.length || this.models.some((x) => x.provider === p && x.id === m))) {
        const switched = await this.rpc("set_model", { provider: p, modelId: m });
        if (switched.success) { await this.refreshCapabilities(); }
        else log("model preference refused", diagnostic(switched.error, "unknown reason"));
      }
    }
    const chosenThinking = preference("thinking", null);
    if (chosenThinking && (this.levels || []).includes(chosenThinking) && chosenThinking !== this.state?.thinkingLevel) {
      const r = await this.rpc("set_thinking_level", { level: chosenThinking });
      if (r.success) { this.state = (await this.rpc("get_state").catch(() => ({}))).data || this.state; }
      else log("thinking preference refused", diagnostic(r.error, "unknown reason"));
    }
    return this.state;
  }

  /** Models (the current provider's first, then alphabetical) and the thinking levels of the model. */
  async refreshCapabilities() {
    const models = (await this.rpc("get_available_models").catch(() => ({}))).data || {};
    const all = Array.isArray(models.models) ? models.models : [];
    const provider = this.state?.model?.provider;
    const rank = (p) => (p === provider ? 0 : 1);
    this.models = [...all].sort((a, b) => rank(a.provider) - rank(b.provider) || String(a.provider).localeCompare(String(b.provider)) || String(a.name || a.id).localeCompare(String(b.name || b.id)));
    const levels = ((await this.rpc("get_available_thinking_levels").catch(() => ({}))).data || {}).levels;
    if (Array.isArray(levels) && levels.length) this.levels = levels;
  }

  async readReplies() {
    for await (const rec of records(this.proc.stdout)) {
      if (rec.type === "response") {
        if (!this.requests.receive(rec)) log("unmatched response", rec.command);
      } else this.emit(rec);
    }
  }

  rpc(type, params = {}) { return this.requests.send(type, params); }
  onEvent(fn) { this.listeners.push(fn); return () => { this.listeners = this.listeners.filter((x) => x !== fn); }; }
  emit(ev) { for (const fn of [...this.listeners]) fn(ev); }

  /** What the agent says and does, to the app as it happens. */
  forward(ev) {
    const outcome = this.outcome(ev);
    switch (ev.type) {
      case "message_update": {
        const e = ev.assistantMessageEvent || {};
        if (e.type === "text_delta" && e.delta) update(this.id, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: e.delta } });
        else if (e.type === "thinking_delta" && e.delta) update(this.id, { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: e.delta } });
        break;
      }
      case "tool_execution_start": {
        this.calls.set(ev.toolCallId, DIGEST(JSON.stringify(ev.args ?? {})));
        cardToolStart(this.id, ev.toolCallId, ev.toolName, ev.args);
        break;
      }
      case "tool_execution_end": {
        const { failed, text } = resultOf(ev.result?.content || [], ev.isError || ev.result?.isError);
        cardToolEnd(this.id, ev.toolCallId, text, failed);
        if (failed) this.noteFailure(ev, text);
        else this.sameFailures = 0;
        this.calls.delete(ev.toolCallId);
        break;
      }
      // A message from another agent (Pi Mesh, the board): shown as it comes (inert without a mesh extension).
      case "message_start":
        if (ev.message && (ev.message.role === "custom" || ev.message.role === "custom_message")) this.peerMessage(ev.message);
        break;
      // A turn the agent started on its own is over; a turn the app prompted ends with the reply to that prompt.
      case "pi_exit":
      case "agent_settled":
        for (const id of this.calls.keys()) missingResult(this.id, id);
        this.calls.clear();
        this.intersections = 0;
        this.sameFailures = 0;
        this.outcome = turnOutcome();
        if (this.prompts === 0 && (ev.type === "agent_settled" || this.peerActive)) {
          if (outcome.error) update(this.id, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: `Pi: ${redact(outcome.error)}` } });
          update(this.id, { sessionUpdate: "turn_ended", stopReason: outcome.stopReason });
        }
        this.peerActive = false;
        break;
    }
  }

  /** Compare full inputs, not the truncated card title. Warn once per consecutive sequence. */
  noteFailure(ev, text) {
    // Changing the point or mirroring the edit changes both the arguments and the face IDs.
    // Count this family across intervening reads, once per turn, not as identical retries.
    if (ev.toolName?.startsWith("mcp__fashioncraft__") && /OGC initial intersection/i.test(text)) {
      this.sameFailures = 0;
      if (++this.intersections === 2) {
        const said = "Repeated OGC initial intersections. Stop pin/grab retries. Inspect placement and report the blocked change; ask before resetting or removing pins.";
        this.rpc("steer", { message: said });
        cardNotice(this.id, `loop-ogc-${Date.now().toString(36)}`, said);
      }
      return;
    }
    const args = this.calls.get(ev.toolCallId) || DIGEST(JSON.stringify(ev.args ?? {}));
    const key = `${ev.toolName} ${args} ${DIGEST(text)}`;
    if (key === this.lastFailure) this.sameFailures += 1;
    else { this.lastFailure = key; this.sameFailures = 1; }
    if (this.sameFailures !== 2) return;
    log("loop breaker", ev.toolName);
    const said = `The same ${ev.toolName} call failed twice. Do not repeat it. Change approach or ask the person.`;
    this.rpc("steer", { message: said });
    cardNotice(this.id, `loop-${Date.now().toString(36)}`, said);
  }

  peerMessage(m) {
    if (m.display === false) return;
    for (const { from, text } of peerMessages(m.content, m.customType)) {
      const key = `${from}\n${text}`;
      if (this.shown.has(key)) continue;
      this.shown.add(key);
      if (this.prompts === 0) this.peerActive = true;
      if (this.shown.size > 200) this.shown.delete(this.shown.values().next().value);
      update(this.id, { sessionUpdate: "peer_message", peer: { id: from.replace(/^@/, ""), name: from }, content: { type: "text", text } });
    }
  }

  stop() {
    try { this.proc?.stdin.end(); } catch { /* already closed */ }
    const p = this.proc;
    setTimeout(() => { try { if (!this.exited) p?.kill("SIGTERM"); } catch { /* gone */ } }, 500).unref();
  }
}

// --------------------------------------------------------------------------- ACP glue
const out = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const reply = (id, result) => out({ jsonrpc: "2.0", id, result });
const fail = (id, code, message) => out({ jsonrpc: "2.0", id, error: { code, message: redact(message) } });
const update = (sessionId, update) => out({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update } });

const sessions = new Map();
const children = new Set();
const loading = new Set();

/** One system-prompt content block: a string, or an object carrying `text` (a bare block
 * `{type: "text", text: "…"}` included). */
function blockText(block) {
  if (typeof block === "string") return block;
  if (block && typeof block === "object") return typeof block.text === "string" ? block.text : "";
  return "";
}
/** The host's system prompt: `session/new.systemPrompt` (a string, the standard `{mode, content}`
 * with content blocks, or one bare content block) plus `_meta.systemPrompt.append`; appended last,
 * after INSTRUCTIONS.md. */
function systemPromptOf(params) {
  const sp = params.systemPrompt;
  let note = "";
  if (typeof sp === "string") note = sp;
  else if (Array.isArray(sp?.content)) note = sp.content.map(blockText).join("\n");
  else if (Array.isArray(sp)) note = sp.map(blockText).join("\n");
  else if (sp && typeof sp === "object" && typeof sp.text === "string") note = blockText(sp);
  const extra = typeof params._meta?.systemPrompt?.append === "string" ? params._meta.systemPrompt.append : "";
  if (extra) note = note ? `${note}\n${extra}` : extra;
  return note.trim();
}

// Both ACP entry points must apply the same MCP, isolation and prompt policy.
function createSession(sessionId, params) {
  const askedCwd = typeof params.cwd === "string" && params.cwd.trim() ? path.resolve(params.cwd) : "";
  let cwd = WORK;
  if (askedCwd) {
    try { fs.mkdirSync(askedCwd, { recursive: true }); } catch { /* keep WORK below */ }
    if (fs.existsSync(askedCwd)) cwd = askedCwd;
  }
  const envOf = (e) => (Array.isArray(e) ? Object.fromEntries(e.map((x) => [x.name, x.value])) : (e && typeof e === "object" ? e : {}));
  const servers = (params.mcpServers || []).map((m) => (typeof m.url === "string"
    ? { name: m.name || APP, url: m.url, headers: envOf(m.headers) }
    : { name: m.name || APP, command: m.command, args: m.args || [], env: envOf(m.env) }));
  const systemNote = systemPromptOf(params);
  const model = preference("model", DEFAULT_MODEL) || "";
  const thinking = preference("thinking", DEFAULT_THINKING) || "";
  // The project the conversation belongs to, told by the app in `_meta.project` (its file).
  const project = typeof params._meta?.project === "string" ? params._meta.project.slice(0, 1024) : "";
  return new PiSession(sessionId, { cwd, servers, systemNote, model, thinking, project });
}

function promptToPi(prompt) {
  let text = "";
  const images = [];
  for (const block of prompt || []) {
    if (block.type === "text") text += (text ? "\n" : "") + (block.text || "");
    else if (block.type === "image" && block.data) images.push({ type: "image", data: block.data, mimeType: block.mimeType || "image/png" });
  }
  return { text, images };
}

async function runPrompt(s, prompt) {
  const { text, images } = promptToPi(prompt);
  const message = text || "(see the attached images)";
  const pictures = images.length ? { images } : {};
  // If a peer already started a turn, steer it. When idle Pi starts a normal turn.
  return promptUntilSettled(s, { message, ...pictures, streamingBehavior: "steer" });
}

async function onRequest(msg) {
  const { id, method, params = {} } = msg;
  log("request", method);
  switch (method) {
    case "initialize":
      return reply(id, {
        protocolVersion: 1,
        agentInfo: { name: "fashioncraft-pi", title: "Pi (fashioncraft)", version: VERSION },
        agentCapabilities: {
          loadSession: true,   // session/load: a conversation again, in the panel and in Pi's memory
          promptCapabilities: { image: true, embeddedContext: false },
          mcpCapabilities: { http: false, sse: false },
          sessionCapabilities: { systemPrompt: {} },
        },
        authMethods: [],
      });
    case "session/new": {
      const sessionId = randomUUID();
      const s = createSession(sessionId, params);
      try { await s.ready; } catch (e) {
        log("Pi did not start:", e.message);
        s.stop();
        return fail(id, -32603, `Pi did not start: ${e.message}`);
      }
      sessions.set(sessionId, s);
      remember(sessionId, s);
      return reply(id, { sessionId, configOptions: configOptions(s), _meta: { pi: piMeta(s) } });
    }
    case "session/load": {
      const wanted = String(params.sessionId || "");
      if (!wanted) return fail(id, -32602, "session/load: sessionId required");
      const found = locate(wanted);
      if (!found) return fail(id, -32602, `no session ${wanted} for ${APP}`);
      if (loading.has(found.file) || [...children].some((s) => s.id === wanted || sessionFile(s.state?.sessionFile) === found.file)) {
        return fail(id, -32602, "session already active");
      }
      const s = createSession(wanted, params);
      loading.add(found.file);
      try {
        await s.ready;
        const switched = await s.rpc("switch_session", { sessionPath: found.file });
        if (!switched.success || switched.data?.cancelled) throw new Error(diagnostic(switched.error, "switch refused"));
        const state = await s.rpc("get_state");
        if (!state.success || sessionFile(state.data?.sessionFile) !== found.file || (found.pi && state.data?.sessionId !== found.pi)) {
          throw new Error("Pi did not confirm the requested session");
        }
        s.state = state.data;
        await s.refreshCapabilities();
        log("session/load replayed", await replay(s, found.file), "updates");
      } catch (e) {
        s.stop();
        return fail(id, -32603, `Pi could not resume ${path.basename(found.file)}: ${e.message}`);
      } finally { loading.delete(found.file); }
      sessions.set(wanted, s);
      remember(wanted, s);
      return reply(id, { sessionId: wanted, configOptions: configOptions(s), _meta: { pi: piMeta(s) } });
    }
    case "history":
      // The panel's list of past conversations (an extension of ACP this adapter serves).
      return reply(id, { sessions: history(params) });
    case "session/set_config_option": {
      const s = sessions.get(params.sessionId);
      if (!s) return fail(id, -32602, "unknown session");
      if (params.configId === "thinkingLevel") {
        const levels = s.levels?.length ? s.levels : THINKING_LEVELS;
        if (!levels.includes(params.value)) return fail(id, -32602, `unsupported reasoning level "${params.value}" for this model: ${levels.join(", ")}`);
        const r = await s.rpc("set_thinking_level", { level: params.value });
        if (!r.success) return fail(id, -32602, loginWords(diagnostic(r.error, "setting refused")));
        preferenceRemember("thinking", params.value);
      } else if (params.configId === "model") {
        const before = s.state?.model ? [s.state.model.provider, s.state.model.id] : null;
        const [provider, modelId] = splitModel(String(params.value));
        if (!modelId) return fail(id, -32602, `unknown model "${params.value}"`);
        const r = await s.rpc("set_model", { provider, modelId });
        if (!r.success) {
          // A provider that is not signed in on this machine refuses its model. Go back to the
          // model that worked, and say it without the word a host reads as "sign in to the agent".
          const back = s.lastGood ? [s.lastGood.provider, s.lastGood.id] : before;
          let gone = { success: false };
          if (back) {
            gone = await s.rpc("set_model", { provider: back[0], modelId: back[1] }).catch(() => ({ success: false }));
            if (gone.success) {
              s.state = (await s.rpc("get_state").catch(() => ({}))).data || s.state;
              preferenceRemember("model", `${back[0]}/${back[1]}`);
            }
          }
          return fail(id, -32602, `the model ${provider}/${modelId} was refused: ${loginWords(diagnostic(r.error, "setting refused"))}. `
            + `The agent stays on ${back ? back.join("/") : "its model"}${back && !gone.success ? " (it could not switch back)" : ""}: log in again with that provider, or pick another model`);
        }
        preferenceRemember("model", `${provider}/${modelId}`);
      } else return fail(id, -32602, `unknown config option ${params.configId}`);
      s.levels = ((await s.rpc("get_available_thinking_levels").catch(() => ({}))).data || {}).levels || s.levels;
      s.state = (await s.rpc("get_state").catch(() => ({}))).data || s.state;
      // The host shows the model and reasoning as they are now (Agent info).
      return reply(id, { configOptions: configOptions(s), _meta: { pi: piMeta(s) } });
    }
    case "session/prompt": {
      const s = sessions.get(params.sessionId);
      if (!s) return fail(id, -32602, "unknown session");
      const { text, images } = promptToPi(params.prompt);
      const message = text || "(see the attached images)";
      const pictures = images.length ? { images } : {};
      // Steer: a message to the running turn, answered at once; it never counts as a prompt and
      // never waits for agent_settled. Exempt from the "one prompt at a time" guard below.
      if (params._meta?.steer === true) {
        const r = await s.rpc("steer", { message, ...pictures });
        if (!r.success) return fail(id, -32603, loginWords(diagnostic(r.error, "steer refused")));
        remember(params.sessionId, s);
        return reply(id, { stopReason: "end_turn", _meta: { steered: true } });
      }
      if (s.prompts) return fail(id, -32602, "a prompt is already running for this session");
      const r = await runPrompt(s, params.prompt);
      if (!s.exited && r.stopReason !== "error") s.state = (await s.rpc("get_state")).data || s.state;
      remember(params.sessionId, s, titleOf(params.prompt));
      if (r.stopReason === "error") {
        if (isLoginFailure(r.error)) {
          // The model's provider is not logged in on this machine (a login that expired, a token
          // another process used): the agent goes back to the model that answered last, and the
          // next message can go. Said without the word a host reads as "sign in to the agent".
          const back = s.lastGood;
          let gone = { success: false };
          if (back) {
            gone = await s.rpc("set_model", { provider: back.provider, modelId: back.id }).catch(() => ({ success: false }));
            if (gone.success) {
              s.state = (await s.rpc("get_state").catch(() => ({}))).data || s.state;
              preferenceRemember("model", `${back.provider}/${back.id}`);
            }
          }
          return fail(id, -32603, `${short(loginWords(r.error), 220)}. That model's provider refused the login on this machine`
            + `${back ? (gone.success ? `: the agent is back on ${back.provider}/${back.id}` : ` (it could not switch back to ${back.provider}/${back.id})`) : ""}. Send the message again, or pick another model.`);
        }
        return fail(id, -32603, loginWords(r.error) || "the agent ended unexpectedly");
      }
      s.lastGood = s.state?.model && modelLabel(s.state.model) ? { provider: s.state.model.provider, id: s.state.model.id } : s.lastGood;
      return reply(id, { stopReason: r.stopReason });
    }
    default:
      return fail(id, -32601, `method not found: ${method}`);
  }
}

async function dispatch(msg) {
  if (msg.method === "session/cancel") {
    const s = sessions.get(msg.params?.sessionId);
    if (s) {
      // Pi resumes queued steering/follow-ups after abort. Send the two requests in order on the
      // same pipe, without delaying Stop on a missing acknowledgement.
      const [cleared, stopped] = await Promise.all([s.rpc("clear_queue"), s.rpc("abort")]);
      if ((!cleared.success || !stopped.success) && !s.exited) {
        const reason = diagnostic(stopped.error ?? cleared.error, "cancellation not confirmed");
        update(s.id, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: `Pi: ${redact(reason)}` } });
      }
    }
    return;
  }
  if (msg.id === undefined) return;                    // other notifications: ignored
  try { await onRequest(msg); } catch (e) { fail(msg.id, -32603, e.message); }
}

const shutdown = () => {
  for (const s of children) s.stop();
  if (children.size === 0) process.exit(0);
  const started = Date.now();
  const timer = setInterval(() => {
    if (children.size === 0 || Date.now() - started > 1500) { clearInterval(timer); process.exit(0); }
  }, 20);
  timer.unref?.();
};
process.on("SIGTERM", shutdown);
process.on("SIGINT", shutdown);
// Do not block cancellation or another session while one prompt is running.
try {
  for await (const msg of records(process.stdin)) void dispatch(msg);
} finally { shutdown(); }
