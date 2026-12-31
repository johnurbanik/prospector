import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { install, decide } from "./capture.mjs";

const first = { workspace_id: "a".repeat(32), revision: 1, focus: "pi-notes" };
const answer = content => ({ role: "assistant", stopReason: "stop", content: [{ type: "text", text: content }] });

function harness(save, entries = [], id = "chat", persistent = true, tools = ["read"]) {
  const hooks = {}, notices = [];
  const ctx = {
    sessionManager: {
      getSessionId: () => id, getSessionFile: () => persistent ? "pi.jsonl" : undefined,
      getEntries: () => entries, getBranch: () => entries,
      getEntry: key => entries.find(entry => entry.id === key),
    },
    hasUI: true, ui: { setStatus() {}, notify: value => notices.push(value) },
  };
  install({
    getActiveTools: () => tools,
    on: (name, fn) => { hooks[name] = fn; },
    registerCommand: (name, spec) => { hooks[name] = spec.handler; },
    appendEntry: (customType, data) => entries.push({ type: "custom", customType, data }),
  }, save);
  hooks.session_start({}, ctx);
  function turn(prompt, ...replies) {
    const policy = hooks.before_agent_start({ messageType: "user", prompt, systemPrompt: "original" });
    const messages = [{ role: "system" }, { role: "user", content: prompt }, ...replies];
    for (const message of messages) entries.push({ type: "message", message, id: String(entries.length) });
    assert.equal(hooks.agent_end({ messages }, ctx), undefined);
    return policy.systemPrompt;
  }
  function retry(message) {
    entries.push({ type: "message", message, id: String(entries.length) });
    hooks.agent_end({ messages: [message] }, ctx);
  }
  return { entries, notices, hooks, turn, retry, close: hooks.session_shutdown,
    status: async () => { await hooks["prospector-status"]("", ctx); return notices.at(-1); } };
}

test("routes material limits, uncertainty, sources and owner actions away from automatic notes", async () => {
  const calls = [];
  const chat = harness(request => calls.push(request));
  for (const prompt of ["Can we fit 7 MiB under 8 MiB?", "Unsure which trade-off matters"]) {
    const policy = chat.turn(prompt, answer("A"));
    assert.match(policy, /model with text.*compare.*verbatim quote/);
    assert.doesNotMatch(policy, /Pi read is available/);
  }
  for (const prompt of ["Cite the evidence", "Should we use SQLite?"]) {
    assert.match(chat.turn(prompt, answer("B")), /inspect.*investigate.*Pi read is available.*exact quote/);
  }
  for (const prompt of ["Commit to B", "Save this", "I choose A", "Let's go with B"]) {
    assert.match(chat.turn(prompt, answer("OK")), /synchronous Prospector/);
  }
  const policy = chat.turn("Private, verify this", answer("A"));
  assert.match(policy, /Do not persist.*temporary:true/);
  assert.doesNotMatch(policy, /workspace_id/);
  await chat.close();
  assert.equal(calls.length, 0);
  assert.match(harness(assert.fail, [], "new", true, []).turn("Cite sources", answer("A")), /Pi read is unavailable/);
});

test("validates evidence reads without artificial count caps and cites successful text using actual line counts", () => {
  const hooks = harness(assert.fail).hooks;
  const start = prompt => hooks.before_agent_start({ messageType: "user", prompt, systemPrompt: "" });
  start("Which database should I choose?");
  const event = { toolName: "read", input: { path: "docs/spec.md", offset: 8, limit: 700 } };
  assert.equal(hooks.tool_call(event), undefined);
  assert.equal(event.input.limit, 700);
  const content = [{ type: "text", text: "one\ntwo" }];
  const cite = (extra = {}) => hooks.tool_result({ ...event, content, ...extra });
  assert.match(cite().content.at(-1).text, /docs\/spec.md#L8-L9/);
  assert.equal(cite({ isError: true }), undefined);
  assert.equal(cite({ details: { truncation: {} } }), undefined);
  assert.equal(cite({ content: [{ type: "image" }] }), undefined);
  // Invalid offset or limit is still rejected, while arbitrary valid read counts succeed.
  assert.equal(hooks.tool_call({ toolName: "read", input: { limit: -1 } }).block, true);
  assert.equal(hooks.tool_call({ toolName: "read", input: { offset: 0 } }).block, true);
  for (let i = 0; i < 20; i++) {
    assert.equal(hooks.tool_call(event), undefined);
    assert.match(cite().content.at(-1).text, /docs\/spec.md#L8-L9/);
  }
  start("How do I start?");
  event.input.limit = 500;
  assert.equal(hooks.tool_call(event), undefined);
  assert.equal(event.input.limit, 500);
  assert.equal(cite(), undefined);
});

test("returns before CLI completion, serializes and drains writes, isolates forks", async () => {
  const gate = Promise.withResolvers(), calls = [];
  const chat = harness(request => {
    calls.push(request);
    return calls.length === 1 ? gate.promise : { ...first, revision: 2 };
  });
  assert.match(chat.turn("Choose", answer("A")), /original.*automatic conversation capture/s);
  chat.turn("Why?", answer("Costs less"));
  assert.match(await chat.status(), /2 pending/);
  assert.equal(calls.length, 1);
  const closing = chat.close();
  gate.resolve(first);
  await closing;
  assert.equal(calls[1].revision, 1);
  assert.equal(calls[1].workspace_id, first.workspace_id);
  assert.match(await chat.status(), /r2.*0 pending/);
  const fork = harness(request => { calls.push(request); return first; }, chat.entries, "new");
  fork.turn("Fork", answer("B"));
  await fork.close();
  assert.equal(calls[2].workspace_id, undefined);
});

test("replays interrupted writes with identical operation and body, never reports invalid receipts", async () => {
  const calls = [];
  const start = harness(request => { calls.push(request); return {}; });
  start.turn("Choose", answer("A"));
  await start.close();
  assert.match(await start.status(), /no confirmed save.*1 pending/);
  const resume = harness(request => { calls.push(request); return first; }, structuredClone(start.entries));
  await resume.close();
  assert.deepEqual(calls[1], calls[0]);
  assert.match(await resume.status(), /r1.*0 pending/);
});

test("a conflicting revision holds later writes and retains the confirmed handle", async () => {
  const calls = [];
  const chat = harness(request => {
    calls.push(request);
    return calls.length === 1 ? first : { ...first, revision: 3 };
  });
  chat.turn("Choose", answer("A"));
  chat.turn("Why?", answer("Costs less"));
  chat.turn("Alternative?", answer("B"));
  await chat.close();
  assert.equal(calls.length, 2);
  assert.match(await chat.status(), /r1.*2 pending.*unconfirmed/);
});

test("allows read evidence and excludes thinking, tool output, skill body and action turns", async () => {
  const calls = [];
  const chat = harness(request => { calls.push(request); return first; });
  for (const name of ["bash", "prospect_decision", "read"]) {
    chat.turn('<skill name="prospector" location="path">private</skill>\n\nChoose',
      { role: "assistant", content: [{ type: "toolCall", name }] },
      { role: "toolResult", toolName: name, content: "ignored" },
      { ...answer("A"), content: [{ type: "thinking", thinking: "ignored" }, ...answer("A").content] });
  }
  await chat.close();
  assert.deepEqual(calls.map(request => request.patch), [{ objective: "Choose", recommendation: "A" }]);
});

test("skips aborted, ephemeral, private and credential turns, preserves opt-out on resume", async () => {
  const calls = [];
  for (const prompt of ["temporary", "private", "don't save", "api_key=abc"]) {
    const chat = harness(request => calls.push(request));
    chat.turn("Try", { ...answer("partial"), stopReason: "aborted" });
    assert.match(chat.turn(prompt, answer("B")), /Do not persist/);
    await chat.close();
    const resumed = harness(request => calls.push(request), chat.entries);
    resumed.turn("Another", answer("C"));
    await resumed.close();
  }
  const ephemeral = harness(request => calls.push(request), [], "temp", false);
  ephemeral.turn("Choose", answer("A"));
  await ephemeral.close();
  assert.equal(calls.length, 0);
});

test("automatic provider retries save only the eventual reply and original prompt", async () => {
  const calls = [];
  const chat = harness(request => { calls.push(request); return first; });
  const failure = { ...answer("discard"), stopReason: "error" };
  chat.turn("Choose", failure);
  chat.retry(failure);
  assert.equal(calls.length, 0);
  chat.retry(answer("A"));
  await chat.close();
  assert.deepEqual(calls.map(r => r.patch), [{ objective: "Choose", recommendation: "A" }]);
});

test("real CLI retries a lost first receipt and appends one more revision",
  { skip: !process.env.PROSPECTOR_BIN }, async () => {
    process.env.PROSPECTOR_WORKSPACES = mkdtempSync(join(tmpdir(), "pi-capture-"));
    const chat = harness(async request => { await decide(request); throw Error("lost reply"); });
    chat.turn("How?", answer("A"));
    await chat.close();
    const receipts = [];
    const resumed = harness(async request => {
      const receipt = await decide(request);
      receipts.push(receipt);
      return receipt;
    }, chat.entries);
    resumed.turn("Why?", answer("B"));
    await resumed.close();
    assert.deepEqual(receipts.map(r => [r.revision, r.replayed]), [[1, true], [2, false]]);
    assert.match(await resumed.status(), /r2.*0 pending/);
  });
