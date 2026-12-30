import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { autoModel, checkTool, optionsTool } from "./check.mjs";
import { route, guidance, citeRead } from "./routing.mjs";

const journal = "prospector.capture.v1";
const reads = new Set(["read", "grep", "ls", "find"]);
const privacy = /\b(?:temporary|private|incognito|off[- ]the[- ]record|no[- ]?(?:save|saving|logging|storage|persistence)|(?:not|don['’]t|never)\s+(?:save|record|log|store|persist|remember|retain))\b/i;
const credentials = /\b(?:password|secret|api[-_ ]?key|access[-_ ]?token|bearer|credentials?)\b|(?:sk-|ghp_|github_pat_)[\w-]{12,}/i;
const sensitive = value => privacy.test(value) || credentials.test(value);

function text(message) {
  return typeof message.content === "string" ? message.content :
    message.content.filter(part => part.type === "text").map(part => part.text).join("\n");
}

function question(message) {
  // Pi expands /skill:prospector before before_agent_start.
  return text(message).replace(/^<skill name="prospector" [^>]*>[\s\S]*?<\/skill>\s*/, "");
}

function eligible(messages) {
  const [first] = messages;
  const last = messages.at(-1);
  return first?.role === "user" && last.role === "assistant" && last.stopReason === "stop"
    && !first.content.some?.(part => part.type !== "text")
    && messages.slice(1).every(message => {
      if (message.role === "toolResult") return reads.has(message.toolName) && !message.isError;
      if (message.role !== "assistant") return false;
      return message.content.every(part => part.type === "text" || part.type === "thinking"
        || (message !== last && part.type === "toolCall" && reads.has(part.name)));
    });
}

export function decide(request) {
  return new Promise((resolve, reject) => {
    const child = execFile(process.env.PROSPECTOR_BIN || "prospector",
      ["decision", "decide", "--json", "-"],
      { windowsHide: true, timeout: 15000, maxBuffer: 4 * 1024 * 1024 },
      (error, stdout) => {
        if (error) return reject(error);
        try { resolve(JSON.parse(stdout)); } catch (err) { reject(err); }
      });
    child.stdin.on("error", reject);
    child.stdin.end(JSON.stringify(request));
  });
}

// Pi persists custom entries alongside the messages, outside model context.
// A fork copies entries but gets a new session ID and its own workspace.
function open(pi, ctx, save) {
  const session = ctx.sessionManager;
  const id = session.getSessionId();
  const pending = new Map();
  let receipt, paused = !session.getSessionFile(), running, failed = false;

  function apply(data) {
    if (data.session !== id) return;
    if (data.paused) paused = true;
    else if (data.receipt) {
      pending.delete(data.operation);
      const { workspace_id, revision } = data.receipt;
      receipt = { workspace_id, revision };
    } else pending.set(data.operation, data);
  }
  for (const entry of session.getEntries()) {
    if (entry.type === "custom" && entry.customType === journal) apply(entry.data);
  }
  function record(data) {
    if (session.getSessionId() !== id) throw new Error("Session changed");
    data.session = id;
    pi.appendEntry(journal, data);
    apply(data);
  }
  function status() {
    const saved = receipt ? receipt.workspace_id + " r" + receipt.revision : "no confirmed save";
    return "Prospector notes • " + saved + " • " + pending.size + " pending" +
      (failed ? " (save unconfirmed, retry on resume)" : "") + (paused ? " • capture off" : "");
  }
  function display() {
    if (ctx.hasUI) ctx.ui.setStatus("prospector", status());
  }
  function warn(message) {
    if (ctx.hasUI) ctx.ui.notify(message, "warning");
    else console.error(message);
  }
  async function drain() {
    for (const item of pending.values()) {
      const user = session.getEntry(item.user).message;
      const assistant = session.getEntry(item.assistant).message;
      if (!eligible([user, assistant])) throw new Error("Invalid queued messages");
      const prompt = question(user);
      const answer = text(assistant);
      if (sensitive(prompt) || sensitive(answer)) throw new Error("Sensitive queued messages");
      const result = await save({
        operation_id: item.operation, response_format: "turn", decision_id: "pi-notes",
        ...receipt, patch: { objective: prompt, recommendation: answer },
      });
      const { workspace_id, revision } = result;
      if (!/^[0-9a-f]{32}$/.test(workspace_id) || result.focus !== "pi-notes"
        || (receipt && workspace_id !== receipt.workspace_id)
        || revision !== (receipt?.revision ?? 0) + 1) throw new Error("Unexpected receipt");
      record({ operation: item.operation, receipt: { workspace_id, revision } });
      failed = false;
      display();
    }
  }
  function start() {
    display();
    if (running || !pending.size) return;
    running = drain().catch(() => {
      failed = true;
      warn("Prospector save unconfirmed. Check the binary and workspace revision. " + status());
      display();
    }).finally(() => { running = undefined; });
  }
  function pause() {
    if (!paused) {
      paused = true;
      record({ paused: true });
      display();
    }
  }
  start();
  return {
    status, pause, isPaused: () => paused, wait: () => running,
    capture(messages, plan) {
      const turn = messages.filter(message => message.role !== "system");
      if (paused || !eligible(turn)) return;
      const prompt = question(turn[0]), answer = text(turn.at(-1));
      if (sensitive(prompt) || sensitive(answer)) return pause();
      if (!plan.notes || !route(prompt).notes) return;
      if (!prompt.trim() || !answer.trim() || /^[/!<]/.test(prompt)) return;
      if ([prompt, answer].some(value => Buffer.byteLength(value) > 16384)) {
        return warn("Prospector skipped an oversized turn (16 KiB per message).");
      }
      const entries = session.getBranch().filter(entry => entry.type === "message");
      const user = entries.findLast(entry => entry.message === turn[0]);
      const assistant = entries.findLast(entry => entry.message === turn.at(-1));
      if (!user || !assistant) return warn("Prospector could not locate this turn. Nothing queued.");
      record({ operation: randomUUID(), user: user.id, assistant: assistant.id });
      start();
    },
  };
}

export function install(pi, save = decide) {
  pi.registerTool?.(checkTool);
  pi.registerTool?.(optionsTool);
  let chat, active = false, previous = [], plan, readCount;
  pi.on("session_start", (_, ctx) => { chat = open(pi, ctx, save); });
  pi.on("before_agent_start", event => {
    previous = [];
    active = event.messageType === "user" && !event.images?.length;
    if (!active) return;
    const prompt = question({ content: event.prompt });
    if (sensitive(prompt)) chat.pause();
    plan = route(prompt);
    readCount = 0;
    const tools = pi.getActiveTools();
    const check = tools.includes("prospect_check");
    const systemPrompt = event.systemPrompt + "\n\n" + guidance(plan, chat.isPaused(), tools.includes("read"), check, tools.includes("prospect_options"));
    if (check && plan.careful && !sensitive(prompt)) {
      return autoModel(prompt).then(result => ({ systemPrompt: result ? systemPrompt + "\n" + result : systemPrompt }));
    }
    return { systemPrompt };
  });
  pi.on("tool_call", event => {
    if (active && event.toolName === "mcp__prospector__prospect_decision" &&
        event.input.action === "compare" && typeof event.input.text === "string") {
      return { block: true, reason: "Compare needs a structured rule and facts, or a menu. Use prospect_check if available for numeric inequalities. For a complete capacity sentence use model with text only." };
    }
    if (!active || !plan.sources || event.toolName !== "read") return;
    if (++readCount > 3) return { block: true, reason: "Source lookup limit reached. Report any remaining uncertainty." };
    const { offset = 1, limit = 100 } = event.input;
    if (!Number.isSafeInteger(offset) || offset < 1 || !Number.isSafeInteger(limit) || limit < 1) {
      return { block: true, reason: "Provide a positive integer offset and limit." };
    }
    event.input.limit = Math.min(limit, 100);
  });
  pi.on("tool_result", event => {
    if (active && plan.sources && event.toolName === "read") return citeRead(event);
  });
  pi.on("agent_end", event => {
    if (!active) return;
    // Pi emits agent_end for each failed attempt. Automatic retries omit
    // the original user message and don't run before_agent_start again.
    const messages = previous.concat(event.messages);
    const last = messages.at(-1);
    if (last?.role === "assistant" && last.stopReason === "error") {
      previous = messages.slice(0, -1);
      return;
    }
    previous = [];
    active = false;
    chat.capture(messages, plan);
  });
  pi.on("session_shutdown", async () => {
    active = false;
    previous = [];
    await chat?.wait();
  });
  pi.registerCommand("prospector-status", {
    description: "Show local Prospector conversation saves",
    handler: async (_, ctx) => ctx.ui.notify(chat.status(), "info"),
  });
}
