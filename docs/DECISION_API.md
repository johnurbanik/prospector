# Decision operations v1

Use `prospector decision ACTION --json FILE`, call the `prospect_decision` tool on `prospector mcp`, or send a same-origin JSON POST from private Studio to `/api/decision`. The CLI also reads `-` from stdin. The CLI inserts the action and rejects a conflicting one. Other transports require `action`. Version 1 is the default. Duplicate JSON keys and unknown request fields fail.

## Check a model or find evidence without saving

```json
{"action":"model","text":"Can 3 files at 8 MiB each plus a 2 MiB reserve fit in a 24 MiB budget?"}
```

This returns `matched`, `saved:false` and, on success, a proposed patch, checks, comparison and answer. It uses no provider. It recognizes constrained integer totals with one limit and supported additive option tables. Ambiguous wording can return a miss. A fresh advice request with this total and no patch can also create the model directly. Existing decisions need explicit corrections. For exact additive menus, `comparison.verification` (or `result.verification` on compare) records a separate enumeration of the supplied options. Both solvers share input validation. They cannot detect missing options or inaccurate costs.

```json
{"action":"investigate","workspace_id":"0123456789abcdef0123456789abcdef","revision":3,"files":["limits.txt","history/limits.txt"]}
```

Omit files to get just the leading investigation. A check whose outcomes switch recommendations takes priority. Other checks stay fixed for this comparison. The investigation can be null. Configure a project root through settings before searching. Select at most eight distinct relative files. The response includes up to two keyword matches per file with line numbers, a digest and a quote. Lines over 2048 bytes are skipped. Review applicability and contradictory passages before using `inspect` and recording evidence. Search never updates facts or contacts a provider.

See [prediction dependencies](CLAIMS.md) for selective revision.

## Choose the reply size

Use `"response_format":"turn"` on a decision request for a short reply suitable for an ongoing conversation. Omit it or choose `"full"` for the usual v1 response on that transport. For example, after a save you can ask for a short reminder.

```json
{"action":"get","workspace_id":"0123456789abcdef0123456789abcdef","response_format":"turn"}
```

- A projected view is marked `response_format: "turn"`. Read `answer` together with `verification_note`, `decision.status` and `decision.stale`. It retains the next action, commitment, check summaries and limitations, references to the focused facts, and the latest change. The detailed model and historical versions stay in the workspace.
- Each check in `decision.results` lists `assumption_ids`, zero-based indices into the shared `decision.assumptions` array in that reply. Look them up before interpreting a verdict. A fact reference identifies the effective revision. A withdrawn reference also includes `withdrawn: true`.
- Before changing a model or reviewing a pending experiment, request `get` without the projection. Inspect the evidence, conditions and full proposal. Use `compile` for a transferable record. MCP applies its usual focus and log filters even for a full reply.
- A preview token and a temporary session's `inline` value always travel intact. Either may be large. Operations returning other result types, such as `compile` and `compare`, keep their normal format.
- Changing the format on a retry keeps the operation identity. An invalid format fails before any action runs.

## Save, preview and resume

A first write needs a globally unique `operation_id`. Use a UUID or another unique token of 1–256 bytes. A saved edit also requires `workspace_id` and the exact latest `revision`. A decision ID is stable within the workspace. The first defaults to `main`. Subsequent calls default to the workspace's focus.

```json
{
  "version": 1,
  "action": "decide",
  "operation_id": "example-editor-2026-a",
  "patch": {
    "objective": "How can two offline writers keep both endings?",
    "recommendation": "Store both replacements against their shared base before selecting an ending.",
    "reasoning": {
      "alternatives": ["Give each ending its own edition."],
      "counterexamples": ["All replicas can agree while a writer's alternative is hidden."]
    },
    "owners": [{
      "id": "publication",
      "status": "open",
      "consequential": true,
      "question": "Who decides which ending is published?"
    }]
  }
}
```

Read `workspace_id`, `revision`, `focus`, `answer` and `decision` from the response. Subsequent examples use placeholders for the workspace and revision. A read with `decision_id` can select a decision without changing the saved focus. Use `focus` to persist a switch. Use a new decision ID with `patch.depends_on` for a dependent decision.

```json
{
  "version": 1,
  "action": "preview",
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "revision": 1,
  "patch": {"priority": "Preserve both endings even if publication waits."}
}
```

The preview contains a hypothetical view and a `preview` object. Keep the saved revision. To adopt, send that object unchanged with `action: "adopt"`, the original workspace, current revision and a new operation ID. A changed base requires a new preview. Discard locally or request `discard` to reread the saved view.

Use `decide` for a single edit that revises both the evidence and the advice. Reuse the fact ID and send the new source, quote, text, value, unit and quality. Leave the commitment untouched. Use `correct` for a change to facts alone. In a preview, label a number supplied explicitly for that scenario as `supplied` and give its proposed quality. An unsupported `assumption` cannot certify a check.

In an imported graph, send the decision ID and the exact option name in `patch.commitment`. Choosing an available option records a graph lock, updates dependent comparisons and preserves the previous selection for undo. Unknown options and changes to a locked choice are rejected. A tentative selection returns to its earlier state on undo, even after portable transfer.

For temporary work pass `temporary: true` on creation, then round-trip `inline` in place of a workspace ID. Keep the original inline state through previews. Temporary sessions cannot enable or run experiments. The MCP client can use a temporary session, but repeating the state may cost substantial context.

## Operation directory

| Operation | Inputs in addition to identity and revision | Effect |
| --- | --- | --- |
| `list`, `get` | No input for list. Saved identity or inline state for get. | Workspace summaries or the current view. |
| `create`, `decide` | `patch` or `text`. An optional initial `graph`. | Create a baseline or apply a substantive decision turn. CLI and Studio can use a provider with `decide`. MCP requires a patch from the host. |
| `bulk` | `notes` array of 1–128 strings | Import separate notes explicitly. |
| `import` | `legacy` graph, earlier session or portable document | Create a new workspace. Use the exported document, without the response envelope. |
| `focus` | `decision_id` | Change the workspace focus. |
| `canvas`, `board` | For board, the full `board` object containing `nodes` and `edges`. | Retrieve a projection or save an edit. Retain all generated cards and identifiers. |
| `compare` | Exactly one of `rule` with `facts`, `menu`, `joint` with a graph or workspace, `reasoning` with optional `owners`. | Return `result` without saving. |
| `verify` | `solver` and `input`. Optional `evidence_id` and `gates_advice`. | Run a solver and save its result on an existing decision. |
| `preview`, `adopt`, `discard` | A patch to preview, the returned preview to adopt, or no change to discard. | Evaluate a hypothetical. Only adoption saves. |
| `correct`, `withdraw` | `patch.facts` or `patch.withdraw` with stable IDs | Replace or withdraw the effective evidence. |
| `prioritize`, `commit` | `patch.priority` or `patch.commitment` | Record the owner's stated choice. |
| `undo` | No additional inputs | Append a reversal of the latest reversible change. |
| `inspect` | `inspect` with relative `file`, inclusive `first` and `last` | Return a bounded source excerpt and digest under an authorized root. |
| `settings` | Local CLI or private Studio only. Supply the complete `settings` object. | Replace local policy, project root and optional runner settings. |
| `policy` | `policy` with both `enabled` and `require_approval` booleans | Set experiment switches. Cannot authorize a root or enable a configured container runner. |
| `experiment` | `experiment` containing purpose, outcomes, expected cost, linked fact IDs and input | Submit a proposal. May execute immediately under the current policy. |
| `approve`, `cancel`, `import_result` | `job_id` and, for result import, `observation` | Approve the reviewed input, cancel a job or attach an external observation for review. |
| `ingest_results` | `decision_id`, `worker_id` or `spike_id`, and `findings` or the `facts` shorthand | Record what a subagent found. See [subagent handoff](#subagent-handoff). |
| `compile` | `target` of `short`, `explanation`, `agent`, `subagents` or `portable` | Return a `document` from the current record. |

## Subagent handoff

Compile with `target: "subagents"` to split the focused decision and its prerequisites into bounded work. The document's `briefs` array has one entry per decision, per unresolved or unsupported check and per open spike. Each entry carries its local facts, scope, `replay` requests, the authorship guardrail and a filled-in `ingest_results` template. Delete template entries the worker did not establish.

```json
{
  "action": "ingest_results",
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "decision_id": "cache",
  "operation_id": "ingest-r3-scout-1",
  "revision": 3,
  "worker_id": "scout-1",
  "spike_id": "spike-latency",
  "findings": [{
    "fact": {"id": "p99", "text": "Measured p99", "quote": "p99 = 7 ms", "source": "bench.log", "value": 7, "unit": "ms", "quality": "exact"},
    "script_digest": "sha256:9f2c",
    "verification_note": "Three runs on the target host."
  }]
}
```

A worker reports evidence and has no owner authority.

- A finding with a verbatim `quote` and a `source` is saved as `observed`. Prospector does not open the source or rerun the script. The digest and note are stored as reported in `provenance`.
- A finding without either one is saved as an `assumption` of `unknown` quality. So is a finding the worker labels `assumption`, `derived` or `unresolved`.
- An unsupported finding cannot replace or supersede quoted evidence. Use a new fact ID with `conflicts_with`.
- A finding cannot restore withdrawn evidence or overwrite a fact the named decision does not use.
- Any other field fails with `code: "forbidden"` and saves nothing. This covers commitments, priorities, policy, settings, patches and approvals. `ingest_results` can also run as a step inside `batch` (each step keeps the same strict allowlist, and duplicate fact IDs within a batch are rejected).

The response adds `ingested`, `updated_checks`, dated `conflicts` and `impact`. Parallel workers briefed from the same revision automatically rebase onto the latest revision when their target decision, its prerequisites, and its incoming facts are untouched since the brief (returning `rebased_from_revision`). Any intervening edit to that decision, a prerequisite, a target fact, or workspace settings/policy still fails closed with `code: "stale"`. The MCP client fills in an omitted revision; send the brief's revision to detect an intervening change.

`prospector compile --format subagent-briefs` renders Markdown briefs for the modules and spikes of a graph file. Supply the live decision ID and revision before returning those callbacks.

## Verify and record a solver result

`verify` runs one solver and saves a compact record on the decision in the same call. There is no need to copy solver output into facts. It also works as a step inside `batch`.

```json
{"action":"verify","workspace_id":"0123456789abcdef0123456789abcdef","revision":3,"operation_id":"check-bay",
 "decision_id":"main","solver":"options",
 "input":{"columns":"mass<=10 cost=*","target":"cost","rows":["radio lora 3 9","radio wifi 5 4"]}}
```

| `solver` | `input` |
| --- | --- |
| `options`, `models`, `schedule` | The arguments of `prospect_options`, `prospect_models` or `prospect_schedule`. |
| `dsm`, `dynamics`, `outranking`, `tail_bounds`, `lines` | The value of that field in `prospect_check`. |

The reply is the usual decision view with the new `revision`, a `verification` summary and the complete `solver_result`. In a batch, each verify step carries both fields.

- **Verdict.** `passed` means the solver found a supported answer. `failed` means it found none or a limit is broken. `conditional` means the result depends on an owner choice, a tear or missing evidence.
- **Record.** The saved fact has kind `derived`, so it never certifies a numeric input. Its quote holds the verdict, finding, certificate and SHA-256 digests of the input and output. Inputs up to 2 KB are included for replay.
- **Effect on advice.** A failed verdict reopens the advice. So does a changed finding on a committed decision. Any other result leaves the advice alone. `verify` never commits a choice, replaces a commitment or approves an experiment.
- **Repeat runs.** The default ID is `verify.<decision>.<solver>`, and a later run revises that record. Set `evidence_id` to keep several results from one solver. A batch rejects two results with the same ID.
- **Citing it.** Set `gates_advice: true` if an advice claim will refer to the record.

## Modeling

Use `intent` of `advise`, `challenge` or `investigate`. Set `max_words` from 1 to 10,000 to override the short response budget. The conversational CLI reads a single brief from its arguments or a multiline brief from stdin with `prospector decide -`. The JSON interface is preferable for retryable writes.

Omitted patch fields preserve the current value subject to invalidation. Provided arrays replace earlier ones except facts, which update by ID. Keep fact IDs stable across corrections. Include the quote, source, scope, units and quality. A measured point, an estimate and a guaranteed bound are distinct. The [audio](../examples/decisions/audio.json), [city](../examples/decisions/city.json) and [study](../examples/decisions/study.json) examples include complete inputs, checks and conditional recommendations.

Each contingency supplies a `when` map covering every check exactly once. The values are check statuses. Duplicate conditions fail. A matched condition can propose a replacement and a next test. It cannot change a commitment. No match leaves the advice subject to review.

See [action selection](REASONING.md), [calculations](CALCULATIONS.md), [cost tables](MENU.md) and [experiments](EXPERIMENT_LIFECYCLE.md). The language model can propose a model and natural-language interpretations. The deterministic results cover the submitted model. Inspect omitted constraints and unsupported relationships before promising feasibility.

## Retries and errors

Retry a lost acknowledgement with the same payload and operation ID. The last 32 receipts per workspace detect retries and conflicting token reuse. A replay returns the current view with `replayed: true`. Use the returned revision. Multiple revisions can elapse during an experiment. Never resubmit an experiment with a fresh ID until its saved status is understood.

A stale write reports `code: "stale"` and `current_revision`. Read, reconcile and issue a new operation. For `busy`, retry the original request. For `token_conflict`, inspect what was already saved before choosing a new ID. Failed CLI calls return a nonzero exit code and a JSON error. MCP exposes tool errors. Studio maps stale, busy and conflicting retries to HTTP 409.

Studio retains history for its Changes view. MCP omits full version lists, unrelated facts, private settings and raw runner logs. Use explicit compilation for a handoff. Raw container logs are available locally through the CLI. Inspect those logs before sharing.

For a calculation derived from a graph, [check all resource limits on the same assignment](JOINT.md). For an ordinary additive table see [table intake](MENU_INTAKE.md) and [the menu format](MENU.md). [Arithmetic and interval checks](CALCULATIONS.md) bind to evidence IDs so an edit or withdrawal can change the verdict. A response may include `verification_note` when numerical advice has no replayable calculation. Only the covered check results can substantiate a quantitative guarantee.

When alternatives have different requirements, set `patch.primary_check` to the check ID that tests the current promise. This controls which calculation leads a short reply or scenario comparison. All checks remain active. An empty string restores automatic ordering, which favors changed verdicts and tight margins. The projected `leading_check` identifies the first check in that order.
