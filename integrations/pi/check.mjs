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
      return {
        target: entry.target,
        ...(isLower ? { relaxedMinTo: meta.lowerBounds[j] - decoded.increase, decrease: decoded.increase } : {}),
        firstBetter: decoded,
        objectiveAtThreshold: entry.objectiveAtThreshold,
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
    } },
  async execute(_id, fields, signal) {
    const { menu, meta } = parseMenuWithMeta(fields);
    const { result } = await local("compare", { menu, analyze: true }, signal);
    const decodedOutcome = decodeOutcome(result.outcome, meta);
    const decodedWinner = decodedOutcome?.best;
    const rivals = (result.rivals || []).map(r =>
      r.unchecked ? { excluded: r.excluded, unchecked: true } : { excluded: r.excluded, outcome: decodeOutcome(r.outcome, meta) }
    );
    const decodedResult = {
      ...result,
      caps: meta.rawCaps,
      outcome: decodedOutcome,
      rivals,
      sensitivity: decodeSensitivity(result.sensitivity, meta),
      ...(result.range ? {
        range: {
          least: decodePlan(result.range.least, meta),
          most: decodePlan(result.range.most, meta),
          next: decodePlan(result.range.next, meta),
        }
      } : {}),
    };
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
    const details = { ...decodedResult, translationAudit };
    const scope = "Only listed inputs. Verify translationAudit (groups, options, caps, lowerBoundedColumns, bans, locks) against the brief before relying on the answer. winnerHeadroom gives exact slack to every binding constraint (zero slack means any tightening breaks the winner). Every alternative misses at least one winning option, so the best feasible exclusion is the fallback. Each sensitivity flip relaxes only its named bound, then reoptimizes the original objective there. A null firstBetter means that bound alone cannot admit a strictly better plan.";
    return { content: [{ type: "text", text: JSON.stringify({scope,...details}) }], details };
  }
};

const WRITE_ACTIONS = new Set([
  "decide", "correct", "withdraw", "commit", "adopt", "undo", "prioritize",
  "import", "policy", "experiment", "approve", "cancel", "settings", "bulk", "create",
]);

const DECISION_ACTIONS = [
  "batch", "decide", "correct", "withdraw", "commit", "preview", "adopt", "undo", "prioritize",
  "get", "list", "audit", "investigate", "inspect", "compile", "import",
  "policy", "experiment", "approve", "cancel", "settings", "model", "compare", "create", "bulk",
];

function normalizeFacts(facts) {
  if (!Array.isArray(facts)) return facts;
  return facts.map(raw => {
    if (!raw || typeof raw !== "object") return raw;
    const f = { ...raw };
    if (Array.isArray(f.supersedes)) {
      if (f.supersedes.length === 1 && typeof f.supersedes[0] === "string") f.supersedes = f.supersedes[0];
      else if (f.supersedes.length === 0) delete f.supersedes;
    }
    if (typeof f.conflicts_with === "string") {
      f.conflicts_with = f.conflicts_with.trim() ? [f.conflicts_with.trim()] : [];
    }
    if (f.as_of === null || f.as_of === "") delete f.as_of;
    if (f.supersedes === null || f.supersedes === "") delete f.supersedes;
    return f;
  });
}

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
  if (action === "correct" && body.patch && typeof body.patch === "object") {
    body.patch = { ...body.patch };
    if (Array.isArray(body.patch.facts)) body.patch.facts = normalizeFacts(body.patch.facts);
  } else if (body.patch && typeof body.patch === "object") {
    body.patch = { ...body.patch };
    if (Array.isArray(body.patch.facts)) body.patch.facts = normalizeFacts(body.patch.facts);
  }
  if (Array.isArray(body.facts)) {
    body.facts = normalizeFacts(body.facts);
  }
  return body;
}

export const decisionTool = {
  name: "prospect_decision",
  label: "Manage Prospector workspace",
  description: [
    "Persistent local decision engine for linked decision graphs, dated provenance & contradictions (as_of, supersedes, conflicts_with, auxiliary), selective invalidation (impact), read-only hypotheticals (preview), undo, cold-restart recovery (list + audit), and portable handoffs (compile/import).",
    "Exact JSON shapes (no need to read SKILL.md/MODELS.md):",
    "- decide: {action:'decide', decision_id:'id', patch:{objective:'...', recommendation:'...', depends_on:['parent'], facts:[{id:'f', text:'...', kind:'observed|supplied|assumption', quality:'exact|hard_bound|estimate|unknown', value:10, unit:'W', source:'file', quote:'...', as_of:'YYYY-MM-DD', supersedes:'old_id', conflicts_with:['other_id'], auxiliary:false}], checks:[{id:'c', label:'...', rule:{kind:'compare', left:{fact:'a'}, op:'le|lt|ge|gt|eq', right:{fact:'b'}}}]}}. Define every fact referenced by checks/conflicts_with/supersedes in that step or an earlier step.",
    "- commit: {action:'commit', decision_id:'id', patch:{commitment:'plain string'}} (string only, never an object).",
    "- correct: {action:'correct', decision_id:'id', patch:{facts:[...]}} (facts only; set auxiliary:true on non-gating metadata or unadopted-hypothetical assumption notes so commitments never reopen).",
    "- preview: {action:'preview', decision_id:'id', patch:{facts:[...]}} (read-only hypothetical; never mutates revision).",
    "- undo: {action:'undo', decision_id:'id'} (no patch/text/reason; cleanly restores prior values, slack & committed statuses).",
    "- batch: {action:'batch', workspace_id?, operations:[...]} (runs all steps in ONE call with automatic workspace_id & revision threading and returns steps + final audit).",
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
      target: { type: "string", enum: ["short", "explanation", "agent", "portable"], description: "Compile output format." },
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
      let wsId = baseBody.workspace_id;
      let rev = baseBody.revision;
      if (wsId && rev == null) {
        const current = await local("audit", { workspace_id: wsId }, signal);
        rev = current.revision;
      }
      const steps = [];
      for (let i = 0; i < ops.length; i++) {
        const raw = ops[i];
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
        if (opAction === "compare" && typeof opBody.text === "string") {
          throw Error(`Batch step ${i}: compare needs a structured rule and facts, or a menu.`);
        }
        if (wsId && !opBody.workspace_id && opAction !== "list" && opAction !== "model" && opAction !== "compare" && opAction !== "import") {
          opBody.workspace_id = wsId;
        }
        if (rev != null && opBody.revision == null && (WRITE_ACTIONS.has(opAction) || opAction === "preview")) {
          if (opBody.workspace_id) opBody.revision = rev;
        }
        if (WRITE_ACTIONS.has(opAction) && !opBody.operation_id) {
          opBody.operation_id = randomUUID();
        }
        if (WRITE_ACTIONS.has(opAction) && !opBody.response_format) {
          opBody.response_format = "turn";
        }
        let data;
        try {
          data = await local(opAction, opBody, signal);
        } catch (err) {
          throw Error(`Batch failed at step ${i} (${opAction}${opBody.decision_id ? " " + opBody.decision_id : ""}): ${err.message}. Prior completed state: workspace_id=${wsId || "none"}, revision=${rev ?? 0}.`);
        }
        if (data.workspace_id && opAction !== "preview") {
          wsId = data.workspace_id;
        }
        if (typeof data.revision === "number" && opAction !== "preview") {
          rev = data.revision;
        }
        steps.push({
          step: i,
          action: opAction,
          decision_id: opBody.decision_id || data.focus,
          revision: data.revision,
          status: data.decision?.status,
          stale: data.decision?.stale,
          results: data.decision?.results?.map(r => ({ id: r.id, status: r.status, summary: r.summary })),
          ...(data.impact ? { impact: data.impact } : {}),
          ...(opAction === "preview" && data.preview ? { preview: data.preview } : {}),
          ...(data.answer ? { answer: data.answer } : {}),
        });
      }
      const audit = wsId ? await local("audit", { workspace_id: wsId }, signal) : null;
      const out = { workspace_id: wsId, revision: rev, steps, ...(audit ? { audit } : {}) };
      return { content: [{ type: "text", text: JSON.stringify(out) }], details: out };
    }
    const body = normalizeDecisionBody(action, baseBody);
    if (action === "compare" && typeof body.text === "string") {
      throw Error("Compare needs a structured rule and facts, or a menu. Use prospect_check for numeric inequalities or model with text only.");
    }
    if (WRITE_ACTIONS.has(action) && !body.operation_id) {
      body.operation_id = randomUUID();
    }
    const data = await local(action, body, signal);
    return { content: [{ type: "text", text: JSON.stringify(data) }], details: data };
  },
};

export const checkTool = {
  name: "prospect_check",
  label: "Check arithmetic",
  description: "Check numeric comparisons locally in one verified Rust pass, including alternative cases, negative numbers, labels and boundaries. " + syntax,
  parameters: { type: "object", additionalProperties: false,
    properties: { lines: { type: "string", description: "Numeric comparisons separated by newlines or semicolons. Optional 'label:' prefix. Operators + - * / ( ) <= >= < > = and unary minus." } },
    required: ["lines"] },
  async execute(_id, { lines }, signal) {
    if (typeof lines !== "string") throw Error(syntax);
    const rows = lines.split(/[\n;]/).map(s => s.trim()).filter(Boolean);
    if (!rows.length) throw Error("Supply at least one comparison.");
    const results = new Array(rows.length);
    const batch = [];
    const batchMap = [];
    for (let idx = 0; idx < rows.length; idx++) {
      const line = rows[idx];
      try {
        const { rule, facts, label } = translate(line);
        batch.push({ rule, facts });
        batchMap.push({ idx, line, label });
      } catch (error) {
        results[idx] = { line, status: "unchecked", repair: error.message };
      }
    }
    if (batch.length) {
      const { results: evals } = await local("compare", { batch }, signal);
      for (let k = 0; k < batchMap.length; k++) {
        const { idx, line, label } = batchMap[k];
        const res = evals[k];
        if (!res || res.error) {
          results[idx] = { ...(label ? { label } : {}), line, status: "unchecked", repair: res?.error || "Check failed" };
        } else {
          results[idx] = { ...(label ? { label } : {}), line, status: res.status, summary: res.summary, ...res.detail };
        }
      }
    }
    const scope = "Arithmetic for proposed numbers only. Verify units, sources, rounding and omitted cases separately. Repair unchecked lines once.";
    return { content: [{ type: "text", text: JSON.stringify({ scope, results }) }], details: { results } };
  },
};
