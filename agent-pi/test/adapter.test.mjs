// Drives the real ACP adapter with a deterministic scripted Pi (test/fake-pi.mjs) on a PATH shim:
// no credentials, no window, no network, nothing written outside the test's temp dir.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { records } from "../acp/pi-rpc.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ADAPTER = path.resolve(HERE, "../acp/fashioncraft-acp.mjs");
const FAKE_PI = path.resolve(HERE, "fake-pi.mjs");
const PKG = path.resolve(HERE, "..");

function listing(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const rel = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(rel + "/", ...listing(rel));
    else out.push(rel);
  }
  return out.sort();
}

function fixture(t, { profile = "fashioncraft", env = {} } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fashioncraft-acp-test-"));
  const dir = path.join(root, "agent");
  const work = path.join(root, "work");
  const bin = path.join(root, "bin");
  fs.mkdirSync(dir, { recursive: true });
  fs.mkdirSync(work, { recursive: true });
  fs.mkdirSync(bin, { recursive: true });
  // A `pi` shim on PATH runs the scripted Pi peer.
  const shim = path.join(bin, "pi");
  fs.writeFileSync(shim, `#!/bin/sh\nexec "${process.execPath}" "${FAKE_PI}" "$@"\n`, { mode: 0o700 });
  const record = path.join(root, "record");
  const readJson = (name) => JSON.parse(fs.readFileSync(path.join(root, name), "utf8"));
  const launch = (extra = {}) => spawn(process.execPath, [ADAPTER], {
    cwd: work,
    env: {
      HOME: root,
      PATH: `${bin}${path.delimiter}${path.dirname(process.execPath)}${path.delimiter}${process.env.PATH}`,
      FASHIONCRAFT_ACP_DIR: dir,
      FASHIONCRAFT_ACP_PROFILE: profile,
      PI_OFFLINE: "1",
      FAKE_PI_RECORD: record,
      ...env,
      ...extra,
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const updates = [];
  const stderr = [];
  const awaiting = new Map();
  let id = 0;
  const listen = async (proc) => {
    proc.stderr.on("data", (d) => stderr.push(String(d)));
    for await (const frame of records(proc.stdout)) {
      if (frame.method) updates.push(frame.params.update);
      else { awaiting.get(frame.id)?.(frame); awaiting.delete(frame.id); }
    }
    for (const resolve of awaiting.values()) resolve({ error: { message: "adapter closed" } });
  };
  let proc = launch();
  let run = listen(proc);
  async function close() {
    if (proc.exitCode === null && !proc.signalCode) {
      const closed = once(proc, "close");
      proc.stdin.end();
      await closed;
    }
    await run;
  }
  async function restart(extra = {}) {
    await close();
    updates.length = 0;
    proc = launch(extra);
    run = listen(proc);
  }
  t.after(async () => {
    await close();
    fs.rmSync(root, { recursive: true, force: true });
  });
  function call(method, params = {}) {
    const request = ++id;
    const reply = new Promise((resolve) => awaiting.set(request, resolve));
    proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: request, method, params }) + "\n");
    return reply;
  }
  function cancel(sessionId) {
    proc.stdin.write(JSON.stringify({ method: "session/cancel", params: { sessionId } }) + "\n");
  }
  return { root, dir, work, record, readJson, call, cancel, updates, restart, stderr: () => stderr.join("") };
}

const MCP_SERVER = { name: "fashioncraft", command: "fashioncraft-cli", args: ["mcp", "--chat"], env: [] };

test("initialize and session/new honour the contract, flags, environment and system prompt order", { timeout: 15_000 }, async (t) => {
  const before = listing(PKG);
  const { dir, work, record, readJson, call } = fixture(t, { env: { PI_SECRET: "must-not-leak", PI_OFFLINE: "1", FASHIONCRAFT_CHAT_TOKEN: "chat-token-not-for-children", FASHIONCRAFT_DATA_DIR: "/tmp/isolated-session" } });
  const init = await call("initialize", { protocolVersion: 1 });
  assert.equal(init.result.agentInfo.name, "fashioncraft-pi");
  assert.equal(init.result.agentInfo.title, "Pi (fashioncraft)");
  assert.equal(init.result.agentInfo.version, "0.1.0");
  assert.deepEqual(init.result.agentCapabilities, {
    loadSession: true,
    promptCapabilities: { image: true, embeddedContext: false },
    mcpCapabilities: { http: false, sse: false },
    sessionCapabilities: { systemPrompt: {} },
  });
  assert.deepEqual(init.result.authMethods, []);

  const note = "The person's notes: keep the hem at 3 cm (HOST-SYSTEM-NOTE)";
  const first = await call("session/new", {
    cwd: work,
    systemPrompt: { content: [{ type: "text", text: note }] },
    _meta: { systemPrompt: { append: "APPENDED-NOTE" } },
    mcpServers: [MCP_SERVER],
  });
  assert.ok(first.result?.sessionId, JSON.stringify(first));
  assert.equal(first.result._meta.pi.model, "fixture/model-one");
  assert.equal(first.result._meta.pi.thinking, "off");
  assert.ok(first.result._meta.pi.sessionId);
  assert.ok(first.result._meta.pi.sessionFile.startsWith(dir), first.result._meta.pi.sessionFile);
  assert.ok(!("meshAlias" in first.result._meta.pi));
  assert.deepEqual(first.result.configOptions.map((o) => o.id), ["model", "thinkingLevel"]);
  assert.equal(first.result.configOptions[0].currentValue, "fixture/model-one");
  assert.ok(first.result.configOptions[0].options.some((o) => o.value === "fixture/other/model" && o.name.endsWith(" · vision")));
  assert.ok(first.result.configOptions[1].options.some((o) => o.value === "high"));

  const args = readJson("record.args.json");
  const argAfter = (flag) => { const i = args.indexOf(flag); return i < 0 ? [] : [args[i + 1]]; };
  assert.deepEqual(argAfter("--mode"), ["rpc"]);
  assert.ok(args.includes("--no-extensions"));
  const builtin = args.indexOf("builtin:mcp");
  assert.ok(builtin > 0 && args[builtin - 1] === "-e", "fashioncraft profile keeps the built-in MCP extension");
  assert.ok(args.some((a, i) => args[i - 1] === "-e" && a.endsWith("fashioncraft-acp-bridge.ts")));
  for (const flag of ["--no-skills", "--no-prompt-templates", "--no-context-files"]) assert.ok(args.includes(flag), flag);
  assert.deepEqual(argAfter("--tools"), ["read_text,view_image,pdf_to_images,mcp__fashioncraft__*"]);
  assert.deepEqual(argAfter("--session-dir"), [path.join(dir, "sessions")]);
  assert.deepEqual(argAfter("--name"), ["FashionCraft"]);
  assert.ok(!args.includes("--provider") && !args.includes("--model"), "no provider/model is hard-coded");
  assert.deepEqual(argAfter("--thinking"), [], "no default thinking level is forced");

  // The host's system prompt is appended last, after INSTRUCTIONS.md.
  const appended = args.flatMap((a, i) => (args[i - 1] === "--append-system-prompt" ? [a] : []));
  const instructions = appended.findIndex((a) => a.endsWith("INSTRUCTIONS.md"));
  const hostIndex = appended.findIndex((a) => a.includes("HOST-SYSTEM-NOTE"));
  assert.ok(instructions >= 0 && hostIndex > instructions, JSON.stringify(appended));
  assert.ok(appended[hostIndex].includes("APPENDED-NOTE"));

  // Environment: PI_* filtered except PI_OFFLINE, FASHIONCRAFT_* filtered except ACP_* and the
  // session folder (fashioncraft-cli mcp finds the window through it), isolated dir.
  const env = readJson("record.env.json");
  assert.equal(env.PI_CODING_AGENT_DIR, dir);
  assert.equal(env.PI_OFFLINE, "1");
  assert.equal(env.PI_SECRET, undefined);
  assert.equal(env.FASHIONCRAFT_CHAT_TOKEN, undefined);
  assert.equal(env.FASHIONCRAFT_DATA_DIR, "/tmp/isolated-session");
  assert.ok(!JSON.stringify(env).includes("chat-token-not-for-children"));
  const servers = JSON.parse(env.FASHIONCRAFT_ACP_MCP_SERVERS);
  assert.deepEqual(servers, [{ name: "fashioncraft", command: "fashioncraft-cli", args: ["mcp", "--chat"], env: {} }]);
  assert.equal(env.FASHIONCRAFT_ACP_WORKDIR, work);
  assert.equal(env.FASHIONCRAFT_ACP_PROFILE, "fashioncraft");

  // Nothing was written inside the shipped package.
  assert.deepEqual(listing(PKG), before);
});

test("streamed text and tool cards follow the contract; loop breaker is a notice; secrets are redacted", { timeout: 15_000 }, async (t) => {
  const { dir, work, record, readJson, call, updates } = fixture(t);
  const { sessionId } = (await call("session/new", { cwd: work, mcpServers: [MCP_SERVER] })).result;
  const prompt = (text, extra = {}) => call("session/prompt", { sessionId, prompt: [{ type: "text", text }], ...extra });

  const hello = await prompt("confidential test text");
  assert.equal(hello.result.stopReason, "end_turn", JSON.stringify(hello));
  const text = updates.filter((u) => u.sessionUpdate === "agent_message_chunk").map((u) => u.content.text).join("");
  assert.match(text, /Hello from fixture\./);
  assert.ok(updates.some((u) => u.sessionUpdate === "agent_thought_chunk" && u.content.text.includes("Thinking")));

  const tool = await prompt("tool");
  assert.equal(tool.result.stopReason, "end_turn");
  const cards = updates.filter((u) => u.sessionUpdate === "tool_call");
  const scene = cards.find((u) => u.toolCallId === "call-1");
  assert.equal(scene.title, "mcp__fashioncraft__scene_summary");
  assert.deepEqual(scene._meta.tool, { name: "mcp__fashioncraft__scene_summary" });
  assert.match(scene._meta.title, /^mcp__fashioncraft__scene_summary \{/);
  assert.equal(scene.kind, "other");
  assert.equal(scene.status, "pending");
  assert.deepEqual(scene.rawInput, { details: true });
  const read = cards.find((u) => u.toolCallId === "call-2");
  assert.equal(read.title, "read_text");
  assert.equal(read.kind, "read");
  assert.equal(read._meta.tool.name, "read_text");
  const done = (id) => updates.filter((u) => u.sessionUpdate === "tool_call_update" && u.toolCallId === id).at(-1);
  assert.equal(done("call-1").status, "completed");
  assert.match(done("call-1").content[0].content.text, /scene ok/);
  assert.match(done("call-1").content[0].content.text, /\[image\]/);
  assert.equal(done("call-2").status, "completed");
  assert.match(done("call-2").content[0].content.text, /line 1/);

  const big = await prompt("big");
  assert.equal(big.result.stopReason, "end_turn");
  const bigCard = updates.find((u) => u.toolCallId === "call-big" && u.sessionUpdate === "tool_call");
  assert.ok(bigCard, "the big card exists");
  assert.ok(!("rawInput" in bigCard), "rawInput over 32 KB is omitted");
  assert.equal(bigCard._meta.tool.name, "mcp__fashioncraft__edit");

  const loop = await prompt("loop");
  assert.equal(loop.result.stopReason, "end_turn");
  const notices = updates.filter((u) => u.sessionUpdate === "tool_call" && u._meta?.notice === true);
  assert.equal(notices.length, 1);
  assert.ok(notices[0].toolCallId.startsWith("loop-"));
  assert.ok(!notices[0]._meta.tool, "a notice card has no tool behind it");
  const commands = fs.readFileSync(`${record}.commands.jsonl`, "utf8").split("\n").filter(Boolean).map(JSON.parse);
  assert.ok(commands.some((c) => c.type === "steer" && /failed twice/.test(c.message || "")));

  for (const count of [1, 2]) {
    assert.equal((await prompt("intersection")).result.stopReason, "end_turn");
    const warnings = updates.filter((u) => u.sessionUpdate === "tool_call" && u._meta?.notice && /OGC/.test(u.title));
    assert.equal(warnings.length, count, "one intervention per turn despite different faces and a successful read");
  }

  // A refused model change redacts the provider's secret and keeps the confirmed snapshot.
  const refused = await call("session/set_config_option", { sessionId, configId: "model", value: "fixture/refused" });
  assert.ok(refused.error, JSON.stringify(refused));
  assert.doesNotMatch(refused.error.message, /fixture-private-token/);
  assert.match(refused.error.message, /Bearer …/);
  assert.doesNotMatch(refused.error.message, /auth/i);
  const after = await call("session/set_config_option", { sessionId, configId: "thinkingLevel", value: "high" });
  assert.equal(after.result._meta.pi.model, "fixture/model-one");
  assert.equal(after.result._meta.pi.thinking, "high");
  assert.equal(after.result.configOptions.find((o) => o.id === "thinkingLevel").currentValue, "high");
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(dir, "preferences.json"), "utf8")), { fashioncraft: { model: "fixture/model-one", thinking: "high" } });

  // The conversation log never holds the person's text nor a secret.
  const log = fs.readFileSync(path.join(dir, "acp.log"), "utf8");
  assert.ok(log.length > 0);
  assert.ok(!log.includes("confidential test text"));
  assert.ok(!log.includes("fixture-private-token"));
  assert.equal(readJson("record.env.json").FASHIONCRAFT_CHAT_TOKEN, undefined);
  assert.ok(!fs.existsSync(path.join(dir, "agent")), "nothing extra under the agent dir root");
});

test("steer prompt is answered at once and exempt from the one-prompt guard; cancel clears the queue", { timeout: 15_000 }, async (t) => {
  const { work, record, readJson, call, cancel, updates } = fixture(t);
  const { sessionId } = (await call("session/new", { cwd: work })).result;
  const prompt = (text, extra = {}) => call("session/prompt", { sessionId, prompt: [{ type: "text", text }], ...extra });

  const running = prompt("wait");
  // A plain second prompt is refused -32602 (vibecad's guard).
  const refused = await prompt("another");
  assert.equal(refused.error.code, -32602);
  assert.match(refused.error.message, /already running/);

  // A steer prompt is answered immediately, with `_meta.steered`, while "wait" is still open.
  const steered = await prompt("Do it the simpler way.", { _meta: { steer: true } });
  assert.equal(steered.result.stopReason, "end_turn");
  assert.deepEqual(steered.result._meta, { steered: true });
  const commands = () => fs.readFileSync(`${record}.commands.jsonl`, "utf8").split("\n").filter(Boolean).map(JSON.parse);
  assert.ok(commands().some((c) => c.type === "steer" && c.message === "Do it the simpler way."));
  assert.equal(commands().filter((c) => c.type === "prompt").length, 1, "steer never sends a Pi prompt");

  cancel(sessionId);
  const stopped = await running;
  assert.equal(stopped.result?.stopReason, "cancelled", JSON.stringify(stopped));
  const types = commands().map((c) => c.type);
  assert.ok(types.includes("clear_queue") && types.includes("abort"));
  assert.ok(types.indexOf("clear_queue") < types.indexOf("abort"), "clear_queue before abort");

  // An abort Pi refuses is reported in the chat, and the turn still ends with the provider error.
  const stubborn = prompt("uncancellable");
  cancel(sessionId);
  const failed = await stubborn;
  assert.match(failed.error?.message, /provider interrupted/);
  assert.ok(updates.some((u) => u.sessionUpdate === "agent_message_chunk" && /abort refused/.test(u.content?.text || "")));
});

test("login failure is worded without auth words or secrets; exit marks lost calls outcome unknown", { timeout: 15_000 }, async (t) => {
  const { work, call, updates } = fixture(t);
  const { sessionId } = (await call("session/new", { cwd: work })).result;
  const prompt = (text) => call("session/prompt", { sessionId, prompt: [{ type: "text", text }] });

  const failed = await prompt("failed");
  assert.match(failed.error.message, /provider unavailable/);
  assert.equal(failed.error.code, -32603);

  const login = await prompt("login-fail");
  assert.equal(login.error.code, -32603);
  assert.match(login.error.message, /login/i);
  assert.doesNotMatch(login.error.message, /auth/i);
  assert.doesNotMatch(login.error.message, /fixture-private-token/);
  assert.match(login.error.message, /Bearer …/);

  const exit = await prompt("exit");
  assert.match(exit.error.message, /exited/i);
  const lost = updates.filter((u) => u.toolCallId === "lost-prompt").at(-1);
  assert.equal(lost.status, "failed");
  assert.match(lost.content[0].content.text, /outcome is unknown/);
  assert.ok(!updates.some((u) => u.sessionUpdate === "turn_ended"), "a prompt reply closes its own turn");
});

test("a peer turn is shown with peer_message and closed by turn_ended; peer exit marks its tool failed", { timeout: 15_000 }, async (t) => {
  const { work, call, updates } = fixture(t);
  const { sessionId } = (await call("session/new", { cwd: work })).result;
  const mentioned = await call("session/set_config_option", { sessionId, configId: "model", value: "fixture/peer-mentioned" });
  assert.ok(mentioned.result, JSON.stringify(mentioned));
  const peers = updates.filter((u) => u.sessionUpdate === "peer_message");
  assert.equal(peers.length, 1);
  assert.equal(peers[0].peer.name, "@fixture");
  assert.match(peers[0].content.text, /check the seam/);
  const ended = updates.filter((u) => u.sessionUpdate === "turn_ended");
  assert.deepEqual(ended.map((u) => u.stopReason), ["end_turn"]);

  // A peer turn cut short by Pi's exit: its open tool is marked failed and the turn ends with error.
  updates.length = 0;
  const r = await call("session/set_config_option", { sessionId, configId: "model", value: "fixture/peer-exit" });
  assert.match(r.error.message, /exited/i);
  assert.equal(updates[0].sessionUpdate, "peer_message");
  const last = updates.filter((u) => u.toolCallId === "lost-peer").at(-1);
  assert.equal(last.status, "failed");
  assert.match(last.content[0].content.text, /outcome is unknown/);
  assert.deepEqual(updates.filter((u) => u.sessionUpdate === "turn_ended").map((u) => u.stopReason), ["error"]);
});

test("history, session/load and active-branch replay refuse wrong branches and foreign sessions", { timeout: 15_000 }, async (t) => {
  const f = fixture(t);
  const { root, dir, work, call, updates } = f;
  const writeFile = (name, text) => { const p = path.join(dir, name); fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, text); return p; };
  const sessionFile = (name, rows) => { const p = path.join(dir, "sessions", name); fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, rows.map((r) => JSON.stringify(r)).join("\n") + "\n"); return p; };
  const simple = sessionFile("old_tree1.jsonl", [
    { type: "session", version: 3, id: "tree1", cwd: work },
    { type: "message", message: { role: "user", content: [{ type: "text", text: "Make the sleeve shorter (keep it)\n\n(FashionCraft: note)" }] } },
    { type: "message", message: { role: "assistant", content: [{ type: "thinking", thinking: "private" }, { type: "toolCall", name: "mcp__fashioncraft__scene_summary", id: "call1", arguments: { details: true } }] } },
    { type: "message", message: { role: "toolResult", toolCallId: "call1", isError: true, content: [{ type: "text", text: "wall" }] } },
  ]);
  const forked = (id, last) => sessionFile(`tree_${id}.jsonl`, [
    { type: "session", version: 3, id, cwd: work },
    { type: "message", id: "start", parentId: null, message: { role: "user", content: "Check the width" } },
    { type: "message", id: "chosen", parentId: "start", message: { role: "assistant", content: [{ type: "text", text: "20 mm" }, { type: "toolCall", id: "lost-replay", name: "mcp__fashioncraft__simulate", arguments: { seconds: 2 } }] } },
    { type: "message", id: last, parentId: "start", message: { role: "assistant", content: [{ type: "text", text: "discarded" }] } },
  ]);
  const bad = forked("bad", "other");
  const good = forked("good", "abandoned");
  const index = {
    old: { pi: "tree1", file: simple, app: "fashioncraft", cwd: work, title: "First chat", last: "2026-12-27T10:00:00.000Z" },
    bad: { pi: "bad", file: bad, app: "fashioncraft", cwd: work, last: "2026-12-27T11:00:00.000Z" },
    good: { pi: "good", file: good, app: "fashioncraft", cwd: work, last: "2026-12-27T12:00:00.000Z" },
    foreign: { pi: "tree1", file: simple, app: "orcaslicer", cwd: work, last: "2026-12-27T13:00:00.000Z" },
  };
  writeFile("acp-sessions.json", JSON.stringify(index));

  const listed = await call("history", { cwd: work });
  assert.deepEqual(listed.result.sessions.map((s) => s.sessionId).sort(), ["bad", "good", "old"]);
  assert.ok(!listed.result.sessions.some((s) => s.sessionId === "foreign"));

  // Wrong branch leaf → refused before any replay.
  const wrong = await call("session/load", { sessionId: "bad", cwd: work });
  assert.match(wrong.error.message, /branch/);
  assert.equal(updates.length, 0);

  // Foreign app and missing session are refused.
  assert.ok((await call("session/load", { sessionId: "foreign", cwd: work })).error);
  assert.ok((await call("session/load", { sessionId: "nope", cwd: work })).error);

  // The confirmed branch replays only its own entries; the lost call is failed outcome unknown.
  const loaded = await call("session/load", { sessionId: "good", cwd: work });
  assert.equal(loaded.result?._meta.pi.sessionId, "good", JSON.stringify(loaded));
  assert.deepEqual(updates.flatMap((u) => u.content?.text || []), ["Check the width", "20 mm"]);
  const card = updates.find((u) => u.sessionUpdate === "tool_call" && u.toolCallId === "lost-replay");
  assert.equal(card.title, "mcp__fashioncraft__simulate");
  assert.equal(card._meta.tool.name, "mcp__fashioncraft__simulate");
  assert.equal(updates.at(-1).toolCallId, "lost-replay");
  assert.equal(updates.at(-1).status, "failed");
  assert.match(updates.at(-1).content[0].content.text, /outcome is unknown/);
  assert.ok(!JSON.stringify(updates).includes("private"), "thoughts stay out of the replay");

  // A second load of the same session while it is active is refused.
  const duplicate = await call("session/load", { sessionId: "good", cwd: work });
  assert.match(duplicate.error.message, /already active/);

  // A linear session replays its user text without FashionCraft's note, and its failed tool result.
  updates.length = 0;
  const linear = await call("session/load", { sessionId: "old", cwd: work });
  assert.equal(linear.result?._meta.pi.sessionId, "tree1");
  const userText = updates.find((u) => u.sessionUpdate === "user_message_chunk");
  assert.equal(userText.content.text, "Make the sleeve shorter (keep it)");
  assert.equal(updates.at(-1).toolCallId, "call1");
  assert.equal(updates.at(-1).status, "failed");
  assert.ok(!fs.existsSync(path.join(root, "foreign-session")), "no side file");
});

test("profiles: user keeps the user's Pi dir (no PI_CODING_AGENT_DIR); full drops the restricted flags", { timeout: 15_000 }, async (t) => {
  const user = fixture(t, { profile: "user", env: { PI_CODING_AGENT_DIR: "/definitely/not/used" } });
  const u = await user.call("session/new", { cwd: user.work });
  assert.ok(u.result?.sessionId, JSON.stringify(u));
  const userArgs = user.readJson("record.args.json");
  assert.ok(userArgs.includes("--no-extensions") && userArgs.includes("builtin:mcp"));
  assert.ok(userArgs.includes("--no-skills") && userArgs.includes("--no-prompt-templates") && userArgs.includes("--no-context-files"));
  assert.ok(userArgs.includes("--tools"));
  assert.equal(user.readJson("record.env.json").PI_CODING_AGENT_DIR, undefined, "user profile does not set an isolated dir");

  const full = fixture(t, { profile: "full" });
  const f = await full.call("session/new", { cwd: full.work });
  assert.ok(f.result?.sessionId, JSON.stringify(f));
  const fullArgs = full.readJson("record.args.json");
  assert.ok(!fullArgs.includes("--no-extensions"));
  assert.ok(!fullArgs.includes("--tools"));
  assert.ok(!fullArgs.includes("--no-skills"));
  assert.ok(!fullArgs.includes("--no-prompt-templates"));
  assert.ok(fullArgs.includes("--no-context-files"));
  assert.ok(fullArgs.some((a, i) => fullArgs[i - 1] === "-e" && a.endsWith("fashioncraft-acp-bridge.ts")));
  assert.equal(full.readJson("record.env.json").PI_CODING_AGENT_DIR, undefined);
});

test("model and thinking defaults come from env, remembered choices win after restart", { timeout: 15_000 }, async (t) => {
  const f = fixture(t, { env: { FASHIONCRAFT_ACP_MODEL: "fixture/other/model", FASHIONCRAFT_ACP_THINKING: "low" } });
  const first = await f.call("session/new", { cwd: f.work });
  assert.equal(first.result._meta.pi.model, "fixture/other/model", JSON.stringify(first));
  const args = f.readJson("record.args.json");
  assert.deepEqual([args[args.indexOf("--provider") + 1], args[args.indexOf("--model") + 1]], ["fixture", "other/model"]);
  assert.deepEqual([args[args.indexOf("--thinking") + 1]], ["low"]);

  // Remember a different model and thinking level; a restart with the same env defaults uses the memories.
  const { sessionId } = first.result;
  const changed = await f.call("session/set_config_option", { sessionId, configId: "model", value: "fixture/model-one" });
  assert.equal(changed.result._meta.pi.model, "fixture/model-one");
  await f.call("session/set_config_option", { sessionId, configId: "thinkingLevel", value: "high" });
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(f.dir, "preferences.json"), "utf8")), { fashioncraft: { model: "fixture/model-one", thinking: "high" } });

  await f.restart();
  const second = await f.call("session/new", { cwd: f.work });
  assert.equal(second.result._meta.pi.model, "fixture/model-one", JSON.stringify(second));
  assert.equal(second.result._meta.pi.thinking, "high");
});

test("environment hooks: FASHIONCRAFT_ACP_TOOLS overrides the allowlist; EXTRA_EXTENSIONS adds -e paths and prompt files", { timeout: 15_000 }, async (t) => {
  const f = fixture(t);
  const ext = path.join(f.root, "extra.ts");
  const promptFile = path.join(f.root, "extra-prompt.md");
  fs.writeFileSync(ext, "export default function () {}\n");
  fs.writeFileSync(promptFile, "EXTRA-PROMPT\n");
  const extra = `${ext}|${promptFile}${path.delimiter}/nonexistent/another-ext.ts`;
  await f.restart({ FASHIONCRAFT_ACP_TOOLS: "read_text,mcp__fashioncraft__*", FASHIONCRAFT_ACP_EXTRA_EXTENSIONS: extra });
  const created = await f.call("session/new", { cwd: f.work, systemPrompt: { content: [{ type: "text", text: "HOST-NOTE" }] } });
  assert.ok(created.result?.sessionId, JSON.stringify(created));
  const args = f.readJson("record.args.json");
  assert.deepEqual(args.slice(args.indexOf("--tools"), args.indexOf("--tools") + 2), ["--tools", "read_text,mcp__fashioncraft__*"]);
  assert.ok(args.some((a, i) => args[i - 1] === "-e" && a === ext), "extra extension is passed with -e");
  assert.ok(args.some((a, i) => args[i - 1] === "-e" && a === "/nonexistent/another-ext.ts"));
  const appended = args.flatMap((a, i) => (args[i - 1] === "--append-system-prompt" ? [a] : []));
  const instructions = appended.findIndex((a) => a.endsWith("INSTRUCTIONS.md"));
  const extraPrompt = appended.indexOf(promptFile);
  const host = appended.indexOf("HOST-NOTE");
  assert.ok(instructions >= 0 && extraPrompt > instructions && host > extraPrompt, JSON.stringify(appended));
});

test("systemPrompt tolerates a bare {type, text} content block, plus _meta.systemPrompt.append", { timeout: 15_000 }, async (t) => {
  const f = fixture(t);
  const created = await f.call("session/new", {
    cwd: f.work,
    systemPrompt: { type: "text", text: "BARE-BLOCK-NOTE" },
    _meta: { systemPrompt: { append: "META-APPENDED" } },
  });
  assert.ok(created.result?.sessionId, JSON.stringify(created));
  const args = f.readJson("record.args.json");
  const appended = args.flatMap((a, i) => (args[i - 1] === "--append-system-prompt" ? [a] : []));
  const host = appended.findIndex((a) => a.includes("BARE-BLOCK-NOTE"));
  assert.ok(host >= 0, JSON.stringify(appended));
  assert.ok(appended[host].includes("META-APPENDED"));
  assert.ok(appended.findIndex((a) => a.endsWith("INSTRUCTIONS.md")) < host, "host prompt still goes last");
});

test("a project's history holds only its conversations, and a new session is recorded under its project", { timeout: 15_000 }, async (t) => {
  const f = fixture(t);
  const { dir, work, call } = f;
  fs.mkdirSync(path.join(dir, "sessions"), { recursive: true });
  const file = (name, id) => {
    const p = path.join(dir, "sessions", name);
    fs.writeFileSync(p, [{ type: "session", version: 3, id, cwd: work }].map((r) => JSON.stringify(r)).join("\n") + "\n");
    return p;
  };
  fs.writeFileSync(path.join(dir, "acp-sessions.json"), JSON.stringify({
    a: { pi: "pa", file: file("pa.jsonl", "pa"), app: "fashioncraft", cwd: work, project: "/designs/dress.fcraft", title: "Dress", last: "2026-12-28T10:00:00.000Z" },
    b: { pi: "pb", file: file("pb.jsonl", "pb"), app: "fashioncraft", cwd: work, project: "/designs/coat.fcraft", title: "Coat", last: "2026-12-28T11:00:00.000Z" },
    none: { pi: "pn", file: file("pn.jsonl", "pn"), app: "fashioncraft", cwd: work, title: "Older app", last: "2026-12-28T09:00:00.000Z" },
  }));
  await call("initialize", { protocolVersion: 1 });
  const all = await call("history", {});
  assert.deepEqual(all.result.sessions.map((s) => s.sessionId).sort(), ["a", "b", "none"]);
  const dress = await call("history", { project: "/designs/dress.fcraft" });
  assert.deepEqual(dress.result.sessions.map((s) => [s.sessionId, s.title, s.project]), [["a", "Dress", "/designs/dress.fcraft"]]);
  const nothing = await call("history", { project: "/designs/other.fcraft" });
  assert.deepEqual(nothing.result.sessions, []);
  // A new session is recorded under the project the app names.
  const opened = await call("session/new", { cwd: work, mcpServers: [], _meta: { project: "/designs/skirt.fcraft" } });
  assert.equal(opened.result.sessionId.includes("-"), true);
  const index = JSON.parse(fs.readFileSync(path.join(dir, "acp-sessions.json"), "utf8"));
  assert.equal(index[opened.result.sessionId].project, "/designs/skirt.fcraft");
  const skirt = await call("history", { project: "/designs/skirt.fcraft" });
  assert.deepEqual(skirt.result.sessions.map((s) => s.sessionId), [opened.result.sessionId]);
});
