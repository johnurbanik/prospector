# Automatic conversation notes for Pi

Use this optional extension in a **dedicated, persistent decision chat**. From the repository root, start Pi with the v4 Prospector executable on PATH. To choose another location, set `PROSPECTOR_BIN` to an absolute executable path first.

```sh
pi -e ./integrations/pi/index.ts
```

The extension announces automatic conversation capture to the [shared skill](../../skills/prospector/SKILL.md). Ask an ordinary advice question. Pi can answer directly. After the answer, the extension queues the prompt and visible reply and starts a local `prospector decision decide --json -` process in the background. The structured patch needs no second provider. Explicit saves, formal checks, revisions, commitments and previews still use the assistant's synchronous Prospector tools. Keep those tools available.

**What gets saved** — Each eligible exchange becomes one revision of a separate `pi-notes` decision. The question is the objective and the reply is the recommendation. These are unverified conversation notes. Use the workspace ID from the footer or `/prospector-status` to open the notes in Studio. Only confirmed revisions count as saved. The extension never silently rebases over other edits. Keep this workspace read-only outside Pi.

- One persistent Pi session maps to one notes workspace across restarts and tree navigation. A new session ID starts a separate workspace. Avoid concurrent writers to the same session.
- A normal completed reply can include successful Pi `read`, `grep`, `find` or `ls` calls. Tool output, thinking and the expanded Prospector skill body are excluded. Other tool runs, including MCP and shell writes, are skipped. Aborts, mixed user turns, images and messages larger than 16 KiB per field are skipped.
- Any ordinary eligible text can be saved, including unrelated questions and information repeated in the answer. Keep confidential material out of this chat. Common privacy phrases such as “don't save”, “temporary” and “private”, and some credential markers, turn capture off for the rest of that session. Detection is heuristic. For reliable isolation omit the extension or use `pi --no-session` from the start. Disabling capture leaves existing notes and already queued saves intact. Pi controls its own transcript and provider separately.

## Recovery

Pending message IDs and operation IDs live in Pi's session journal alongside save receipts. A normal exit waits for outstanding CLI writes. Each has a 15-second timeout. On a failed or unconfirmed write the queue stops in order and warns through the UI or stderr. Check the executable and keep the same [workspace store](../../docs/DECISIONS.md). Resume that Pi session with the extension to retry pending operations with the same IDs. Keep the original session file until confirmed. An external revision conflict requires manual reconciliation. A crash before the queue entry is written can lose the last capture.

## Tests

Run `node --test integrations/pi/capture.test.mjs` with Node 22.19 or newer. Set `PROSPECTOR_BIN` for the real CLI replay test. It uses a fresh temporary workspace directory. The other tests simulate Pi events and delayed or invalid replies without a provider.
