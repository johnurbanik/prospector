// Translate small arithmetic comparisons to the same read-only Rust kernel as MCP.
// No shell, dynamic evaluation, file access or workspace input from the model.
import { execFile } from "node:child_process";

const ops = { "<=": "le", "<": "lt", ">=": "ge", ">": "gt", "=": "eq", "==": "eq" };
const binary = { "+": "add", "-": "sub", "*": "mul", "/": "div" };
const syntax = "Give one numeric comparison per line, e.g. (90-4)*220 >= 9600+78*120. Use explicit products and common units.";

export function translate(line) {
  const tokens = line.match(/\d+(?:\.\d+)?|\.\d+|<=|>=|==|\S/g) || [];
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
      if (!/^(?:\d+|\d*\.\d+)$/.test(token)) throw Error(syntax);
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

// Every row belongs to a group. A zero vector must be explicit for a skip option.
export function menuInput({ columns, target, rows, fixed, banned = [], locked = [], maximize = false }) {
  const fields = text => text.trim().split(/[\s,]+/);
  const vector = cells => cells.map(cell => {
    if (!/^\d+$/.test(cell) || !Number.isSafeInteger(Number(cell)))
      throw Error("All costs and limits must be exact nonnegative integers. Rescale every row together.");
    return Number(cell);
  });
  const units = [], caps = [], groups = new Map(), seen = new Set();
  for (const field of fields(columns)) {
    const pair = field.split("=");
    if (pair.length !== 2 || !pair[0]) throw Error("List each column as name=limit or name=* for uncapped.");
    units.push(pair[0]);
    caps.push(pair[1] === "*" ? Number.MAX_SAFE_INTEGER : vector([pair[1]])[0]);
  }
  for (const row of rows) {
    const [group, id, ...costs] = fields(row);
    if (!group || !id || costs.length !== units.length || seen.has(id))
      throw Error("Use one group name, a globally unique option name, then a cost per column. Check row " + row);
    seen.add(id);
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group).push([id, vector(costs)]);
  }
  return { evidence: "exact_additive", units, caps, target,
    fixed: fixed === undefined ? units.map(() => 0) : vector(fields(fixed)),
    groups: [...groups.values()].map(group => Object.fromEntries(group)),
    banned: banned.map(fields), locked, maximize_within_limit: maximize };
}

const strings = { type: "array", items: { type: "string" } };
// Ask the same verified minimizer what one resource must cost to strictly
// beat the incumbent. Other caps, bans, base amounts and locks stay active.
function strictImprovement(menu, winner) {
  const j = menu.units.indexOf(menu.target);
  const next = winner.totals[j] + (menu.maximize_within_limit ? 1 : -1);
  if (next < 0 || next > menu.caps[j]) return null;
  if (!menu.maximize_within_limit) {
    return { ...menu, caps: menu.caps.map((c, i) => i === j ? next : c) };
  }
  // A minimum reward becomes a maximum shortfall from per-group maxima.
  // Keep the original reward column so its upper limit still applies.
  const peaks = menu.groups.map(group => Math.max(...Object.values(group).map(v => v[j])));
  const ceiling = peaks.reduce((a, b) => a + b, menu.fixed[j]);
  if (!Number.isSafeInteger(ceiling) || menu.units.length === 8) return undefined;
  if (ceiling < next) return null;
  let label = "shortfall";
  while (menu.units.includes(label)) label += "1";
  return { ...menu, maximize_within_limit: false,
    units: [...menu.units, label], caps: [...menu.caps, ceiling - next], fixed: [...menu.fixed, 0],
    groups: menu.groups.map((g, i) => Object.fromEntries(Object.entries(g).map(
      ([id, values]) => [id, [...values, peaks[i] - values[j]]]))) };
}

async function sensitivity(menu, winner, signal) {
  if (!winner || winner.increase) return { skipped: "No feasible winner." };
  const better = strictImprovement(menu, winner);
  if (better === null) return { impossible: "No strict improvement within the objective bounds." };
  if (!better) return { skipped: "Cannot represent a lower bound in the available columns or precision." };
  const targets = menu.units.filter((u, i) => u !== menu.target && menu.caps[i] < Number.MAX_SAFE_INTEGER);
  const flips = [];
  for (const target of targets.slice(0, 3)) {
    if (signal?.aborted) throw Error("Cancelled");
    try {
      const { result } = await local("compare", {menu: {...better, target}}, signal);
      const best = result.outcome.best;
      if (!best) {
        flips.push({ target, firstBetter: null });
        continue;
      }
      // A minimum relaxation can admit several designs. Rank them again by
      // the original objective instead of returning an arbitrary threshold tie.
      const j = menu.units.indexOf(target);
      const caps = menu.caps.map((cap, i) => i === j ? best.at : cap);
      const { result: ranked } = await local("compare", {menu: {...menu, caps}}, signal);
      const plan = ranked.outcome.best;
      const improves = plan && (menu.maximize_within_limit ? plan.at > winner.at : plan.at < winner.at);
      if (!improves || plan.increase || plan.totals[j] !== best.at) {
        flips.push({ target, unchecked: true });
        continue;
      }
      flips.push({ target, firstBetter: { ...best, options: plan.options, totals: plan.totals },
        objectiveAtThreshold: plan.at });
    } catch {
      flips.push({ target, unchecked: true });
    }
  }
  return { flips, omitted: Math.max(0, targets.length - flips.length) };
}

export const optionsTool = {
  name: "prospect_options",
  label: "Verify all combinations",
  description: 'Find the best, alternatives and minimum single-cap relaxations for a strict improvement. One option per additive group. Example {"columns":"cost=* time=9","target":"cost","rows":["chip A 4 6","chip B 7 3","bus X 2 4","bus Y 3 2"],"banned":["B X"]}. Lowest target wins unless maximize is true. Include explicit zero-cost skips if optional. Use common integer scales.',
  parameters: { type: "object", additionalProperties: false, required: ["columns","target","rows"],
    properties: {
      columns: {type:"string", description:"Column names and inclusive ceilings, separated by spaces. * means uncapped."},
      target: {type:"string", description:"One column name."},
      rows: {...strings, maxItems:64, description:"Each row is group, unique option ID, then costs in column order."},
      fixed: {type:"string", description:"Base amounts in column order, default all zero."},
      banned: {...strings, description:"Incompatible pairs of option IDs separated by a space."},
      locked: {...strings, description:"Required option IDs."},
      maximize: {type:"boolean"},
    } },
  async execute(_id, fields, signal) {
    const menu = menuInput(fields);
    const { result } = await local("compare", {menu}, signal);
    const winner = result.outcome.best;
    const rivals = [];
    // Excluding each winning choice in turn covers every distinct alternative.
    // Keep the number of extra Rust calls bounded and disclose partial coverage.
    const changes = winner?.options.filter(id => !menu.locked.includes(id) &&
      menu.groups.some(group => Object.hasOwn(group, id) && Object.keys(group).length > 1)) || [];
    const exclusionBudget = 8;
    for (const id of changes.slice(0, exclusionBudget)) {
      if (signal?.aborted) throw Error("Cancelled");
      const reduced = { ...menu, groups: menu.groups.map(g =>
        Object.fromEntries(Object.entries(g).filter(([name]) => name !== id))),
        banned: menu.banned.filter(pair => !pair.includes(id)) };
      try {
        const { result: other } = await local("compare", {menu: reduced}, signal);
        rivals.push({ excluded: id, outcome: other.outcome });
      } catch {
        rivals.push({ excluded: id, unchecked: true });
      }
    }
    // Give the reader a short bound they can check even without the solver.
    const index = menu.units.indexOf(menu.target);
    const extreme = menu.maximize_within_limit ? Math.max : Math.min;
    const independent = menu.groups.map(group => extreme(...Object.values(group).map(v => v[index])));
    const objectiveBound = { base: menu.fixed[index], independent, direction: menu.maximize_within_limit ? "upper" : "lower" };
    const details = { ...result, rivals, objectiveBound, omittedExclusions: Math.max(0, changes.length - exclusionBudget),
      sensitivity: await sensitivity(menu, winner, signal) };
    const scope = "Only listed inputs. Check each cap and any required increase. The objective bound uses the best individual contribution of every group, ignoring all constraints. If no exclusions are omitted or unchecked, every alternative misses at least one winning option, so the best feasible exclusion is the fallback. Give the exclusion bounds by name. Each sensitivity flip relaxes only its named cap, then reoptimizes the original objective there. A null firstBetter means that cap alone cannot admit a strictly better plan. Resolve ties against the stated secondary objective separately.";
    return { content: [{ type: "text", text: JSON.stringify({scope,...details}) }], details };
  }
};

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
