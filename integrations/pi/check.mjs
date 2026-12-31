// Translate small arithmetic comparisons to the same read-only Rust kernel as MCP.
// No shell, dynamic evaluation, file access or workspace input from the model.
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";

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

function decodeSensitivity(sensitivity, meta) {
  if (!sensitivity || !Array.isArray(sensitivity.flips)) return sensitivity;
  return {
    ...sensitivity,
    flips: sensitivity.flips.map(entry => {
      if (entry.unchecked || !Object.hasOwn(entry, "firstBetter")) return entry;
      const j = meta.units.indexOf(entry.target);
      const isLower = j !== -1 && meta.lowerBounds[j] !== null;
      if (entry.firstBetter === null) {
        return {
          target: entry.target,
          ...(isLower ? { direction: "lower_bound_relaxation" } : {}),
          firstBetter: null,
        };
      }
      const decoded = decodePlan(entry.firstBetter, meta);
      const tiedWitnesses = (entry.tiedWitnesses || []).map(w => decodePlan(w, meta));
      const relaxedMinTo = isLower ? meta.lowerBounds[j] - decoded.increase : undefined;
      return {
        target: entry.target,
        ...(isLower
          ? { relaxedMinTo, decrease: decoded.increase, lastNonImprovingMin: relaxedMinTo + 1 }
          : { ...(entry.lastNonImprovingCap !== undefined ? { lastNonImprovingCap: entry.lastNonImprovingCap } : {}) }),
        firstBetter: decoded,
        objectiveAtThreshold: entry.objectiveAtThreshold,
        ...(entry.admittedBetterCount !== undefined ? { admittedBetterCount: entry.admittedBetterCount } : {}),
        ...(tiedWitnesses.length ? { tiedWitnesses } : {}),
      };
    }),
  };
}

export const optionsTool = {
  name: "prospect_options",
  label: "Verify all combinations",
  description: 'Find the best, alternatives and minimum single-constraint relaxations for a strict improvement in one verified Rust pass. One option per additive group. Supports upper caps (time=9 or time<=9), minimum coverage bounds (d1>=2), and uncapped columns (cost=*). Example {"columns":"cost=* time=9","target":"cost","rows":["chip A 4 6","chip B 7 3","bus X 2 4","bus Y 3 2"],"banned":["B X"]}. Lowest target wins unless maximize is true. Include explicit zero-cost skips if optional. Use common integer scales.',
  parameters: { type: "object", additionalProperties: false, required: ["columns","target","rows"],
    properties: {
      columns: {type:"string", description:"Column names and inclusive bounds, separated by spaces. Use name=cap (<=), name>=min (>=), or name=* for uncapped."},
      target: {type:"string", description:"One column name."},
      rows: {...strings, description:"Each row is group, unique option ID, then costs in column order."},
      fixed: {type:"string", description:"Base amounts in column order, default all zero."},
      banned: {...strings, description:"Incompatible pairs of option IDs separated by a space."},
      locked: {...strings, description:"Required option IDs."},
      maximize: {type:"boolean"},
      inspectSets: {type:"array", items:{...strings}, description:"Optional candidate option sets to evaluate directly in Rust for exact totals, feasibility, and per-constraint margins (eliminates manual fault-table math)."},
    } },
  async execute(_id, fields, signal) {
    // Validate via parseMenuWithMeta for immediate JS error parity, then run
    // Rust's native `compare { table }` for exact margins, inspectSets & diagnosis.
    parseMenuWithMeta(fields);
    const { result: tableOut } = await local("compare", { table: fields }, signal);
    const scope = "Only listed inputs. First verify translationAudit.enteredBounds word-for-word against the brief (e.g. '>=2 active replicas' means >= 2, not >= 3; include every erratum ban/lock). Use funnel (examined -> lockValid -> pairValid -> feasible) as the exact reproducible filter proof. Check optimalTies.count and optimalTies.witnesses before claiming a unique optimum, and runnerUp for the exact 2nd-best objective, gap, and tied runners-up. winnerMargins, runnerUpMargins, and inspectedSets give exact Rust-verified column totals and slack so you never compute fault-survivor counts by hand. Each sensitivity flip relaxes only its named bound, reoptimizes the original objective there, and returns lastNonImprovingCap, admittedBetterCount, and all tiedWitnesses.";
    return { content: [{ type: "text", text: JSON.stringify({ scope, ...tableOut }) }], details: tableOut };
  }
};

export const modelsTool = {
  name: "prospect_models",
  label: "Discriminate rival models",
  description: "Strong-Inference rival scientific/engineering model discriminator & Howard VoI selector in one verified Rust pass. Flags dated observation conflicts, falsifies inconsistent models, supports model.action for Decision-Equivalence VoI=0 stopping (settles when all surviving models prescribe the same action!), ranks single experiments AND optimal in-budget 2-experiment portfolios (recommended_pair), finds all-models-falsified anomaly windows, and emits an explicit stopping_rule certificate.",
  parameters: {
    type: "object",
    additionalProperties: false,
    required: ["models"],
    properties: {
      observations: { type: "array", items: { type: "object", additionalProperties: true }, description: "[{id, observable, lower, upper, as_of?, supersedes?, source?}]" },
      models: { type: "array", items: { type: "object", additionalProperties: true }, description: "[{id, name?, action?, predictions: {observable: [low, high]}}]" },
      experiments: { type: "array", items: { type: "object", additionalProperties: true }, description: "[{id, observable, cost, label?}]" },
      budget: { type: "number", description: "Optional maximum experiment cost." },
    },
  },
  async execute(_id, fields, signal) {
    const { result } = await local("compare", { models_disc: fields }, signal);
    return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
  },
};

export const scheduleTool = {
  name: "prospect_schedule",
  label: "Verify STNU schedule",
  description: "Verify Simple Temporal Network with Uncertainty (STNU) Dynamic Controllability in pure Rust (single links array OR multiple candidates:[{id,links}] in one call). Distinguishes agent-controlled 'requirement' links from Nature/vendor 'contingent' [lower, upper] links, returning dynamically_controllable, conditional WAIT rules, squeezed contingencies, and exact deadline_slacks ([worst_case_slack, best_case_slack]).",
  parameters: {
    type: "object",
    additionalProperties: false,
    properties: {
      links: { type: "array", items: { type: "object", additionalProperties: true }, description: "[{id, source_event, target_event, lower, upper, kind: 'requirement'|'contingent'}]" },
      candidates: { type: "array", items: { type: "object", additionalProperties: true }, description: "Optional batch [{id, links:[...]}] to verify multiple candidate schedules in one call." },
    },
  },
  async execute(_id, fields, signal) {
    const { links, candidates } = fields || {};
    if (Array.isArray(candidates) && candidates.length) {
      const { result } = await local("compare", { schedules: candidates }, signal);
      return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
    }
    const { result } = await local("compare", { schedule: links || [] }, signal);
    return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
  },
};

export const scoutTool = {
  name: "prospect_scout",
  label: "Search project docs & dated conflicts",
  description: "Pure-Rust BM25 passage ranker + automatic YYYY-MM-DD dated numeric contradiction finder across local workspace files.",
  parameters: {
    type: "object",
    additionalProperties: false,
    required: ["query"],
    properties: {
      query: { type: "string", description: "Keywords or constraint terms to locate." },
      dir: { type: "string", description: "Directory root to scan (default '.')." },
      top_k: { type: "integer", description: "Max passages to return (default 8)." },
      files: { type: "array", items: { type: "string" }, description: "Optional relative file allowlist." },
    },
  },
  async execute(_id, fields, signal) {
    const { result } = await local("compare", { scout: { dir: ".", ...fields } }, signal);
    return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
  },
};

const WRITE_ACTIONS = new Set([
  "batch", "decide", "correct", "withdraw", "commit", "adopt", "undo", "prioritize",
  "import", "policy", "experiment", "approve", "cancel", "settings", "bulk", "create",
]);

const DECISION_ACTIONS = [
  "batch", "decide", "correct", "withdraw", "commit", "preview", "adopt", "undo", "prioritize",
  "get", "list", "audit", "diagnose", "investigate", "inspect", "compile", "import",
  "policy", "experiment", "approve", "cancel", "settings", "model", "compare", "create", "bulk",
];

const QUALITY_NAMES = new Set([
  "exact", "hard_bound", "estimate", "point", "sample", "first_crossing", "above_through", "unknown",
]);

function normalizeFacts(facts) {
  if (!Array.isArray(facts)) return facts;
  return facts.map(raw => {
    if (!raw || typeof raw !== "object") return raw;
    const f = { ...raw };
    // Auto-repair when caller puts a quality token into `kind`.
    if (typeof f.kind === "string" && QUALITY_NAMES.has(f.kind)) {
      if (!f.quality) f.quality = f.kind;
      f.kind = f.source && /\.(md|txt|log|json|csv|toml|ya?ml)/i.test(String(f.source)) ? "observed" : "supplied";
    }
    for (const numKey of ["value", "upper"]) {
      if (typeof f[numKey] === "string" && f[numKey].trim() !== "" && Number.isFinite(Number(f[numKey]))) {
        f[numKey] = Number(f[numKey]);
      }
    }
    if (Array.isArray(f.supersedes)) {
      if (f.supersedes.length === 1 && typeof f.supersedes[0] === "string") f.supersedes = f.supersedes[0];
      else if (f.supersedes.length === 0) delete f.supersedes;
    }
    if (typeof f.conflicts_with === "string") {
      f.conflicts_with = f.conflicts_with.trim() ? [f.conflicts_with.trim()] : [];
    }
    if (f.as_of === null || f.as_of === "") delete f.as_of;
    if (f.supersedes === null || f.supersedes === "") delete f.supersedes;
    if (f.value != null && (!f.unit || !String(f.unit).trim())) {
      f.unit = "1";
    }
    if (!f.text || !String(f.text).trim()) {
      const fromLabel = typeof f.label === "string" && f.label.trim() ? f.label.trim() : "";
      const fromQuote = typeof f.quote === "string" && f.quote.trim() ? f.quote.trim() : "";
      const fromVal = f.value != null ? `${f.id || "value"}: ${f.value}${f.unit && f.unit !== "1" ? " " + f.unit : ""}` : String(f.id || "fact");
      f.text = fromLabel || fromQuote || fromVal;
    }
    if (Object.hasOwn(f, "label")) delete f.label;
    // Mirror Studio's owner-supplied provenance defaulting without relaxing
    // observed measurement requirements.
    const kind = f.kind || "supplied";
    if (kind === "supplied" || f.auxiliary === true) {
      if (!f.source || !String(f.source).trim()) f.source = "Owner update";
      if (!f.quote || !String(f.quote).trim()) f.quote = String(f.text || f.id || "");
    } else if (kind === "observed" && f.source && String(f.source).trim() && (!f.quote || !String(f.quote).trim()) && f.text && String(f.text).trim()) {
      f.quote = String(f.text).trim();
    }
    return f;
  });
}

function normalizeExpr(node) {
  if (typeof node === "string") return { fact: node };
  if (!node || typeof node !== "object") return node;
  if (Array.isArray(node)) return node.map(normalizeExpr);
  const out = {};
  for (const [k, v] of Object.entries(node)) {
    if (k === "left" || k === "right" || k === "add" || k === "sub" || k === "mul" || k === "div") {
      out[k] = normalizeExpr(v);
    } else {
      out[k] = v;
    }
  }
  return out;
}

function normalizeChecks(checks) {
  if (!Array.isArray(checks)) return checks;
  return checks.map((c, idx) => {
    if (typeof c === "string") return c;
    if (!c || typeof c !== "object") return c;
    const out = { ...c, ...(c.rule ? { rule: normalizeExpr(c.rule) } : {}) };
    if (!out.label || !String(out.label).trim()) {
      out.label = String(out.id || `Check ${idx + 1}`);
    }
    return out;
  });
}

function collectExprFactRefs(node, out) {
  if (!node || typeof node !== "object") return;
  if (typeof node.fact === "string") out.add(node.fact);
  for (const val of Object.values(node)) {
    if (Array.isArray(val)) val.forEach(item => collectExprFactRefs(item, out));
    else if (val && typeof val === "object") collectExprFactRefs(val, out);
  }
}

function collectStepFactRefs(op) {
  const refs = new Set();
  const patch = op.patch;
  if (!patch || typeof patch !== "object") return refs;
  for (const s of patch.sources || []) if (typeof s === "string") refs.add(s);
  for (const f of patch.facts || []) {
    if (typeof f?.supersedes === "string") refs.add(f.supersedes);
    for (const c of f?.conflicts_with || []) if (typeof c === "string") refs.add(c);
  }
  for (const c of patch.checks || []) {
    if (typeof c === "string") {
      const exprPart = c.includes(":") && !/^[<>=]/.test(c.split(":")[1] || "") ? c.slice(c.indexOf(":") + 1) : c;
      for (const tok of exprPart.match(/[A-Za-z_][A-Za-z0-9_]*/g) || []) refs.add(tok);
    } else if (c?.rule) {
      collectExprFactRefs(c.rule, refs);
    }
  }
  for (const cl of patch.claims || []) {
    for (const fid of cl?.facts || []) if (typeof fid === "string") refs.add(fid);
  }
  return refs;
}

function extractCommitment(obj) {
  if (!obj || typeof obj !== "object") return null;
  let raw = null;
  if (Object.hasOwn(obj, "commitment")) {
    raw = obj.commitment;
    delete obj.commitment;
  }
  if (obj.patch && typeof obj.patch === "object" && Object.hasOwn(obj.patch, "commitment")) {
    raw = obj.patch.commitment;
    delete obj.patch.commitment;
  }
  if (!raw) return null;
  const text = typeof raw === "string"
    ? raw
    : (raw.value ?? raw.text ?? raw.choice ?? raw.summary ?? raw.decision);
  return typeof text === "string" && text.trim() ? text.trim() : null;
}

// Expand inline decide+commitment (deferring commits to the end of each contiguous
// decide block), reorder contiguous decide ops topologically by depends_on, and
// hoist forward-referenced facts.
function prepareBatchOps(ops) {
  const expanded = [];
  let pendingCommits = [];
  const flushCommits = () => {
    if (pendingCommits.length) {
      expanded.push(...pendingCommits);
      pendingCommits = [];
    }
  };
  for (const op of ops) {
    const clone = structuredClone(op);
    if (clone.action === "decide") {
      const commitment = extractCommitment(clone);
      expanded.push(clone);
      if (commitment) {
        pendingCommits.push({
          action: "commit",
          ...(clone.decision_id ? { decision_id: clone.decision_id } : {}),
          patch: { commitment },
        });
      }
    } else {
      flushCommits();
      expanded.push(clone);
    }
  }
  flushCommits();
  const out = expanded;
  // 1. Topological sort of any contiguous block of unique `decide` creations.
  let pos = 0;
  while (pos < out.length) {
    if (out[pos].action !== "decide" || typeof out[pos].decision_id !== "string") {
      pos++;
      continue;
    }
    let end = pos;
    const seenIds = new Set();
    while (end < out.length && out[end].action === "decide" && typeof out[end].decision_id === "string" && !seenIds.has(out[end].decision_id)) {
      seenIds.add(out[end].decision_id);
      end++;
    }
    if (end - pos > 1) {
      const block = out.slice(pos, end);
      const placed = new Set();
      const sorted = [];
      const remaining = [...block];
      let progress = true;
      while (remaining.length && progress) {
        progress = false;
        for (let i = 0; i < remaining.length; i++) {
          const deps = (remaining[i].patch?.depends_on || []).filter(d => seenIds.has(d));
          if (deps.every(d => placed.has(d))) {
            const [item] = remaining.splice(i, 1);
            placed.add(item.decision_id);
            sorted.push(item);
            progress = true;
            i--;
          }
        }
      }
      if (!remaining.length) {
        for (let i = 0; i < sorted.length; i++) out[pos + i] = sorted[i];
      }
    }
    pos = end;
  }
  // 2. Hoist forward-referenced facts defined in later decide steps so earlier
  //    checks, conflicts_with, and supersedes references resolve on the first try.
  const definedSoFar = new Set();
  for (let i = 0; i < out.length; i++) {
    const step = out[i];
    if (step.action !== "decide" || !step.patch || typeof step.patch !== "object") {
      for (const f of step.patch?.facts || []) if (f?.id) definedSoFar.add(f.id);
      continue;
    }
    const localDefined = new Set((step.patch.facts || []).map(f => f?.id).filter(Boolean));
    for (const id of localDefined) definedSoFar.add(id);
    // Iteratively pull in transitive conflicts_with/supersedes targets defined later.
    let changed = true;
    while (changed) {
      changed = false;
      const refs = collectStepFactRefs(step);
      for (const ref of refs) {
        if (definedSoFar.has(ref)) continue;
        for (let j = i + 1; j < out.length; j++) {
          const later = out[j];
          if (later.action !== "decide" || !Array.isArray(later.patch?.facts)) continue;
          const idx = later.patch.facts.findIndex(f => f?.id === ref);
          if (idx === -1) continue;
          const [hoisted] = later.patch.facts.splice(idx, 1);
          step.patch.facts = step.patch.facts || [];
          step.patch.facts.push(hoisted);
          later.patch.sources = later.patch.sources || [];
          if (!later.patch.sources.includes(ref)) later.patch.sources.push(ref);
          definedSoFar.add(ref);
          changed = true;
          break;
        }
      }
    }
  }
  return out;
}

const PATCH_FIELDS = [
  "objective", "recommendation", "facts", "checks", "claims", "advice_claims",
  "depends_on", "sources", "withdraw", "contingencies", "priority", "menu", "next_test",
];

function normalizeDecisionBody(action, rawBody) {
  const body = { ...rawBody };
  // Drop benign caller annotation keys that are not part of the CLI wire schema.
  for (const extra of ["reason", "note", "comment", "rationale"]) {
    if (Object.hasOwn(body, extra)) delete body[extra];
  }
  if (action === "undo") {
    delete body.text;
    delete body.patch;
    return body;
  }
  if (action === "audit" || action === "list" || action === "get") {
    delete body.text;
    delete body.patch;
    return body;
  }
  if (action === "commit") {
    if (body.patch && typeof body.patch === "object") {
      body.patch = { ...body.patch };
    } else if (typeof body.commitment === "string") {
      body.patch = { commitment: body.commitment };
      delete body.commitment;
    }
    if (body.patch && body.patch.commitment && typeof body.patch.commitment === "object") {
      const c = body.patch.commitment;
      const text = c.value ?? c.text ?? c.choice ?? c.summary ?? c.decision;
      if (typeof text === "string") body.patch.commitment = text;
    }
    delete body.text;
  }
  // Lift stray top-level patch fields into body.patch for patch-taking actions.
  if (action === "decide" || action === "correct" || action === "preview" || action === "withdraw" || action === "prioritize") {
    const lifted = {};
    for (const key of PATCH_FIELDS) {
      if (Object.hasOwn(body, key)) {
        lifted[key] = body[key];
        delete body[key];
      }
    }
    if (Object.keys(lifted).length) {
      body.patch = { ...lifted, ...(body.patch && typeof body.patch === "object" ? body.patch : {}) };
    }
  }
  if (body.patch && typeof body.patch === "object") {
    body.patch = { ...body.patch };
    if (typeof body.patch.menu === "string") {
      const menuNote = body.patch.menu.trim();
      delete body.patch.menu;
      if (menuNote) {
        body.patch.facts = Array.isArray(body.patch.facts) ? [...body.patch.facts] : [];
        body.patch.facts.push({
          id: "menu_summary_note",
          text: menuNote,
          quote: menuNote,
          source: "Owner update",
          kind: "supplied",
          quality: "exact",
          auxiliary: true,
        });
      }
    }
    if (Array.isArray(body.patch.facts)) body.patch.facts = normalizeFacts(body.patch.facts);
    if (Array.isArray(body.patch.checks)) body.patch.checks = normalizeChecks(body.patch.checks);
  }
  if (Array.isArray(body.facts)) {
    body.facts = normalizeFacts(body.facts);
  }
  return body;
}

function effectiveWriteAction(action, body) {
  if (action !== "correct" || !body.patch || typeof body.patch !== "object") return action;
  const extraKeys = Object.keys(body.patch).filter(k => k !== "facts" && body.patch[k] !== undefined && body.patch[k] !== null);
  if (extraKeys.length && !extraKeys.includes("commitment")) {
    return "decide";
  }
  return action;
}

const EXISTING_WORKSPACE_ACTIONS = new Set([
  "correct", "commit", "preview", "adopt", "undo", "withdraw", "prioritize", "get", "compile", "diagnose",
]);

async function resolveLatestWorkspace(signal) {
  const listed = await local("list", {}, signal);
  const workspaces = listed.workspaces || [];
  return workspaces.length ? workspaces[0] : null;
}

export const decisionTool = {
  name: "prospect_decision",
  label: "Manage Prospector workspace",
  description: [
    "Persistent local decision engine for linked decision graphs, dated provenance & contradictions (as_of, supersedes, conflicts_with, auxiliary), selective invalidation (impact), read-only hypotheticals (preview), undo, 1-call cold-restart recovery (audit auto-resolves the latest workspace when workspace_id is omitted and returns exact transitive_dependents + status buckets), and portable handoffs (compile/import).",
    "Exact JSON shapes (no need to read SKILL.md/MODELS.md):",
    "- decide: {action:'decide', decision_id:'id', patch:{objective:'...', recommendation:'...', depends_on:['parent'], facts:[{id:'f', text:'...', kind:'observed|supplied|assumption', quality:'exact|hard_bound|estimate|unknown', value:10, unit:'W', source:'file', quote:'...', as_of:'YYYY-MM-DD', supersedes:'old_id', conflicts_with:['other_id'], auxiliary:false}], checks:['loop_ok: imu_ms + ekf_ms <= loop_cap']}}. Checks accept compact 1-line algebraic strings referencing fact IDs (preferred — 3x faster!) or {id,label,rule} objects. Use kind:'supplied' for derived/solver/user-stated facts without a file citation; reserve kind:'observed' for file-cited evidence with source. Commitment on decide is auto-split into decide+commit; forward fact/depends_on refs are auto-ordered.",
    "- commit: {action:'commit', decision_id:'id', patch:{commitment:'plain string'}}.",
    "- correct: {action:'correct', decision_id:'id', patch:{facts:[...]}} (persist each real incident/update in ONE single call so a later undo reverts it in 1 step; set auxiliary:true on non-gating metadata or unadopted-hypothetical assumption notes).",
    "- preview: {action:'preview', decision_id:'id', patch:{facts:[...]}} (read-only hypothetical; never mutates revision).",
    "- undo: {action:'undo', decision_id:'id'} (cleanly restores prior values, slack & committed statuses).",
    "- audit: {action:'audit', workspace_id?} (1-call cold recovery: omits workspace_id to auto-audit the latest workspace and list all workspaces; returns decisions with exact transitive_dependents, buckets, facts, contradictions, recent_changes).",
    "- batch: {action:'batch', workspace_id?, operations:[...]} (atomic transactional multi-step execution in ONE Rust call returning steps + final audit).",
  ].join("\n"),
  parameters: {
    type: "object",
    additionalProperties: true,
    required: ["action"],
    properties: {
      action: { type: "string", enum: DECISION_ACTIONS, description: "Decision engine action to run (use 'batch' for multi-step setup or updates in one call)." },
      operations: {
        type: "array",
        description: "For action='batch': ordered list of decision actions ({action, decision_id?, patch?, ...}). Threads workspace_id and revision automatically and returns per-step results plus final audit.",
        items: { type: "object", additionalProperties: true },
      },
      workspace_id: { type: "string", description: "Workspace ID from an earlier receipt or list." },
      decision_id: { type: "string", description: "Target decision ID within the workspace (default: focus or main)." },
      revision: { type: "integer", description: "Latest workspace revision for compare-and-swap writes." },
      operation_id: { type: "string", description: "Unique idempotency key for writes (auto-generated if omitted)." },
      response_format: { type: "string", enum: ["turn", "full"], description: "Use 'turn' for compact fast write responses." },
      patch: { type: "object", description: "Structured decision patch (objective, recommendation, facts, checks, claims, advice_claims, depends_on, contingencies, owners, commitment, withdraw, priority, menu, next_test)." },
      preview: { type: "object", description: "Unchanged preview payload returned by preview for adopt." },
      target: { type: "string", enum: ["short", "explanation", "agent", "portable", "spec", "slides", "checklist", "decision-note", "outline", "shortlist", "recipe", "gdd", "graph"], description: "Compile output format." },
      files: { type: "array", items: { type: "string" }, description: "Relative file paths for investigate." },
      payload: { type: "object", description: "Optional extra fields merged with top-level arguments." },
    },
  },
  async execute(_id, fields, signal) {
    const { action, payload, operations, ...rest } = fields || {};
    if (!DECISION_ACTIONS.includes(action)) {
      throw Error("Unsupported prospect_decision action: " + String(action));
    }
    const baseBody = { ...(payload && typeof payload === "object" ? payload : {}), ...rest };
    if (action === "batch") {
      const ops = Array.isArray(operations) ? operations : Array.isArray(baseBody.operations) ? baseBody.operations : null;
      if (!ops || !ops.length) {
        throw Error("Batch requires a non-empty operations array.");
      }
      const normalizedOps = prepareBatchOps(ops.map((raw, i) => {
        if (!raw || typeof raw !== "object" || typeof raw.action !== "string" || raw.action === "batch") {
          throw Error(`Batch step ${i} must be an object with a valid non-batch action.`);
        }
        if (!DECISION_ACTIONS.includes(raw.action)) {
          throw Error(`Batch step ${i} has unsupported action: ${raw.action}`);
        }
        const { action: opAction, payload: opPayload, ...opRest } = raw;
        const opBody = normalizeDecisionBody(
          opAction,
          { ...(opPayload && typeof opPayload === "object" ? opPayload : {}), ...opRest },
        );
        const finalAction = effectiveWriteAction(opAction, opBody);
        delete opBody.workspace_id;
        delete opBody.revision;
        delete opBody.operation_id;
        delete opBody.response_format;
        return { action: finalAction, ...opBody };
      }));
      // If batch targets an existing workspace (first step is not decide/create)
      // and workspace_id was omitted, auto-select the most recently updated workspace.
      const firstAction = normalizedOps[0]?.action;
      if (!baseBody.workspace_id && !baseBody.inline && !baseBody.temporary && firstAction !== "decide" && firstAction !== "create") {
        const latest = await resolveLatestWorkspace(signal);
        if (latest) baseBody.workspace_id = latest.id;
      }
      let head = null;
      if (baseBody.workspace_id && !baseBody.inline) {
        const needsRev = baseBody.revision == null;
        const needsObjCheck = normalizedOps.some(s => s.action === "decide" && s.patch && (!s.patch.objective || !String(s.patch.objective).trim()));
        if (needsRev || needsObjCheck) {
          head = await local("get", { workspace_id: baseBody.workspace_id }, signal);
          if (needsRev && head && typeof head.revision === "number") baseBody.revision = head.revision;
        }
      }
      const existingIds = new Set((head?.decisions || []).map(d => d.id));
      for (const step of normalizedOps) {
        if (step.action === "decide" && step.patch && typeof step.patch === "object" && (!step.patch.objective || !String(step.patch.objective).trim()) && (!step.text || !String(step.text).trim())) {
          if (!baseBody.workspace_id || (head && !existingIds.has(step.decision_id))) {
            step.patch.objective = String(step.patch.recommendation || step.decision_id || "Decision");
          }
        }
        if (step.action === "decide" && step.decision_id) existingIds.add(step.decision_id);
      }
      const batchReq = {
        operation_id: baseBody.operation_id || randomUUID(),
        ...(baseBody.workspace_id ? { workspace_id: baseBody.workspace_id } : {}),
        ...(baseBody.revision != null ? { revision: baseBody.revision } : {}),
        ...(baseBody.temporary ? { temporary: true } : {}),
        ...(baseBody.inline ? { inline: baseBody.inline } : {}),
        operations: normalizedOps,
      };
      const out = await local("batch", batchReq, signal);
      return { content: [{ type: "text", text: JSON.stringify(out) }], details: out };
    }
    const body = normalizeDecisionBody(action, baseBody);
    let effectiveAction = effectiveWriteAction(action, body);
    if (!body.workspace_id && !body.inline && !body.temporary && (EXISTING_WORKSPACE_ACTIONS.has(action) || EXISTING_WORKSPACE_ACTIONS.has(effectiveAction))) {
      const latest = await resolveLatestWorkspace(signal);
      if (latest) body.workspace_id = latest.id;
    }
    let singleHead = null;
    if (WRITE_ACTIONS.has(effectiveAction) && body.workspace_id && !body.inline) {
      const needsRev = body.revision == null;
      const needsObj = (effectiveAction === "decide" || effectiveAction === "correct") && body.patch && typeof body.patch === "object" && (!body.patch.objective || !String(body.patch.objective).trim()) && (!body.text || !String(body.text).trim());
      if (needsRev || needsObj) {
        singleHead = await local("get", { workspace_id: body.workspace_id }, signal);
        if (needsRev && singleHead && typeof singleHead.revision === "number") body.revision = singleHead.revision;
        if (needsObj && singleHead && !(singleHead.decisions || []).some(d => d.id === body.decision_id)) {
          if (effectiveAction === "correct") effectiveAction = "decide";
          body.patch.objective = String(body.patch.recommendation || body.decision_id || "Decision");
        }
      }
    }
    // Standalone decide + inline commitment executes atomically as a 2-step batch.
    if (effectiveAction === "decide") {
      const commitment = extractCommitment(body);
      if (commitment) {
        const { workspace_id, revision, operation_id, temporary, inline, response_format: _rf, ...stepBody } = body;
        if (baseBody.workspace_id && baseBody.revision == null && !baseBody.inline) {
        const head = await local("get", { workspace_id: baseBody.workspace_id }, signal);
        if (head && typeof head.revision === "number") baseBody.revision = head.revision;
      }
      const batchReq = {
          operation_id: operation_id || randomUUID(),
          ...(workspace_id ? { workspace_id } : {}),
          ...(revision != null ? { revision } : {}),
          ...(temporary ? { temporary: true } : {}),
          ...(inline ? { inline } : {}),
          operations: [
            { action: "decide", ...stepBody },
            { action: "commit", ...(stepBody.decision_id ? { decision_id: stepBody.decision_id } : {}), patch: { commitment } },
          ],
        };
        const out = await local("batch", batchReq, signal);
        return { content: [{ type: "text", text: JSON.stringify(out) }], details: out };
      }
    }
    // 1-call cold-restart audit: when workspace_id is omitted, auto-select the
    // most recently updated workspace and return all_workspaces alongside audit.
    if (effectiveAction === "audit" && !body.workspace_id && !body.inline) {
      const listed = await local("list", {}, signal);
      const workspaces = listed.workspaces || [];
      if (!workspaces.length) {
        const empty = { workspaces: [], error: "No saved workspaces found." };
        return { content: [{ type: "text", text: JSON.stringify(empty) }], details: empty };
      }
      const latest = workspaces[0];
      const data = await local("audit", { workspace_id: latest.id }, signal);
      const out = { ...data, all_workspaces: workspaces };
      return { content: [{ type: "text", text: JSON.stringify(out) }], details: out };
    }
    if (effectiveAction === "compare" && typeof body.text === "string") {
      throw Error("Compare needs a structured rule and facts, or a menu. Use prospect_check for numeric inequalities or model with text only.");
    }
    if (WRITE_ACTIONS.has(effectiveAction) && !body.operation_id) {
      body.operation_id = randomUUID();
    }
    const data = await local(effectiveAction, body, signal);
    return { content: [{ type: "text", text: JSON.stringify(data) }], details: data };
  },
};

export const checkTool = {
  name: "prospect_check",
  label: "Check arithmetic and tail bounds",
  description: "Check numeric comparisons (lines) or non-additive stage quantile / Fréchet–Hoeffding joint probability bounds (tail_bounds) locally in one verified Rust pass. " + syntax,
  parameters: {
    type: "object",
    additionalProperties: false,
    properties: {
      lines: { type: "string", description: "Numeric comparisons separated by newlines or semicolons. Optional 'label:' prefix. Operators + - * / ( ) <= >= < > = and unary minus." },
      tail_bounds: {
        type: "object",
        additionalProperties: true,
        description: "Non-additive stage quantile & Fréchet joint event bound analyzer: {stages?: [{id, min, p50?, p90?, p95?, p99, p995?, p999?, max?}], candidates?: [{id, stages, events?}], target_quantile?: 0.99, sla_limit?: number, unit?: string, events?: [{id, prob}]}",
      },
      tailBounds: {
        type: "object",
        additionalProperties: true,
        description: "Alias of tail_bounds.",
      },
      soka_align: {
        type: "object",
        additionalProperties: true,
        description: "Exact tie-averaged Spearman rank correlation & blind-spot audit: {self_ranking: [string], peer_rankings: [[string]]}",
      },
      dsm: {
        type: "object",
        additionalProperties: true,
        description: "Design Structure Matrix {nodes: [string], edges: [{from, to, weight, label?}]} for Tarjan SCCs, exact minimum-weight feedback tearing & cycle-packing LP dual certificates.",
      },
      dynamics: {
        type: "object",
        additionalProperties: true,
        description: "Bounded state-transition, resource-flow, shock survival & game-balance verifier {resources, actions, shocks?, objective_resource?, maximize?, horizon?, allow_pass?}.",
      },
      outranking: {
        type: "object",
        additionalProperties: true,
        description: "Bisdorff ordinal concordant outranking with indifference/preference/veto thresholds & multi-stakeholder consensus {criteria, alternatives, stakeholder_ranks?}.",
      },
    },
  },
  async execute(_id, fields, signal) {
    const { lines, tail_bounds, tailBounds, soka_align, dsm, dynamics, outranking } = fields || {};
    const tb = tail_bounds || tailBounds;
    if (dynamics && typeof dynamics === "object" && typeof lines !== "string" && !tb && !soka_align && !dsm && !outranking) {
      const { result } = await local("compare", { dynamics }, signal);
      return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
    }
    if (outranking && typeof outranking === "object" && typeof lines !== "string" && !tb && !soka_align && !dsm) {
      const { result } = await local("compare", { outranking }, signal);
      return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
    }
    if (dsm && typeof dsm === "object" && typeof lines !== "string" && !tb && !soka_align) {
      const { result } = await local("compare", { dsm }, signal);
      return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
    }
    if (soka_align && typeof soka_align === "object" && typeof lines !== "string" && !tb) {
      const { result } = await local("compare", { soka_align }, signal);
      return { content: [{ type: "text", text: JSON.stringify(result) }], details: result };
    }
    if (typeof lines !== "string" && (!tb || typeof tb !== "object")) {
      throw Error(syntax);
    }
    let lineResults;
    if (typeof lines === "string") {
      const rows = lines.split(/[\n;]/).map(s => s.trim()).filter(Boolean);
      if (!rows.length) throw Error("Supply at least one comparison.");
      lineResults = new Array(rows.length);
      const batch = [];
      const batchMap = [];
      for (let idx = 0; idx < rows.length; idx++) {
        const line = rows[idx];
        try {
          const { rule, facts, label } = translate(line);
          batch.push({ rule, facts });
          batchMap.push({ idx, line, label });
        } catch (error) {
          lineResults[idx] = { line, status: "unchecked", repair: error.message };
        }
      }
      if (batch.length) {
        const { results: evals } = await local("compare", { batch }, signal);
        for (let k = 0; k < batchMap.length; k++) {
          const { idx, line, label } = batchMap[k];
          const res = evals[k];
          if (!res || res.error) {
            lineResults[idx] = { ...(label ? { label } : {}), line, status: "unchecked", repair: res?.error || "Check failed" };
          } else {
            lineResults[idx] = { ...(label ? { label } : {}), line, status: res.status, summary: res.summary, ...res.detail };
          }
        }
      }
    }
    let tailOut;
    if (tb && typeof tb === "object") {
      const { result } = await local("compare", { tail_bounds: tb }, signal);
      tailOut = result;
    }
    if (tailOut && !lineResults) {
      return { content: [{ type: "text", text: JSON.stringify(tailOut) }], details: tailOut };
    }
    const scope = "Arithmetic for proposed numbers only. Verify units, sources, rounding and omitted cases separately. Repair unchecked lines once.";
    const payload = { scope, results: lineResults, ...(tailOut ? { tail_bounds: tailOut } : {}) };
    return { content: [{ type: "text", text: JSON.stringify(payload) }], details: { results: lineResults, ...(tailOut ? { tail_bounds: tailOut } : {}) } };
  },
};
