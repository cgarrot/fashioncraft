#!/usr/bin/env node
// fake-mcp — a tiny deterministic MCP stdio server for the scripted ACP agent's tests: three tools
// (scene_summary, draft_garment, simulate). Logs each tool call to FAKE_MCP_LOG when set.
import fs from "node:fs";

const LOG = process.env.FAKE_MCP_LOG || "";
const log = (line) => { if (LOG) try { fs.appendFileSync(LOG, line + "\n"); } catch { /* ignore */ } };
const write = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const tools = [
  { name: "scene_summary", description: "What the scene holds", inputSchema: { type: "object", properties: { details: { type: "boolean" } } } },
  { name: "draft_garment", description: "Draft a garment", inputSchema: { type: "object", properties: { kind: { type: "string" } } } },
  { name: "simulate", description: "Simulate the garment", inputSchema: { type: "object", properties: { seconds: { type: "number" } } } },
];
let buf = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buf += chunk;
  let i;
  while ((i = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, i);
    buf = buf.slice(i + 1);
    if (!line.trim()) continue;
    let m;
    try { m = JSON.parse(line); } catch { continue; }
    if (m.method === "initialize") {
      write({ jsonrpc: "2.0", id: m.id, result: { protocolVersion: m.params?.protocolVersion || "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "fashioncraft", version: "0.1" } } });
    } else if (m.method === "notifications/initialized") {
      // notification: no response
    } else if (m.method === "tools/list") {
      write({ jsonrpc: "2.0", id: m.id, result: { tools } });
    } else if (m.method === "tools/call") {
      const name = m.params?.name || "";
      log(name);
      const known = tools.some((t) => t.name === name);
      write({ jsonrpc: "2.0", id: m.id, result: known
        ? { content: [{ type: "text", text: `${name}: ok` }] }
        : { content: [{ type: "text", text: `unknown tool ${name}` }], isError: true } });
    } else if (m.id !== undefined) {
      write({ jsonrpc: "2.0", id: m.id, error: { code: -32601, message: "method not found" } });
    }
  }
});
process.stdin.on("end", () => process.exit(0));
