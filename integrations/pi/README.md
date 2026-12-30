# Automatic conversation notes for Pi

Use this optional extension in a **dedicated, persistent decision chat**. From the repository root, start Pi with the current Prospector executable on PATH. To choose another location, set `PROSPECTOR_BIN` to an absolute executable path first.

```sh
pi -e ./integrations/pi/index.ts
```

The extension announces automatic conversation capture to the [shared skill](../../skills/prospector/SKILL.md). Ask an ordinary advice question. Pi can answer directly. After the answer, the extension queues the prompt and visible reply and starts a local `prospector decision decide --json -` process in the background. The structured patch needs no second provider. Explicit saves, formal checks, revisions, commitments and previews still use the assistant's synchronous Prospector tools. Keep those tools available.

## Local arithmetic

The extension registers `prospect_check`. Include it when explicitly selecting Pi tools with `--tools`. It translates up to six short comparisons into unsaved Rust `compare` requests. For example, `{"lines":"(90-4)*220 >= 9600+78*120; (90-4)*220 >= 9000+78*120"}` checks an original scenario and a correction. Each comparison has its own result, so a syntax error can be repaired independently. A failed inequality is a valid calculation. An unsupported or unchecked line establishes nothing.

Use common units and explicit multiplication. The tool treats the proposed numbers as dimensionless scenario inputs. It cannot certify their source, units, rounding, completeness or applicability. No expressions run as code. When this tool is active, a short message containing a plausible numerical limit may also trigger a local, read-only `model` request before the reply. A miss leaves the usual conversation intact.

## Compare whole configurations

For a finite additive choice, enable `prospect_options` alongside `prospect_check`. Each row gives the group, globally unique option name and numeric costs in column order. Each group contributes exactly one option. For example:

```json
{"columns":"cost=* time=9","target":"cost","rows":["chip A 4 6","chip B 7 3","bus X 2 4","bus Y 3 2"],"banned":["B X"]}
```

This picks A and Y at cost 7 in 8 time units. The Rust solver also checks the alternatives without A and without Y. These searches can overlap. At most eight winning choices are removed individually, with omissions counted. A positive required increase is a failed cap. Use `fixed` for a space-separated vector of shared costs, `locked` for required names and `maximize:true` for a higher target. Use only nonnegative exact integer inputs with inclusive caps. The asterisk uses the largest safe integer as an upper bound. Apply secondary tie rules separately.

For a feasible winner the tool also tests up to three finite non-objective caps independently. Each `sensitivity.flips` entry gives the minimum cap required for a strictly better objective while preserving every other constraint, with a witness. The tool reoptimizes the original objective at that threshold, so tied relaxations return a best newly available design. A null witness means relaxing this cap alone cannot help. Skipped or unchecked results are inconclusive. For rewards, one extra column encodes the minimum improvement as a maximum shortfall from the sum of the group maxima. The original reward ceiling remains active.

## Choosing how much to check

The extension classifies each text prompt locally, after stripping the expanded skill. The following examples illustrate the English phrase matching.

| Request | What Pi is asked to do |
| --- | --- |
| Which title should I choose? | Answer directly and let the extension queue the exchange. |
| Can we fit both visits within three hours? | Check a single total with `model`. For a more complex calculation, use `compare` with quoted inputs. |
| I'm torn between two priorities. | Contrast the strongest alternatives and ask only about a difference that changes the decision. |
| Should we migrate to SQLite? Cite the specification. | Check a relevant authorized local source and quote the decisive passage. |
| I choose B. Commit it. | Handle the request synchronously and confirm the receipt. |

Only the first route queues new notes. On all other routes the extension skips capture even if the assistant never calls a tool. It gives the current model guidance, so always check the returned evidence before relying on a conclusion. Short follow-ups, unfamiliar terminology and non-English requests can be misclassified. A conversation note can never create a formal commitment.

For technical and evidence prompts, the model can use `inspect` in an authorized workspace or `investigate` with named files for an evidence gap. When Pi exposes `read`, the extension limits it to three attempts that turn and caps each at 100 lines. This also affects unrelated reads in a matching turn. Pi's permissions still apply. For successful, nonempty text excerpts up to 16 KiB, the extension appends a reference such as `docs/spec.md#L8-L12` to the tool result using the lines actually returned. Images, failures and truncated results receive no reference. The model should quote the source and disclose missing evidence. The extension opens no files itself, starts no network search and grants no new permissions. The prompts guide the assistant's use of other tools. They do not sandbox Pi.

**What gets saved** — Each eligible exchange becomes one revision of a separate `pi-notes` decision. The question is the objective and the reply is the recommendation. These are unverified conversation notes. Use the workspace ID from the footer or `/prospector-status` to open the notes in Studio. Only confirmed revisions count as saved. The extension never silently rebases over other edits. Keep this workspace read-only outside Pi.

- One persistent Pi session maps to one notes workspace across restarts and tree navigation. A new session ID starts a separate workspace. Avoid concurrent writers to the same session.
- A normal completed reply can include successful Pi `read`, `grep`, `find` or `ls` calls. Tool output, thinking and the expanded Prospector skill body are excluded. Other tool runs, including MCP and shell writes, are skipped. Aborts, mixed user turns, images and messages larger than 16 KiB per field are skipped.
- Any ordinary eligible text can be saved, including unrelated questions and information repeated in the answer. Keep confidential material out of this chat. Common privacy phrases such as “don't save”, “temporary” and “private”, and some credential markers, turn capture off for the rest of that session. Detection is heuristic. For reliable isolation omit the extension or use `pi --no-session` from the start. Disabling capture leaves existing notes and already queued saves intact. Pi controls its own transcript and provider separately.

## Recovery

Pending message IDs and operation IDs live in Pi's session journal alongside save receipts. A normal exit waits for outstanding CLI writes. Each has a 15-second timeout. On a failed or unconfirmed write the queue stops in order and warns through the UI or stderr. Check the executable and keep the same [workspace store](../../docs/DECISIONS.md). Resume that Pi session with the extension to retry pending operations with the same IDs. Keep the original session file until confirmed. An external revision conflict requires manual reconciliation. A crash before the queue entry is written can lose the last capture.

## Tests

Run `node --test integrations/pi/capture.test.mjs integrations/pi/check.test.mjs` with Node 22.19 or newer. Set `PROSPECTOR_BIN` for the real CLI replay test. It uses a fresh temporary workspace directory. The other tests simulate Pi events and delayed or invalid replies without a provider.
