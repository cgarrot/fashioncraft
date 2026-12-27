import { test } from "node:test";
import assert from "node:assert/strict";
import { PassThrough, Readable } from "node:stream";
import { promptUntilSettled, records, Requests } from "../acp/pi-rpc.mjs";

test("LF-only frames tolerate split UTF-8, U+2028/U+2029 and several records per chunk", async () => {
  const data = Buffer.from('noise\n{"s":"é\u2028next\u2029"}\r\n{"n":2}\n{"bad"');
  const chunks = [data.subarray(0, 13), data.subarray(13, 17), data.subarray(17)];
  assert.deepEqual(await Array.fromAsync(records(Readable.from(chunks))), [{ s: "é\u2028next\u2029" }, { n: 2 }]);
});

test("out-of-order responses with identical commands are matched by id", async () => {
  const pipe = new PassThrough();
  const rpc = new Requests(pipe);
  const a = rpc.send("get_state"), b = rpc.send("get_state");
  const [first, second] = pipe.read().toString().trim().split("\n").map(JSON.parse);
  assert.equal(rpc.receive({ id: first.id, command: "prompt" }), false);
  assert.equal(rpc.receive({ id: second.id, command: "get_state", data: 2 }), true);
  assert.equal(rpc.receive({ id: first.id, command: "get_state", data: 1 }), true);
  assert.deepEqual((await Promise.all([a, b])).map((r) => r.data), [1, 2]);
  assert.equal(rpc.receive({ id: first.id, command: "get_state" }), false);
});

test("exit and missing acknowledgement drain pending requests", async () => {
  const rpc = new Requests(new PassThrough(), 15);
  assert.match((await rpc.send("prompt")).error, /acknowledge.*outcome is unknown/);
  const a = rpc.send("get_state"), b = rpc.send("switch_session");
  rpc.close("process ended");
  for (const result of await Promise.all([a, b, rpc.send("prompt")])) {
    assert.equal(result.success, false);
    assert.equal(result.error, "process ended");
  }
});

const end = (stopReason, errorMessage) => ({ type: "message_end", message: { role: "assistant", stopReason, errorMessage } });
const settled = { type: "agent_settled" };
async function turn(events, reply = { success: true, data: { disposition: "started" } }) {
  const listeners = new Set();
  const session = {
    prompts: 0,
    onEvent(fn) { listeners.add(fn); return () => listeners.delete(fn); },
    async rpc() {
      assert.equal(session.prompts, 1);
      // All events are deliberately delivered before the command promise resumes.
      for (const event of events) for (const fn of listeners) fn(event);
      return reply;
    },
  };
  const result = await promptUntilSettled(session, { message: "test" });
  assert.equal(session.prompts, 0);
  assert.equal(listeners.size, 0);
  return result;
}

test("accepted is not finished; keep final failures, not retried failures", async () => {
  assert.deepEqual(await turn([end("error", "provider unavailable"), settled]), { stopReason: "error", error: "provider unavailable" });
  assert.equal((await turn([end("error", "temporary"), { type: "agent_end" }, end("stop"), settled])).stopReason, "end_turn");
  assert.equal((await turn([{ type: "auto_retry_end", success: false, finalError: "quota" }, settled])).error, "quota");
  assert.equal((await turn([{ type: "tool_execution_end", isError: true }, end("stop"), settled])).stopReason, "end_turn");
  assert.equal((await turn([{ ...settled, aborted: true }])).stopReason, "cancelled");
  assert.equal((await turn([{ type: "pi_exit" }])).stopReason, "error");
  assert.equal((await turn([end("length"), settled])).stopReason, "max_tokens");
  assert.equal((await turn([], { success: false, error: "refused" })).error, "refused");
  assert.equal((await turn([], { success: true, data: { disposition: "handled" } })).stopReason, "end_turn");
});
