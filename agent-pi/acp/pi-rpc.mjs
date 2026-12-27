// Pi RPC (JSONL over stdin/stdout): acknowledgements are keyed by request id, not by command or
// arrival order. Records are split on LF only (never `readline`, which also splits on U+2028 and
// U+2029, both valid inside JSON strings).
import { randomUUID } from "node:crypto";

/** Yield the JSON objects of a Pi RPC stdout stream; diagnostics that are not JSON are skipped. */
export async function* records(input) {
  let tail = "";
  input.setEncoding("utf8");
  for await (const chunk of input) {
    const lines = (tail + chunk).split("\n");
    tail = lines.pop();
    for (const line of lines) {
      if (!line.trimStart().startsWith("{")) continue;
      try { yield JSON.parse(line); } catch { /* a diagnostic is not a protocol frame */ }
    }
  }
  if (tail.trimStart().startsWith("{")) {
    try { yield JSON.parse(tail); } catch { /* interrupted last write */ }
  }
}

/** A readable one-line message from an RPC error, a thrown error, or nothing. */
export function diagnostic(error, fallback) {
  const text = typeof error === "string" ? error : error?.message;
  return typeof text === "string" && text.trim() ? text.trim() : fallback;
}

/** Commands sent to Pi, correlated by id; a missing acknowledgement is a failure, never a hang. */
export class Requests {
  #pending = new Map();
  #closed;
  constructor(stdin, timeoutMs = 60_000) {
    this.stdin = stdin;
    this.timeoutMs = timeoutMs;
    stdin.on("error", (error) => this.close(error.message));
  }
  send(type, params = {}) {
    const id = randomUUID();
    return new Promise((resolve) => {
      const finish = (response) => {
        const pending = this.#pending.get(id);
        if (!pending) return;
        clearTimeout(pending.timer);
        this.#pending.delete(id);
        resolve(response);
      };
      const fail = (error) => finish({ id, type: "response", command: type, success: false, error });
      const timer = setTimeout(
        () => fail(`Pi did not acknowledge ${type} within ${this.timeoutMs} ms; the outcome is unknown. Check the current state before retrying.`),
        this.timeoutMs,
      );
      this.#pending.set(id, { type, finish, fail, timer });
      if (this.#closed) return fail(this.#closed);
      try {
        this.stdin.write(JSON.stringify({ ...params, type, id }) + "\n", (error) => { if (error) fail(error.message); });
      } catch (error) { fail(error.message); }
    });
  }
  receive(response) {
    const pending = this.#pending.get(response.id);
    if (!pending || pending.type !== response.command) return false;
    pending.finish(response);
    return true;
  }
  close(reason) {
    this.#closed = reason || "Pi stopped";
    for (const request of this.#pending.values()) request.fail(this.#closed);
  }
}

/** A tool failure is recoverable. Only the last assistant result after any automatic retry
 * determines whether the turn failed. Never finish on agent_end alone: retries, compaction,
 * steering and follow-up work can still follow it. agent_settled is the final-idle signal. */
export function turnOutcome() {
  let failure, aborted = false, truncated = false;
  return (ev) => {
    if (ev.type === "message_end" && ev.message?.role === "assistant") {
      const m = ev.message;
      failure = m.stopReason === "error" ? diagnostic(m.errorMessage, "Pi: model request failed") : undefined;
      aborted = m.stopReason === "aborted";
      truncated = m.stopReason === "length";
    } else if (ev.type === "auto_retry_end" && !ev.success) {
      failure = diagnostic(ev.finalError, failure || "Pi: retries exhausted");
    } else if (ev.type === "pi_exit") {
      return { stopReason: "error", error: failure || ev.error || "Pi exited before the turn settled" };
    } else if (ev.type === "agent_settled") {
      if (aborted || ev.aborted) return { stopReason: "cancelled" };
      if (failure || ev.error) return { stopReason: "error", error: diagnostic(ev.error, failure) };
      return { stopReason: truncated ? "max_tokens" : "end_turn" };
    }
  };
}

/** Install the listener BEFORE writing the prompt: Pi may settle a short turn in the same chunk
 * as the acknowledgement. `disposition: "handled"` ends at once; long tool calls have no
 * artificial turn deadline. */
export async function promptUntilSettled(session, payload) {
  const outcome = turnOutcome();
  let finish;
  const settled = new Promise((resolve) => { finish = resolve; });
  const off = session.onEvent((ev) => {
    const result = outcome(ev);
    if (result) finish(result);
  });
  session.prompts += 1;
  try {
    const accepted = await session.rpc("prompt", payload);
    if (!accepted.success) return { stopReason: "error", error: diagnostic(accepted.error, "Pi refused the prompt") };
    if (accepted.data?.disposition === "handled") return { stopReason: "end_turn" };
    // Asking Pi to stop is not confirmation: abort can be refused or race a failure.
    return await settled;
  } finally {
    off();
    session.prompts -= 1;
  }
}
