// Translate small arithmetic comparisons to the same read-only Rust kernel as MCP.
// No shell, dynamic evaluation, file access or workspace input from the model.
import { execFile } from "node:child_process";

const ops = { "<=": "le", "<": "lt", ">=": "ge", ">": "gt", "=": "eq", "==": "eq" };
const binary = { "+": "add", "-": "sub", "*": "mul", "/": "div" };
const syntax = "Give one numeric comparison per line, e.g. margin: (90-4)*220 >= 9600+78*120. Supports optional labels, unary minus, explicit products and common units.";

export function translate(rawLine) {
  let label;
  let line = rawLine;
  const labeled = rawLine.match(/^([A-Za-z][A-Za-z0-9_ -]{0,47}):\s*(.+)$/);
  if (labeled) {
    label = labeled[1].trim();
    line = labeled[2].trim();
  }
  const tokens = line.match(/\d+(?:\.\d+)?|\.\d+|<=|>=|==|\S/g) || [];
  if (!tokens.length) throw Error(syntax);
  let i = 0;
  const facts = [];
  function pushFact(token, value) {
    const id = "n" + facts.length;
    facts.push({ id, value, unit: "1", kind: "supplied", quality: "exact",
      text: id + " = " + token, quote: rawLine, source: "Proposed numeric scenario" });
    return { fact: id };
  }
  function expr(priority = 0) {
    const token = tokens[i++];
    let left;
    if (token === "-") {
      left = { sub: [pushFact("0", 0), expr(3)] };
    } else if (token === "+") {
      left = expr(3);
    } else if (token === "(") {
      left = expr();
      if (tokens[i++] !== ")") throw Error(syntax);
    } else {
      if (!/^(?:\d+|\d*\.\d+)$/.test(token)) throw Error(syntax);
      const value = Number(token);
      if (token.replace(/^0+|\./g, "").length > 15 || !Number.isFinite(value) ||
          (value === 0 && /[1-9]/.test(token))) throw Error("Use smaller numbers or rescale first.");
      left = pushFact(token, value);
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
  return { rule: { kind: "compare", left, op, right }, facts, ...(label ? { label } : {}) };
}

function local(action, input, signal) {
  return new Promise((resolve, reject) => {
    const child = execFile(process.env.PROSPECTOR_BIN || "prospector",
      ["decision", action, "--json", "-"], { signal, windowsHide: true, timeout: 30000, maxBuffer: 16 * 1024 * 1024 },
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
  if (!/\d.*\d/s.test(text) ||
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

// Parse columns with optional lower-bound constraints (`name>=min`), upper caps
// (`name=limit` or `name<=limit`), or uncapped (`name=*`). Lower-bounded columns
// are translated losslessly via exact per-group complement into upper caps.
export function parseMenuWithMeta({ columns, target, rows, fixed, banned = [], locked = [], maximize = false }) {
  const fields = text => text.trim().split(/[\s,]+/);
  const vector = cells => cells.map(cell => {
    if (!/^\d+$/.test(cell) || !Number.isSafeInteger(Number(cell)))
      throw Error("All costs and limits must be exact nonnegative integers (bad value: " + cell + "). Rescale every row together.");
    return Number(cell);
  });
  const units = [], rawCaps = [], lowerBounds = [], groups = new Map(), seen = new Set();
  for (const field of fields(columns)) {
    const geMatch = field.match(/^([^=<>]+)>=(.+)$/);
    const leMatch = field.match(/^([^=<>]+)(?:<=|=)(.+)$/);
    if (geMatch) {
      const [, name, bound] = geMatch;
      if (!name) throw Error("List each column as name=limit, name>=min, or name=* for uncapped.");
      units.push(name);
      const minVal = vector([bound])[0];
      rawCaps.push(minVal);
      lowerBounds.push(minVal);
    } else if (leMatch) {
      const [, name, bound] = leMatch;
      if (!name) throw Error("List each column as name=limit, name>=min, or name=* for uncapped.");
      units.push(name);
      rawCaps.push(bound === "*" ? Number.MAX_SAFE_INTEGER : vector([bound])[0]);
      lowerBounds.push(null);
    } else {
      throw Error("List each column as name=limit, name>=min, or name=* for uncapped. Check column " + field);
    }
  }
  const targetIdx = units.indexOf(target);
  if (targetIdx === -1) throw Error("Target column '" + target + "' must appear in columns.");
  if (lowerBounds[targetIdx] !== null) {
    throw Error("Use name=* or name=limit for target column '" + target + "' (with maximize:true if higher is better).");
  }
  for (const row of rows) {
    const [group, id, ...costs] = fields(row);
    if (!group || !id || costs.length !== units.length || seen.has(id))
      throw Error("Use one group name, a globally unique option name, then a cost per column. Check row " + row);
    seen.add(id);
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group).push([id, vector(costs)]);
  }
  const rawFixed = fixed === undefined ? units.map(() => 0) : vector(fields(fixed));
  if (rawFixed.length !== units.length) {
    throw Error("Fixed base vector must have " + units.length + " entries matching columns.");
  }
  const groupList = [...groups.values()];
  // Compute complement ceilings for any lower-bounded (`>=`) column.
  const ceilings = units.map((_, c) => {
    if (lowerBounds[c] === null) return null;
    const peaks = groupList.map(g => Math.max(...g.map(([, v]) => v[c])));
    const maxTotal = peaks.reduce((a, b) => a + b, rawFixed[c]);
    if (!Number.isSafeInteger(maxTotal)) throw Error("Lower-bound column ceiling exceeds exact integer range.");
    return { peaks, maxTotal };
  });
  const caps = units.map((_, c) => {
    if (lowerBounds[c] === null) return rawCaps[c];
    const ceil = ceilings[c].maxTotal;
    if (lowerBounds[c] > ceil) {
      throw Error(`Lower bound ${units[c]}>=${lowerBounds[c]} is impossible: maximum attainable sum across all groups is ${ceil}.`);
    }
    return ceil - lowerBounds[c];
  });
  const solverFixed = units.map((_, c) => lowerBounds[c] === null ? rawFixed[c] : 0);
  const solverGroups = groupList.map((g, gi) => Object.fromEntries(g.map(([id, vals]) => [
    id,
    vals.map((v, c) => lowerBounds[c] === null ? v : ceilings[c].peaks[gi] - v),
  ])));
  const menu = {
    evidence: "exact_additive",
    units,
    caps,
    target,
    fixed: solverFixed,
    groups: solverGroups,
    banned: banned.map(fields),
    locked,
    maximize_within_limit: maximize,
  };
  return {
    menu,
    meta: {
      units,
      target,
      rawCaps,
      lowerBounds,
      ceilings,
      rawFixed,
      groupsCount: groupList.length,
      optionsCount: seen.size,
      bannedCount: banned.length,
      lockedCount: locked.length,
      direction: maximize ? "maximize" : "minimize",
    },
  };
}

export function menuInput(fields) {
  return parseMenuWithMeta(fields).menu;
}

function decodeTotals(totals, meta) {
  if (!totals) return totals;
  return totals.map((val, c) => meta.lowerBounds[c] === null ? val : meta.ceilings[c].maxTotal - val);
}

function decodePlan(plan, meta) {
  if (!plan) return plan;
  return { ...plan, totals: decodeTotals(plan.totals, meta) };
}

function decodeOutcome(outcome, meta) {
  if (!outcome) return outcome;
  if (outcome.kind === "exact") {
    return { ...outcome, best: decodePlan(outcome.best, meta) };
  }
  return outcome;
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
  if (!Number.isSafeInteger(ceiling)) return undefined;
  if (ceiling < next) return null;
  let label = "shortfall";
  while (menu.units.includes(label)) label += "1";
  return { ...menu, maximize_within_limit: false,
    units: [...menu.units, label], caps: [...menu.caps, ceiling - next], fixed: [...menu.fixed, 0],
    groups: menu.groups.map((g, i) => Object.fromEntries(Object.entries(g).map(
      ([id, values]) => [id, [...values, peaks[i] - values[j]]]))) };
}

async function sensitivity(menu, winner, meta, signal) {
  if (!winner || winner.increase) return { skipped: "No feasible winner." };
  const better = strictImprovement(menu, winner);
  if (better === null) return { impossible: "No strict improvement within the objective bounds." };
  if (!better) return { skipped: "Cannot represent a lower bound in the available columns or precision." };
  const targets = menu.units.filter((u, i) => u !== menu.target && menu.caps[i] < Number.MAX_SAFE_INTEGER);
  const flips = [];
  for (const target of targets) {
    if (signal?.aborted) throw Error("Cancelled");
    try {
      const { result } = await local("compare", {menu: {...better, target}}, signal);
      const best = result.outcome.best;
      if (!best) {
        flips.push({ target, direction: meta.lowerBounds[menu.units.indexOf(target)] !== null ? "lower_bound_relaxation" : "cap_increase", firstBetter: null });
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
      const isLower = meta.lowerBounds[j] !== null;
      const decoded = decodePlan({ ...best, options: plan.options, totals: plan.totals }, meta);
      flips.push({
        target,
        ...(isLower ? { relaxedMinTo: meta.lowerBounds[j] - best.increase, decrease: best.increase } : {}),
        firstBetter: decoded,
        objectiveAtThreshold: plan.at,
      });
    } catch {
      flips.push({ target, unchecked: true });
    }
  }
  return { flips, omitted: Math.max(0, targets.length - flips.length) };
}

export const optionsTool = {
  name: "prospect_options",
  label: "Verify all combinations",
  description: 'Find the best, alternatives and minimum single-constraint relaxations for a strict improvement. One option per additive group. Supports upper caps (time=9 or time<=9), minimum coverage bounds (d1>=2), and uncapped columns (cost=*). Example {"columns":"cost=* time=9","target":"cost","rows":["chip A 4 6","chip B 7 3","bus X 2 4","bus Y 3 2"],"banned":["B X"]}. Lowest target wins unless maximize is true. Include explicit zero-cost skips if optional. Use common integer scales.',
  parameters: { type: "object", additionalProperties: false, required: ["columns","target","rows"],
    properties: {
      columns: {type:"string", description:"Column names and inclusive bounds, separated by spaces. Use name=cap (<=), name>=min (>=), or name=* for uncapped."},
      target: {type:"string", description:"One column name."},
      rows: {...strings, description:"Each row is group, unique option ID, then costs in column order."},
      fixed: {type:"string", description:"Base amounts in column order, default all zero."},
      banned: {...strings, description:"Incompatible pairs of option IDs separated by a space."},
      locked: {...strings, description:"Required option IDs."},
      maximize: {type:"boolean"},
    } },
  async execute(_id, fields, signal) {
    const { menu, meta } = parseMenuWithMeta(fields);
    const { result } = await local("compare", {menu}, signal);
    const rawWinner = result.outcome.best;
    const rivals = [];
    // Excluding each winning choice in turn covers every distinct alternative.
    // Keep the number of extra Rust calls bounded and disclose partial coverage.
    const changes = rawWinner?.options.filter(id => !menu.locked.includes(id) &&
      menu.groups.some(group => Object.hasOwn(group, id) && Object.keys(group).length > 1)) || [];
    for (const id of changes) {
      if (signal?.aborted) throw Error("Cancelled");
      const reduced = { ...menu, groups: menu.groups.map(g =>
        Object.fromEntries(Object.entries(g).filter(([name]) => name !== id))),
        banned: menu.banned.filter(pair => !pair.includes(id)) };
      try {
        const { result: other } = await local("compare", {menu: reduced}, signal);
        rivals.push({ excluded: id, outcome: decodeOutcome(other.outcome, meta) });
      } catch {
        rivals.push({ excluded: id, unchecked: true });
      }
    }
    // Give the reader a short bound they can check even without the solver.
    const index = menu.units.indexOf(menu.target);
    const extreme = menu.maximize_within_limit ? Math.max : Math.min;
    const independent = menu.groups.map(group => extreme(...Object.values(group).map(v => v[index])));
    const objectiveBound = { base: menu.fixed[index], independent, direction: menu.maximize_within_limit ? "upper" : "lower" };
    const decodedResult = {
      ...result,
      caps: meta.rawCaps,
      outcome: decodeOutcome(result.outcome, meta),
      ...(result.range ? {
        range: {
          least: decodePlan(result.range.least, meta),
          most: decodePlan(result.range.most, meta),
          next: decodePlan(result.range.next, meta),
        }
      } : {}),
    };
    const decodedWinner = decodedResult.outcome.best;
    // Pre-solve & post-solve translation audit + incumbent tightening headroom per constraint.
    const winnerHeadroom = decodedWinner && !decodedWinner.increase ? Object.fromEntries(
      meta.units.flatMap((u, c) => {
        if (meta.lowerBounds[c] !== null) {
          return [[u, { kind: "min", bound: meta.lowerBounds[c], actual: decodedWinner.totals[c], slack: decodedWinner.totals[c] - meta.lowerBounds[c] }]];
        }
        if (meta.rawCaps[c] < Number.MAX_SAFE_INTEGER) {
          return [[u, { kind: "max", bound: meta.rawCaps[c], actual: decodedWinner.totals[c], slack: meta.rawCaps[c] - decodedWinner.totals[c] }]];
        }
        return [];
      })
    ) : null;
    const translationAudit = {
      groups: meta.groupsCount,
      options: meta.optionsCount,
      combinations: result.examined,
      eligible: result.eligible,
      direction: meta.direction,
      target: meta.target,
      banned: meta.bannedCount,
      locked: meta.lockedCount,
      lowerBoundedColumns: meta.units.filter((_, c) => meta.lowerBounds[c] !== null),
      winnerHeadroom,
    };
    const details = {
      ...decodedResult,
      rivals,
      objectiveBound,
      translationAudit,
      omittedExclusions: 0,
      sensitivity: await sensitivity(menu, rawWinner, meta, signal),
    };
    const scope = "Only listed inputs. Verify translationAudit (groups, options, caps, lowerBoundedColumns, bans, locks) against the brief before relying on the answer. winnerHeadroom gives exact slack to every binding constraint (zero slack means any tightening breaks the winner). If no exclusions are omitted or unchecked, every alternative misses at least one winning option, so the best feasible exclusion is the fallback. Each sensitivity flip relaxes only its named bound, then reoptimizes the original objective there. A null firstBetter means that bound alone cannot admit a strictly better plan.";
    return { content: [{ type: "text", text: JSON.stringify({scope,...details}) }], details };
  }
};

export const checkTool = {
  name: "prospect_check",
  label: "Check arithmetic",
  description: "Check numeric comparisons locally, including alternative cases, negative numbers, labels and boundaries. " + syntax,
  parameters: { type: "object", additionalProperties: false,
    properties: { lines: { type: "string", description: "Numeric comparisons separated by newlines or semicolons. Optional 'label:' prefix. Operators + - * / ( ) <= >= < > = and unary minus." } },
    required: ["lines"] },
  async execute(_id, { lines }, signal) {
    if (typeof lines !== "string") throw Error(syntax);
    const rows = lines.split(/[\n;]/).map(s => s.trim()).filter(Boolean);
    if (!rows.length) throw Error("Supply at least one comparison.");
    const results = [];
    for (const line of rows) {
      if (signal?.aborted) throw Error("Cancelled");
      try {
        const { rule, facts, label } = translate(line);
        const { result } = await local("compare", { rule, facts }, signal);
        results.push({ ...(label ? { label } : {}), line, status: result.status, summary: result.summary, ...result.detail });
      } catch (error) {
        results.push({ line, status: "unchecked", repair: error.message });
      }
    }
    const scope = "Arithmetic for proposed numbers only. Verify units, sources, rounding and omitted cases separately. Repair unchecked lines once.";
    return { content: [{ type: "text", text: JSON.stringify({ scope, results }) }], details: { results } };
  },
};
