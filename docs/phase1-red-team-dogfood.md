# Phase 1 Red-Team Dogfood Brief

For: Opus 5.5 red-team reviewer (`t1cz`), relayed via orchestrator `t1c0`.
Gate: do not declare the Phase 1 review complete on code reading + library-level
probes alone. Phase 1 claims an agent-controllable surface — the `prospector`
binary (CLI in, JSON out; native MCP server is Phase 2 and is **not** required
yet) — so the review must drive that surface end-to-end, the way an agent user
would, before the final verdict is sent to `t1c0`.

## Required dogfood pass (binary-first)

1. **Build and drive the real binary**, e.g.:
   - `cargo run -p prospector-cli -- demo --check`
   - `cargo run -p prospector-cli -- demo --check --json` (parse the JSON with
     python/jq in shell; assert `workspace_id`, `feasible`, `cross_domain`,
     border `state`, DSM cycle, STNU wait rule fields are present and sane)
   - `cargo run -p prospector-cli -- check <crafted.json> [--json]` on graphs
     you author in temp files (outside the repo; do not commit fixtures).
2. **CLI/library parity:** for at least one crafted graph, confirm the CLI
   `--json` diagnostics match `WorkspaceSolver::analyze` on the same graph
   (feasibility, conflict domains, preferred relaxation).
3. **Adversarial inputs through the CLI only** (each as a finding with repro
   command + minimal JSON + expected vs actual):
   - malformed JSON, missing file, unknown command/target (exit codes, stderr)
   - pre-Phase-1 JSON missing `morphology_commitments` / argument `supports`
   - ghost references: locked dimension that does not exist, seam or
     `supports` naming unknown module/dimension/option, dangling DSM edges
   - border edges: hard overrun (minimum sum > ceiling) vs tail risk
     (upper envelope > ceiling) vs within — states must not be conflated
   - normative-only morphological incompatibility must **not** prune
     feasibility (Ritchey two-stage rule), empirical one must
   - arguments: rebutted/undercut claims, self-attacking argument,
     credulous-only acceptance in a rebuttal cycle
   - STNU: squeezed contingent window, negative cycle, contingent link with
     `lower < 0`, two contingent links into one event, empty temporal links
   - DSM: self-loop seam, two disjoint cycles, acyclic chain sequencing
   - empty graph `{}`, morphology-only graph, modules with no draws
   - panics anywhere on user input are P0 (`unwrap` on untrusted JSON fields)
4. **Timing sanity:** `demo --check` prints its own elapsed ms; sanity-check
   the solver pass is milliseconds-scale (process startup excluded). Flag any
   pathological blow-up you can trigger with a small crafted graph
   (e.g. many relaxable constraints -> MCS enumeration, large DSM tearing).
5. **Coverage honesty:** if a kernel behavior is reachable only via the Rust
   API and not through the CLI, say so explicitly as a finding/gap rather
   than implying the CLI pass covered it.

## Reporting

Classify each finding `[P0 Bug/Unsound]`, `[P1 Important Edge Case]`, or
`[P2 Polish]`, each with: repro command, minimal input, expected vs actual
output excerpt. No finding without a repro. Finish with the existing
`deck msg send t1c0 "Opus red-team review complete: ..."` summary, noting
explicitly that the binary dogfood pass was (or was not) completed.
