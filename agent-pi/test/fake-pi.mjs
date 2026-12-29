#!/usr/bin/env node
// fake-pi — a deterministic scripted Pi RPC peer for the adapter's tests. No model, no network.
// Records its argv and environment when FAKE_PI_RECORD is set (<prefix>.args.json, <prefix>.env.json)
// and every command it receives (<prefix>.commands.jsonl).
import fs from "node:fs";
import path from "node:path";

const argv = process.argv.slice(2);
const arg = (name) => { const i = argv.indexOf(name); return i >= 0 ? argv[i + 1] : undefined; };
const record = process.env.FAKE_PI_RECORD || "";
if (record) {
  try {
    fs.writeFileSync(`${record}.args.json`, JSON.stringify(argv));
    fs.writeFileSync(`${record}.env.json`, JSON.stringify(process.env));
  } catch { /* ignore */ }
}
const sessionsDir = arg("--session-dir") || path.join(process.cwd(), "sessions");
let model = { provider: "fixture", id: "model-one", name: "Model One" };
{
  const requested = arg("--model");
  const askedProvider = arg("--provider");
  if (requested) {
    if (askedProvider) model = { provider: askedProvider, id: requested, name: requested };
    else if (requested.includes("/")) { const [p, i] = requested.split("/"); model = { provider: p, id: i, name: i }; }
    else model = { provider: "fixture", id: requested, name: requested };
  }
}
let thinking = arg("--thinking") || "off";
let sessionId = "new-pi";
let cwd = process.cwd();
let sessionFile = "";
function newSessionFile(id, where) {
  fs.mkdirSync(sessionsDir, { recursive: true });
  const file = path.join(sessionsDir, `fake_${id}.jsonl`);
  fs.writeFileSync(file, JSON.stringify({ type: "session", version: 3, id, cwd: where }) + "\n");
  return file;
}
sessionFile = newSessionFile(sessionId, cwd);
const models = [
  model,
  { provider: "fixture", id: "other/model", name: "Other", input: ["text", "image"] },
  { provider: "fixture", id: "refused", name: "Refused" },
  { provider: "fixture", id: "peer-mentioned", name: "Peer mentioned" },
  { provider: "fixture", id: "peer-exit", name: "Peer exit" },
];
let rejectAbort = false, cleared = false, steered = 0;

const emit = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const ok = (data) => emit({ type: "response", command: current?.type, id: current?.id, success: true, ...(data === undefined ? {} : { data }) });
const bad = (error) => emit({ type: "response", command: current?.type, id: current?.id, success: false, error });
let current = null;

function peerTurn() {
  emit({ type: "agent_start" });
  emit({ type: "message_start", message: { role: "custom", customType: "mesh", content: "[mesh] @fixture 12:00 check the seam" } });
  emit({ type: "message_update", assistantMessageEvent: { type: "text_delta", delta: "Working on it." } });
  emit({ type: "agent_settled", aborted: false });
}

function finishTurn() {
  emit({ type: "message_end", message: { role: "assistant", stopReason: "stop" } });
  emit({ type: "agent_settled", aborted: false });
}

function handle(r) {
  current = r;
  switch (r.type) {
    case "get_state":
      return ok({ sessionId, sessionFile, sessionName: "FashionCraft", model, thinkingLevel: thinking, isStreaming: false, messageCount: 0, pendingMessageCount: 0 });
    case "get_available_models":
      return ok({ models });
    case "get_available_thinking_levels":
      return ok({ levels: ["off", "low", "high"] });
    case "set_model":
      if (r.modelId === "peer-mentioned") {
        model = { provider: r.provider, id: r.modelId, name: r.modelId };
        ok();
        return peerTurn();
      }
      if (r.modelId === "peer-exit") {
        model = { provider: r.provider, id: r.modelId, name: r.modelId };
        emit({ type: "agent_start" });
        emit({ type: "message_start", message: { role: "custom", customType: "mesh", content: "[mesh] @fixture 12:00 check the cube" } });
        emit({ type: "tool_execution_start", toolName: "mcp__fashioncraft__scene_summary", toolCallId: "lost-peer", args: {} });
        return process.exit(1);
      }
      if (r.modelId === "refused") return bad("provider: bearer fixture-private-token");
      model = { provider: r.provider, id: r.modelId, name: r.modelId };
      return ok();
    case "set_thinking_level":
      if (!["off", "low", "high"].includes(r.level)) return bad(`unsupported level ${r.level}`);
      thinking = r.level;
      return ok();
    case "get_entries":
      return ok({ entries: [], leafId: r.since === "abandoned" ? "chosen" : "missing" });
    case "switch_session": {
      if (r.sessionPath.includes("wrong")) return ok({ cancelled: false });
      const head = JSON.parse(fs.readFileSync(r.sessionPath, "utf8").split("\n")[0]);
      sessionFile = r.sessionPath;
      sessionId = head.id;
      cwd = head.cwd || cwd;
      return ok({ cancelled: false });
    }
    case "prompt": {
      ok({ disposition: "started" });
      const message = String(r.message || "");
      if (message === "wait" || message === "uncancellable") {
        rejectAbort = message === "uncancellable";
        cleared = false;
        return;
      }
      if (message === "exit") {
        emit({ type: "tool_execution_start", toolName: "mcp__fashioncraft__scene_summary", toolCallId: "lost-prompt", args: {} });
        return process.stdout.write("", () => process.exit(1));
      }
      if (message === "failed") {
        emit({ type: "message_end", message: { role: "assistant", stopReason: "error", errorMessage: "provider unavailable" } });
        return emit({ type: "agent_settled", aborted: false });
      }
      if (message === "login-fail") {
        emit({ type: "message_end", message: { role: "assistant", stopReason: "error", errorMessage: "authentication required for provider (bearer fixture-private-token)" } });
        return emit({ type: "agent_settled", aborted: false });
      }
      if (message === "intersection") {
        for (const x of [1, 2, 3, 4]) {
          const toolName = x === 2 ? "mcp__fashioncraft__piece_detail" : "mcp__fashioncraft__pin";
          const toolCallId = `move-${x}`;
          emit({ type: "tool_execution_start", toolName, toolCallId, args: { x } });
          emit({ type: "tool_execution_end", toolName, toolCallId, isError: x !== 2, result: { content: [{ type: "text", text: x === 2 ? "ok" : `OGC initial intersection between faces ${x} and 5` }] } });
        }
        return finishTurn();
      }
      if (message === "loop") {
        for (const x of [1, 2, 2, 2]) {
          emit({ type: "tool_execution_start", toolName: "mcp__fashioncraft__scene_summary", toolCallId: `l${x}-${steered}`, args: { padding: "x".repeat(170), x } });
          emit({ type: "tool_execution_end", toolName: "mcp__fashioncraft__scene_summary", toolCallId: `l${x}-${steered}`, isError: true, result: { content: [{ type: "text", text: "failed" }] } });
        }
        return finishTurn();
      }
      if (message === "big") {
        emit({ type: "tool_execution_start", toolCallId: "call-big", toolName: "mcp__fashioncraft__edit", args: { blob: "x".repeat(40_000) } });
        emit({ type: "tool_execution_end", toolCallId: "call-big", toolName: "mcp__fashioncraft__edit", isError: false, result: { content: [{ type: "text", text: "ok" }] } });
        return finishTurn();
      }
      if (message === "tool") {
        emit({ type: "tool_execution_start", toolCallId: "call-1", toolName: "mcp__fashioncraft__scene_summary", args: { details: true } });
        emit({ type: "tool_execution_end", toolCallId: "call-1", toolName: "mcp__fashioncraft__scene_summary", isError: false,
          result: { content: [{ type: "text", text: "scene ok" }, { type: "image", data: "AAAA", mimeType: "image/png" }] } });
        emit({ type: "tool_execution_start", toolCallId: "call-2", toolName: "read_text", args: { path: "notes.txt" } });
        emit({ type: "tool_execution_end", toolCallId: "call-2", toolName: "read_text", isError: false, result: { content: [{ type: "text", text: "line 1" }] } });
        emit({ type: "message_update", assistantMessageEvent: { type: "text_delta", delta: "Done." } });
        return finishTurn();
      }
      emit({ type: "message_update", assistantMessageEvent: { type: "thinking_delta", delta: "Thinking about it." } });
      emit({ type: "message_update", assistantMessageEvent: { type: "text_delta", delta: "Hello from fixture." } });
      return finishTurn();
    }
    case "steer":
      steered += 1;
      return ok({ disposition: "queued" });
    case "clear_queue":
      cleared = true;
      return ok({ steering: [], followUp: [] });
    case "abort":
      if (rejectAbort || !cleared) {
        emit({ type: "response", command: "abort", id: r.id, success: false, error: "abort refused" });
        emit({ type: "message_end", message: { role: "assistant", stopReason: "error", errorMessage: "provider interrupted" } });
        return emit({ type: "agent_settled", aborted: false });
      }
      emit({ type: "agent_settled", aborted: true });
      return ok();
    default:
      return ok({});
  }
}

let buf = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buf += chunk;
  let i;
  while ((i = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, i);
    buf = buf.slice(i + 1);
    if (!line.trim()) continue;
    let r;
    try { r = JSON.parse(line); } catch { continue; }
    if (record) { try { fs.appendFileSync(`${record}.commands.jsonl`, JSON.stringify(r) + "\n"); } catch { /* ignore */ } }
    handle(r);
  }
});
process.stdin.on("end", () => { if (record) { /* keep */ } process.exit(0); });
