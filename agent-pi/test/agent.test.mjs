// The scripted ACP agent (hand-driven over stdio, runs the MCP server it is given) and the
// installer (launcher + isolated dir). No model, no window, no network.
import { test } from "node:test";
import { defaultAgentDir } from "../bin/install.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { records } from "../acp/pi-rpc.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const AGENT = path.resolve(HERE, "acp-test-agent.mjs");
const FAKE_MCP = path.resolve(HERE, "fake-mcp.mjs");
const INSTALL = path.resolve(HERE, "../bin/install.mjs");

test("install.mjs's default agent dir is the app's session folder, under FASHIONCRAFT_DATA_DIR when set", () => {
  const home = path.join(os.tmpdir(), "fc-install-home");
  const plain = defaultAgentDir("darwin", {}, home);
  assert.equal(plain, path.join(home, "Library", "Application Support", "FashionCraft", "session", "pi-agent"));
  assert.equal(defaultAgentDir("linux", {}, home), path.join(home, ".local", "share", "fashioncraft", "session", "pi-agent"));
  assert.equal(
    defaultAgentDir("darwin", { FASHIONCRAFT_DATA_DIR: "/tmp/fc-smoke" }, home),
    path.join("/tmp/fc-smoke", "session", "pi-agent"),
  );
});

async function session(t, mcpServers, extraEnv = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fashioncraft-test-agent-"));
  const log = path.join(root, "mcp.log");
  const proc = spawn(process.execPath, [AGENT], { cwd: root, env: { ...process.env, FAKE_MCP_LOG: log, ...extraEnv }, stdio: ["pipe", "pipe", "pipe"] });
  const updates = [];
  const awaiting = new Map();
  let id = 0;
  (async () => {
    for await (const frame of records(proc.stdout)) {
      if (frame.method) updates.push(frame.params.update);
      else { awaiting.get(frame.id)?.(frame); awaiting.delete(frame.id); }
    }
    for (const resolve of awaiting.values()) resolve({ error: { message: "agent closed" } });
  })();
  t.after(async () => {
    if (proc.exitCode === null && !proc.signalCode) { const closed = once(proc, "close"); proc.stdin.end(); await closed; }
    fs.rmSync(root, { recursive: true, force: true });
  });
  const call = (method, params = {}) => {
    const request = ++id;
    const reply = new Promise((resolve) => awaiting.set(request, resolve));
    proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: request, method, params }) + "\n");
    return reply;
  };
  const init = await call("initialize", { protocolVersion: 1 });
  const created = await call("session/new", { cwd: root, mcpServers });
  return { root, log, call, updates, init, created, sessionId: created.result.sessionId };
}

test("acp-test-agent is drivable by a hand-written ACP session and runs the MCP server it is given", { timeout: 15_000 }, async (t) => {
  const server = { name: "fashioncraft", command: process.execPath, args: [FAKE_MCP] };
  const s = await session(t, [server]);
  assert.equal(s.init.result.agentInfo.name, "fashioncraft-test-agent");
  assert.ok(s.sessionId);
  const answered = await s.call("session/prompt", { sessionId: s.sessionId, prompt: [{ type: "text", text: "draft a tee" }] });
  assert.equal(answered.result.stopReason, "end_turn");
  const cards = s.updates.filter((u) => u.sessionUpdate === "tool_call");
  assert.deepEqual(cards.map((c) => c.title), ["scene_summary", "draft_garment", "simulate"]);
  assert.ok(cards.every((c) => c._meta?.tool?.name === c.title));
  const done = s.updates.filter((u) => u.sessionUpdate === "tool_call_update" && u.status === "completed");
  assert.equal(done.length, 3);
  assert.deepEqual(fs.readFileSync(s.log, "utf8").trim().split("\n"), ["scene_summary", "draft_garment", "simulate"]);
  assert.ok(s.updates.some((u) => u.sessionUpdate === "agent_message_chunk" && /Done: draft a tee/.test(u.content.text)));
  const unknown = await s.call("session/totally_unknown", {});
  assert.equal(unknown.error.code, -32601);
});

test("acp-test-agent without an MCP server still completes a prompt", { timeout: 15_000 }, async (t) => {
  const s = await session(t, []);
  const answered = await s.call("session/prompt", { sessionId: s.sessionId, prompt: [{ type: "text", text: "hello" }] });
  assert.equal(answered.result.stopReason, "end_turn");
  assert.equal(s.updates.filter((u) => u.sessionUpdate === "tool_call").length, 0);
  assert.ok(s.updates.some((u) => u.sessionUpdate === "agent_message_chunk" && /Done: hello/.test(u.content.text)));
});

test("install.mjs writes a launcher with node and pi and copies only the logins present (0600)", { timeout: 15_000 }, async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fashioncraft-install-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const home = path.join(root, "home");
  const userAgent = path.join(home, ".pi", "agent");
  fs.mkdirSync(userAgent, { recursive: true });
  fs.writeFileSync(path.join(userAgent, "models.json"), "{\"providers\":{}}");
  fs.writeFileSync(path.join(userAgent, "auth.json"), "{\"secret\":\"not-a-real-token\"}");
  fs.writeFileSync(path.join(userAgent, "settings.json"), JSON.stringify({
    defaultProvider: "zai", defaultModel: "glm-x", packages: ["npm:pi-mesh-extension"],
  }));
  const dir = path.join(root, "agent dir");
  const bin = path.join(root, "bin");
  const proc = spawn(process.execPath, [INSTALL, "--dir", dir, "--bin", bin], { env: { ...process.env, HOME: home }, stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "", stderr = "";
  proc.stdout.on("data", (d) => { stdout += d; });
  proc.stderr.on("data", (d) => { stderr += d; });
  const [code] = await once(proc, "close");
  assert.equal(code, 0, stderr);
  assert.match(stdout, /copied: models\.json, auth\.json/);
  assert.ok(!fs.existsSync(path.join(dir, "models-store.json")));
  assert.equal(fs.statSync(path.join(dir, "auth.json")).mode & 0o777, 0o600);
  assert.equal(fs.statSync(path.join(dir, "models.json")).mode & 0o777, 0o600);
  // The default model goes along; the packages never do.
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(dir, "settings.json"), "utf8")), { defaultProvider: "zai", defaultModel: "glm-x" });
  assert.equal(fs.statSync(path.join(dir, "settings.json")).mode & 0o777, 0o600);
  assert.match(stdout, /settings\.json \(default model\)/);
  const launcher = path.join(bin, "fashioncraft-acp");
  const script = fs.readFileSync(launcher, "utf8");
  assert.ok(script.startsWith("#!/bin/sh\n"));
  assert.ok(script.includes(process.execPath), "node path baked in");
  assert.ok(script.includes(path.resolve(HERE, "../acp/fashioncraft-acp.mjs")));
  assert.ok(script.includes(`FASHIONCRAFT_ACP_DIR="${dir}"`) || script.includes(`FASHIONCRAFT_ACP_DIR:-${dir}`));
  assert.ok(script.includes("FASHIONCRAFT_ACP_PROFILE:-fashioncraft"));
  assert.equal(fs.statSync(launcher).mode & 0o111, 0o111, "launcher is executable");
  assert.ok(!script.includes("not-a-real-token"));
  // The launcher actually runs the adapter: initialize over its stdio.
  const child = spawn(launcher, [], { env: { HOME: home, PATH: "/usr/bin:/bin" }, stdio: ["pipe", "pipe", "pipe"] });
  const line = new Promise((resolve) => child.stdout.once("data", (d) => resolve(String(d))));
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }) + "\n");
  const reply = JSON.parse((await line).split("\n")[0]);
  assert.equal(reply.result.agentInfo.name, "fashioncraft-pi");
  child.stdin.end();
  const [closed] = await once(child, "close");
  assert.equal(closed, 0);
});

// Optional: runs the real Pi (no model, no credentials) to check that the bridge extension loads
// with the restricted flags and declares read_text and the handed-over MCP server's tools.
// Skipped unless FASHIONCRAFT_TEST_PI=1 and `pi` is on PATH.
test("bridge loads under real Pi with --no-extensions -e builtin:mcp (opt-in)", { skip: !process.env.FASHIONCRAFT_TEST_PI, timeout: 30_000 }, async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fashioncraft-bridge-test-"));
  const agentDir = path.join(root, "agent");
  const work = path.join(root, "work");
  fs.mkdirSync(work, { recursive: true });
  const probe = path.join(root, "probe.ts");
  fs.writeFileSync(probe, `export default function (pi: any) {
  const timer = setInterval(() => {
    const names = (pi.getAllTools?.() || []).map((x: any) => x.name);
    if (!names.includes("mcp__fashioncraft__simulate")) return;
    clearInterval(timer);
    process.stderr.write("PROBE " + names.sort().join(",") + "\\n");
  }, 100);
}\n`);
  const proc = spawn("pi", [
    "--no-extensions", "-e", "builtin:mcp", "-e", path.resolve(HERE, "../acp/fashioncraft-acp-bridge.ts"), "-e", probe,
    "--no-skills", "--no-prompt-templates", "--no-context-files", "--tools", "read_text,mcp__fashioncraft__*",
    "--session-dir", path.join(agentDir, "sessions"), "--mode", "rpc",
  ], {
    cwd: work,
    env: {
      ...process.env,
      PI_CODING_AGENT_DIR: agentDir,
      FASHIONCRAFT_ACP_DIR: agentDir,
      FASHIONCRAFT_ACP_PROFILE: "fashioncraft",
      FASHIONCRAFT_ACP_WORKDIR: work,
      FASHIONCRAFT_ACP_MCP_SERVERS: JSON.stringify([{ name: "fashioncraft", command: process.execPath, args: [FAKE_MCP], env: {} }]),
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  let stderr = "", stdout = "";
  t.after(() => {
    if (proc.exitCode === null && proc.signalCode === null) proc.kill();
    fs.rmSync(root, { recursive: true, force: true });
  });
  const closed = once(proc, "close");
  proc.stdout.on("data", (d) => { stdout += d; });
  // Wait for registration rather than assuming Pi starts in 1.5 s on a busy machine.
  await new Promise((resolve) => {
    const timer = setTimeout(() => { proc.kill(); resolve(); }, 15_000);
    const finish = () => { clearTimeout(timer); resolve(); };
    proc.once("close", finish);
    proc.stderr.on("data", (d) => {
      stderr += d;
      if (/^PROBE .*\n/m.test(stderr)) finish();
    });
  });
  proc.stdin.end();
  await closed;
  assert.ok(!stdout.includes("extension_error"), stdout);
  const line = stderr.split("\n").find((l) => l.startsWith("PROBE ")) || "";
  for (const name of ["read_text", "mcp__fashioncraft__scene_summary", "mcp__fashioncraft__draft_garment", "mcp__fashioncraft__simulate"]) {
    assert.ok(line.includes(name), `${name} missing: ${line}`);
  }
});
