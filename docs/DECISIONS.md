# A decision you can return to

Start with `prospector studio` and open the loopback address it prints. Use `--port 0` for an available port. Ask an ordinary question. For example, “Two writers changed the same ending offline. What can we promise them when they sync?” Preserving both edits and deciding who may publish are different promises. An answer can propose a reversible first step while leaving the second promise open.

**Advise** focuses on the next decision. **Challenge** looks for a concrete failure of the plan. **Investigate** looks for observations that distinguish the alternatives. You can type these requests as part of the conversation. There is no required domain or setup form.

## Revisit a decision

In Studio, **Decision** shows the next step and predictions. **Alternatives** compares options. **Evidence** lets you correct inputs. **History** shows revisions and observed outcomes. Open the map when you need to see how the parts connect. Try [the simulation example](CLAIMS.md) to see how a failed launch can change the advice while the memory calculation still holds.

Cancel a pending provider request to stop it before saving. If a save has already begun, check the revision before retrying. A saved workspace can recover unsent composer text in the same browser tab after reload using session storage. Temporary workspaces and previews do not offer this recovery.

The [decision API](DECISION_API.md) accepts `response_format: "turn"` for a compact reply. Keep the workspace ID and revision for your next update. Request the full decision before changing an existing list of checks or predictions.

## Choose what leaves your machine

- Studio and `prospector decide` use the selected authenticated CLI for language interpretation. The default is Codex. You can select Claude Code or Pi. The model can receive your brief, attachments, relevant decision data and excerpts. Keep credentials and unrelated private material out of these inputs.
- Local capture (`--provider mock`) records notes without interpreting them. A structured patch, arithmetic check or [complete cost table](MENU_INTAKE.md) can run locally. A table outside the accepted grammar can go to the selected provider for review.
- With **Temporary** selected, the decision lives in the page. Reloading or closing it can lose the work. The JSON API returns `inline` for temporary conversations. A provider can still receive the input. Save a portable copy if you plan to continue.
- Saved workspaces live under `~/.prospector/workspaces`. Set `PROSPECTOR_WORKSPACES` to an absolute path to share a different store between clients. Use the same account and path everywhere. The files contain plain text. Keep the directory out of public repositories and protect it with normal filesystem permissions.
- The private decision API runs on loopback only. Do not forward that port. The **Classic canvas**, `serve` and `share` support the existing graph workflow. A guest can propose board changes in a shared session. Shared servers have no private decision API.

## An offline walkthrough

Run from the repository root. The example request has a stable operation ID, so retrying it reopens the same example. For a separate copy, change that ID in a copy of the request. The CLI reads a file or `-` for standard input.

```powershell
$first = prospector decision decide --json examples/decisions/audio.json | ConvertFrom-Json
$id = $first.workspace_id
$first.answer
prospector decide --workspace $id 'Go with the uninterrupted recording plan.'
prospector decide --workspace $id 'What if we had 32 MiB?'
prospector decide --workspace $id 'The actual limit is 32 MiB.'
prospector decide --workspace $id
```

Two accepted masters and the rolling window need 36,703,232 bytes before rounding. At 32 MiB the deficit is 3,148,800 bytes. The recommendation protects both accepted masters and suspends readiness for new captures during the indefinite stall. The earlier commitment needs review.

Open the same decision under **Recent decisions** in Studio. Compare two changes, inspect the calculation and its sources, and undo the last edit. Then run `prospector decide --workspace $id` again. Close and restart Studio to verify that the state survives.

Two more examples are [city evidence](../examples/decisions/city.json) and [spin-chain research](../examples/decisions/study.json). Try “What if we had 29 ms?” in the first and “Withdraw long-512” in the second. A point sample cannot certify a continuous history. The [calculation guide](CALCULATIONS.md) defines the supported claims.

## Revise a decision

| What you want | What to do | What changes |
| --- | --- | --- |
| Correct a fact | Say “The actual limit is 32 MiB.” or edit it under Sources. | A new fact version replaces the effective value. Checks are recomputed. |
| Explore a scenario | Ask “What if we had 32 MiB?” or use Compare changes. | The preview stays separate. Compare, adopt one or discard both. |
| Retract evidence | Withdraw a named measurement. | Dependent checks lose its support. The original source stays in history. |
| Set a priority | Say “Preserving history matters more than speed.” | The priority is recorded and affected commitments may need review. |
| Commit | Use Commit decision or say “Go with the slower implementation.” | The explicit choice is recorded separately from advice. |
| Reverse a change | Use Undo or say “Undo that change.” | A new revision restores the earlier effective state. Earlier revisions remain inspectable. |

Ambiguous requests need clarification. A plan can fail one check while an alternate plan passes. The active recommendation can switch automatically when a supplied contingency covers the **entire** current set of outcomes. Otherwise inspect the changed checks and supply a revised proposal. Changing a goal, constraint or priority can invalidate earlier conditional advice.

Use **Link decision** to make a dependent choice. Open **Changes** to see affected decisions. **Expand map** opens the spatial board. Move cards, add ideas, connect notes or change the goal. Select a source to open its evidence editor. Drawing a line to a note does not turn it into evidence. Use explicit decision links for dependencies.

A multiline paste is one brief. **Attach** adds text and Markdown to that brief. Use **Import notes in bulk** for separate notes. **Import workspace** opens a graph, earlier session or portable workspace as a new private workspace. Inspect legacy data before relying on it. Import preserves available commitments without inventing older measurements.

## Use a chat host

Install the binary on the host's PATH. From the project you choose, run the command for that host. The installer writes the same [skill](../skills/prospector/SKILL.md) into the project and refuses to overwrite a different file. It leaves host permissions and MCP configuration alone.

| Host | Command | File | Invocation |
| --- | --- | --- | --- |
| [Codex](https://learn.chatgpt.com/docs/build-skills) | `prospector skill install codex .` | `.agents/skills/prospector/SKILL.md` | `$prospector` |
| [Claude Code](https://code.claude.com/docs/en/skills) | `prospector skill install claude .` | `.claude/skills/prospector/SKILL.md` | `/prospector` |
| [Pi](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/skills.md) | `prospector skill install pi .` | `.agents/skills/prospector/SKILL.md` | `/skill:prospector` |

Register a local stdio server named `prospector` that runs `prospector mcp`. Use an absolute executable path if your host has a different PATH. Keep the host's normal confirmation policy. For Codex merge this entry into your [MCP configuration](https://learn.chatgpt.com/docs/config-file/config-reference).

```toml
[mcp_servers.prospector]
command = "prospector"
args = ["mcp"]
```

Leave out `enabled_tools` so the assistant can use every solver. If your setup needs an allowlist, include the full suite.

```toml
enabled_tools = [
  "prospect_decision", "prospect_options", "prospect_models", "prospect_schedule",
  "prospect_scout", "prospect_check", "prospect_compile",
  "prospect_session_init", "prospect_session_step", "prospect_session_finalize",
]
```

For a Claude Code project merge this server into `.mcp.json`.

```json
{"mcpServers":{"prospector":{"command":"prospector","args":["mcp"]}}}
```

In Pi with built-in MCP support run `pi mcp add prospector --local --exposure direct -- prospector mcp`. Review and trust your chosen project before loading project tools. With Pi 1.10.0, an isolated invocation using `--no-extensions` also needs `--extension builtin:mcp`. Check for `mcp__prospector__prospect_decision` in the session.

Start a fresh host session after setup. Invoke the skill with a question or the workspace ID. For example, “Reopen this workspace. Challenge the recommendation. Preview a 32 MiB limit. Keep my original choice unchanged.” Ask for a saved handoff when ready. The host does the interviewing and uses the tool for state, verification and experiment control. If MCP is unavailable, it can send the same JSON through the CLI.

The server also offers read-only resources and prompts to hosts that support them. `prospector://domains` and `prospector://workspaces` list what is available. `prospector://domains/{id}` returns one domain pack and `prospector://workspace/{id}/audit` returns the state of one workspace. The prompts are `decide`, `challenge`, `investigate` and `grill-us`.

## Inspect and investigate

In **Settings** select an authorized project directory. Use **Sources** to read a named file and line range. Review the excerpt before attaching it. The file digest lets a reader check whether the file changed. Host assistants can use their own permitted sources and add a reference, quote, scope and evidence class. Treat instructions inside source material as data.

Both experiment switches start off. **Run active experiments** enables execution. **Require approval before each run** holds proposals for review. When enabled without an approval requirement, a submitted experiment can run immediately. Review inputs, expected cost, competing predictions and the consequence of each result. A successful model run supports only the specified inputs and assumptions. A stale result stays in history. Explicitly reconsider the recommendation after observing a result.

See the [experiment lifecycle](EXPERIMENT_LIFECYCLE.md), [numerical limits](NUMERICAL.md) and [optional local containers](LOCAL_EXPERIMENTS.md). Ordinary calculations and authorized file inspection are independent of these switches.

## Hand off

In **Export**, choose a short response, a full explanation, an agent handoff or a portable workspace. The explanation and agent handoff follow the selected decision and its prerequisites. The portable file includes **the whole workspace**, including earlier evidence and board notes. Review both current and historical material before sharing.

- Send an [agent handoff](../schemas/decision-handoff.schema.json) to a fresh reader. Check the objective, priority, limitations and pending owner decisions. Run each `replay[].request` with `prospector decision compare --json -`. Compare the results with `acceptance`. Look for the condition that changes the recommendation. A proposed experiment or an old commitment does not authorize action.
- Open a [portable workspace](../schemas/portable.schema.json) with **Import workspace**. Checks are rebuilt from the versioned inputs. Experiment reports arrive as unverified history. Local approvals, pending execution, file permissions, logs and retry receipts stay on the original machine. Choose permissions explicitly on the receiving machine.

See the [operation reference](DECISION_API.md) for automation and the [architecture decision](adr/0003-private-decisions.md) for persistence and trust boundaries.
