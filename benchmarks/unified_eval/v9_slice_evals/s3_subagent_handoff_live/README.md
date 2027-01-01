# Live subagent handoff: `compile target="subagents"` to fresh workers to `ingest_results`

**Result: the handoff works, but it did not beat one agent here.** All 12 worker callbacks were accepted
on the first try, and every fact, check and reopened commitment was right. The single agent was equally
accurate. The handoff used 52% fewer input tokens, but cost 13% more, took about 2 s longer and scored slightly
lower with the blind judge.

## Setup

Three workspaces, two trials each, `claude-opus-5-6` at effort `low`, pinned binary `prospector-v8.exe` (`1dfdef3`).

- **`monolithic`**: one agent gets the whole `portable` workspace, the evidence folder and the Prospector MCP
  server. It investigates, updates the facts and writes the audit.
- **`handoff`**: one fresh agent per unresolved check gets its compiled brief and read access to the evidence folder,
  with no MCP server or sibling decisions. It replies with the callback JSON. The runner submits that JSON, then a
  third agent without tools writes the audit from the submitted findings, the binary's replies and `audit`.

The worker prompt adds three sentences to the brief and no schema advice. Child sessions skip user settings and `CLAUDE.md`.

## Results (`results_handoff_live.json`)

| | Monolithic | Handoff |
|---|---:|---:|
| First-try callback acceptance | n/a | **12/12** |
| Facts fully correct (value, kind, source, verbatim quote) | 22/22 | 22/22 |
| Dates correct | 22/22 | 22/22 |
| Rumor saved as evidence | 0/2 | 0/2 |
| Check status correct | 12/12 | 12/12 |
| Reopened and survived commitments exact | 6/6 | 6/6 |
| False reopenings of unrelated decisions | 0 | 0 |
| Input tokens per run, cached included | 136,473 | **66,170** |
| Output tokens per run | **2,829** | 4,504 |
| Cost per run | **$0.263** | $0.299 |
| Wall-clock time per run | **27.3 s** | 29.7 s |
| Blind judge, out of 5 | **4.65** | 4.53 |
| Blind trial wins (4 split or tied) | **2** | 0 |

| Case | Judge (M / H) | Trial winners | Cost (M / H) | Seconds (M / H) |
|---|---|---|---|---|
| `edge_telemetry_cascade` | 4.71 / 4.63 | split, split | $0.260 / $0.299 | 25.9 / 29.4 |
| `clinical_pipeline_spikes` | 4.46 / 4.68 | split, split | $0.258 / $0.299 | 28.7 / 30.4 |
| `cloud_migration_seams` | 4.79 / 4.30 | monolithic, monolithic | $0.271 / $0.298 | 27.5 / 29.1 |

## What the runs show

- **Fewer tokens did not mean lower cost.** Most of the single agent's input was cheap cache reads (about 113,000
  of 136,000). The handoff starts three sessions and writes more output.
- **The writer uses up the time saved.** Workers finished after about 18 s on average, then the writer took another 11 s.
  The two workers cost $0.19 together and the writer $0.10.
- **The second parallel callback is always stale.** Both briefs carry the same revision, so 6 of 12 callbacks were
  refused with `code: "stale"` when sent live as written. All 6 were accepted once the runner changed only the
  revision. First-try acceptance was therefore measured on a separate copy of the starting workspace.
- **The rumor was handled honestly, but the downgrade was not really tested.** Both workers left the value empty and
  explained why in the note. They kept the template's `kind: "observed"` with no quote, so `ingest_results` saved an
  `assumption`. No worker tried to pass the rumor off as a measurement.
- **A passing check still reopens its commitment.** The engine reopens whenever gating evidence changes. Of the 22
  reopened commitments in each arm, 6 had only passing evidence behind them: `sensor-bus`, `firmware-loop` and
  `egress-cost`, twice each. The answer key follows the engine's rule, so "exact" does not mean each reopening was useful.

### An error the scores missed

All 6 handoff audits say that no quote is recorded for an unrelated, already passing check. That is false. The
workspace has those quotes, but `audit` leaves them out and the writer saw only `audit`. This comes from how this runner
feeds the writer, combined with what `audit` returns. Passing the writer a `portable` or `get` view should fix it, but
that was not tested.

In the cloud case the judge marked the handoff down for not naming the superseded runbook and staging figures. The
workers had recorded them in `verification_note`, and the writer dropped them.

## Limits

- Two trials per case cannot resolve small differences. The judge gap is 0.12 points out of 5, and in several split
  trials the judge preferred whichever audit came second.
- Accuracy is at the ceiling in both arms, so these cases cannot show which is more accurate. The folders hold 10 to
  12 short files that one agent can read directly. A handoff should help more when evidence or the workspace is large, which
  is **untested**.
- The judge is the same model as the contestants, and the cases were written for this eval.
- All 12 runs started together, so times include contention. Both arms shared it.
- Only `check` briefs were sent to workers. No case has an open `spike`, and the compiled `decision` briefs were not used.
- "Verbatim" ignores differences in runs of whitespace. Dates are scored separately from "fully correct".

## Files and rerun

`results_smoke_1trial.json` is the one-trial pilot of the edge case. It used the same prompts. Its `report_checks_exact` of
0/1 in both arms is a scorer bug: reports were marked wrong for also listing a check that was never in doubt. The
bug was fixed before the main run, which was made once.

```sh
python cases.py <prospector>                      # recheck the answer keys against the binary
python run_eval.py --binary <prospector> --trials 2
```
