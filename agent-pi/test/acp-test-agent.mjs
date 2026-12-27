#!/usr/bin/env node
// acp-test-agent — a scripted ACP agent for tests and manual sessions (no model, no window).
// On session/new it starts the first stdio MCP server it is given and speaks the minimal MCP
// client protocol to it; on session/prompt it emits a short message, calls scene_summary,
// draft_garment and simulate when those tools are listed, then answers end_turn.
// Drive it by hand: node test/acp-test-agent.mjs, then write JSON-RPC lines on stdin, e.g.
//   {"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
//   {"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":".","mcpServers":[]}}
//   {"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"…","prompt":[{"type":"text","text":"hi"}]}}
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { records } from "../acp/pi-rpc.mjs";

const VERSION = "0.1.0";
const out = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const reply = (id, result) => out({ jsonrpc: "2.0", id, result });
const fail = (id, code, message) => out({ jsonrpc: "2.0", id, error: { code, message } });
const update = (sessionId, u) => out({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: u } });

const children = [];
const sessions = new Map();

class McpClient {
  constructor(spec) {
    this.proc = spawn(spec.command, spec.args || [], { cwd: spec.cwd || process.cwd(), env: { ...process.env, ...(spec.env || {}) }, stdio: ["pipe", "pipe", "inherit"] });
    children.push(this.proc);
    this.next = 1;
    this.waiting = new Map();
    this.tools = [];
    this.read();
  }
  async read() {
    try {
      for await (const rec of records(this.proc.stdout)) {
        const resolve = this.waiting.get(rec.id);
        if (resolve) { this.waiting.delete(rec.id); resolve(rec); }
      }
    } catch { /* exit */ }
    for (const resolve of this.waiting.values()) resolve({ error: { message: "MCP server closed" } });
  }
  request(method, params = {}) {
    const id = this.next++;
    return new Promise((resolve) => {
      this.waiting.set(id, resolve);
      this.proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  }
  async start() {
    await this.request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "fashioncraft-test-agent", version: VERSION } });
    this.proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    const listed = await this.request("tools/list", {});
    this.tools = (listed.result?.tools || []).map((t) => t.name);
  }
  async call(name, args) {
    const r = await this.request("tools/call", { name, arguments: args });
    if (r.error) return { text: r.error.message, failed: true };
    const text = (r.result?.content || []).filter((c) => c?.type === "text").map((c) => c.text).join("\n");
    return { text: text || (r.result?.isError ? "error" : "ok"), failed: !!r.result?.isError };
  }
}

async function onRequest(msg) {
  const { id, method, params = {} } = msg;
  switch (method) {
    case "initialize":
      return reply(id, {
        protocolVersion: 1,
        agentInfo: { name: "fashioncraft-test-agent", title: "FashionCraft scripted ACP agent", version: VERSION },
        agentCapabilities: { loadSession: false, promptCapabilities: { image: false, embeddedContext: false }, mcpCapabilities: { http: false, sse: false } },
        authMethods: [],
      });
    case "session/new": {
      const sessionId = randomUUID();
      const s = { id: sessionId, mcp: null, cancelled: false };
      const server = (params.mcpServers || []).find((m) => typeof m?.command === "string");
      if (server) {
        const env = Array.isArray(server.env) ? Object.fromEntries(server.env.map((x) => [x.name, x.value])) : (server.env || {});
        s.mcp = new McpClient({ command: server.command, args: server.args || [], cwd: params.cwd, env });
        await s.mcp.start();
      }
      sessions.set(sessionId, s);
      return reply(id, { sessionId, configOptions: [], _meta: { pi: { sessionId: null, sessionFile: null, model: "fixture/scripted", thinking: "off" } } });
    }
    case "session/prompt": {
      const s = sessions.get(params.sessionId);
      if (!s) return fail(id, -32602, "unknown session");
      const text = (params.prompt || []).filter((b) => b.type === "text").map((b) => b.text).join(" ") || "(no text)";
      update(s.id, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Starting." } });
      if (s.mcp) {
        let n = 0;
        for (const [name, args] of [["scene_summary", { details: true }], ["draft_garment", { kind: "tshirt" }], ["simulate", { seconds: 2 }]]) {
          if (s.cancelled) break;
          if (!s.mcp.tools.includes(name)) continue;
          const toolCallId = `call-${++n}`;
          update(s.id, { sessionUpdate: "tool_call", toolCallId, title: name, kind: "other", status: "pending", content: [], rawInput: args, _meta: { tool: { name }, title: name } });
          update(s.id, { sessionUpdate: "tool_call_update", toolCallId, status: "in_progress" });
          const r = await s.mcp.call(name, args);
          update(s.id, { sessionUpdate: "tool_call_update", toolCallId, status: r.failed ? "failed" : "completed", content: [{ type: "content", content: { type: "text", text: r.text } }] });
        }
      }
      update(s.id, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: `Done: ${text}` } });
      s.cancelled = false;
      return reply(id, { stopReason: "end_turn" });
    }
    default:
      return fail(id, -32601, `method not found: ${method}`);
  }
}

const shutdown = () => { for (const child of children) { try { child.kill("SIGTERM"); } catch { /* gone */ } } process.exit(0); };
process.on("SIGTERM", shutdown);
process.on("SIGINT", shutdown);
try {
  for await (const msg of records(process.stdin)) {
    if (msg.method === "session/cancel") {
      const s = sessions.get(msg.params?.sessionId);
      if (s) s.cancelled = true;
      continue;
    }
    if (msg.id === undefined) continue;
    onRequest(msg).catch((e) => fail(msg.id, -32603, e.message));
  }
} finally { shutdown(); }
