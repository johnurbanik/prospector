// Translate small arithmetic comparisons to the same read-only Rust kernel as MCP.
// No shell, dynamic evaluation, file access or workspace input from the model.
import { execFile } from "node:child_process";

const ops = { "<=": "le", "<": "lt", ">=": "ge", ">": "gt", "=": "eq", "==": "eq" };
const binary = { "+": "add", "-": "sub", "*": "mul", "/": "div" };
const syntax = "Give one numeric comparison per line, e.g. (90-4)*220 >= 9600+78*120. Use explicit products and common units.";

export function translate(line) {
  const tokens = line.match(/\d+(?:\.\d+)?|<=|>=|==|\S/g) || [];
  if (!tokens.length || tokens.length > 64 || line.length > 512) throw Error(syntax);
  let i = 0;
  const facts = [];
  function expr(priority = 0) {
    const token = tokens[i++];
    let left;
    if (token === "(") {
      left = expr();
      if (tokens[i++] !== ")") throw Error(syntax);
    } else {
      if (!/^\d+(?:\.\d+)?$/.test(token)) throw Error(syntax);
      const value = Number(token);
      if (token.replace(/^0+|\./g, "").length > 15 || !Number.isFinite(value) ||
          (value === 0 && /[1-9]/.test(token))) throw Error("Use smaller numbers or rescale first.");
      const id = "n" + facts.length;
      facts.push({ id, value, unit: "1", kind: "supplied", quality: "exact",
        text: id + " = " + token, quote: line, source: "Proposed numeric scenario" });
      left = { fact: id };
    }
    while (Object.hasOwn(binary, tokens[i])) {
      const precedence = "+-".includes(tokens[i]) ? 1 : 2;
      if (precedence <= priority) break;
      const op = tokens[i++];
      left = { [binary[op]]: [left, expr(precedence)] };
    }
    return left;
  }
  const left = expr();
  const op = ops[tokens[i++]];
  if (!op) throw Error(syntax);
  const right = expr();
  if (i !== tokens.length) throw Error(syntax);
  return { rule: { kind: "compare", left, op, right }, facts };
}

function local(action, input, signal) {
  return new Promise((resolve, reject) => {
    const child = execFile(process.env.PROSPECTOR_BIN || "prospector",
      ["decision", action, "--json", "-"], { signal, windowsHide: true, timeout: 5000, maxBuffer: 1024 * 1024 },
      (error, stdout) => {
        try {
          const data = JSON.parse(stdout);
          if (error || data.error) return reject(Error(data.error || "Check failed"));
          resolve(data);
        } catch { reject(Error("Check unavailable. Verify the Prospector executable.")); }
      });
    child.stdin.on("error", reject);
    child.stdin.end(JSON.stringify(input));
  });
}

export async function autoModel(text, run = local) {
  if (text.length > 4096 || !/\d.*\d/s.test(text) ||
      !/\b(?:limit|budget|fit|fits|under|within|maximum|capacity)\b/i.test(text)) return "";
  try {
    const result = await run("model", { text });
    if (result.matched && result.checks?.length) {
      return "Local calculation for this message only. Check omitted costs. " +
        result.checks.map(c => c.summary).join(" ");
    }
  } catch { /* A missing binary must not prevent an ordinary conversation. */ }
  return "";
}

export const checkTool = {
  name: "prospect_check",
  label: "Check arithmetic",
  description: "Check up to six numeric comparisons locally, including alternative cases and boundaries. " + syntax,
  parameters: { type: "object", additionalProperties: false,
    properties: { lines: { type: "string", description: "Numeric comparisons separated by newlines. Operators + - * / ( ) <= >= < > =. Use 0-5 for negative five." } },
    required: ["lines"] },
  async execute(_id, { lines }, signal) {
    if (typeof lines !== "string" || lines.length > 3200) throw Error(syntax);
    const rows = lines.split(/[\n;]/).map(s => s.trim()).filter(Boolean);
    if (!rows.length || rows.length > 6) throw Error("Supply one to six comparisons.");
    const results = [];
    for (const line of rows) {
      if (signal?.aborted) throw Error("Cancelled");
      try {
        const { result } = await local("compare", translate(line), signal);
        results.push({ line, status: result.status, summary: result.summary, ...result.detail });
      } catch (error) {
        results.push({ line, status: "unchecked", repair: error.message });
      }
    }
    const scope = "Arithmetic for proposed numbers only. Verify units, sources, rounding and omitted cases separately. Repair unchecked lines once.";
    return { content: [{ type: "text", text: JSON.stringify({ scope, results }) }], details: { results } };
  },
};
