# ADR 0003 · Private decisions across clients

## Context

A user may explore a choice in a chat host, inspect a calculation on the board, receive contradictory evidence weeks later and need a revised recommendation. The old session already stores the graph and elicitation state. A transcript alone cannot identify the current source for a constraint or distinguish a hypothetical from a correction.

## Decision

Extend `ElicitationSessionState` with an optional, versioned decision history. Keep the graph and deterministic kernels in Rust. Treat each provider as a source of proposals. A host that already conducts the conversation supplies structured patches over MCP or the CLI. Private Studio embeds its assets in the same executable. The original graph, session commands and guest board remain available.

### State transitions

1. Parse one versioned request. Reject duplicate fields, unknown operations and mixed edits.
2. Read the requested workspace snapshot. Check its revision. Temporary requests carry state in the response and have no execution authority.
3. Project a patch on a copy. Resolve explicit owner acts locally where unambiguous. For an ordinary language turn, a subscription provider may propose a patch. Provider output gets validation and at most one repair.
4. Update facts by stable ID. Verify links, reject dependency cycles, recompute affected checks and propagate review through linked decisions. Conditional advice must match the complete set of check outcomes. Preserve the owner's commitment even when it becomes untenable.
5. A preview returns here. A save locks a stable sibling of the state file, checks for a retry, rereads the revision and replaces the state and receipt together. An unavailable lock is an error. A change applied to a different revision is a conflict. Slow model calls and experiments stay outside the lock.
6. For execution, persist the reviewed job and claim before starting the backend. Completion records the observed outcome under a fresh revision after rechecking the inputs. A cancelled or stale job cannot grant permission for a follow-up.

The spatial board is a projection. A movement updates layout. Editing the goal or correcting an excerpt uses the same revision engine as a conversational edit. Manual ideas have no standing as supplied facts. The private API is unavailable on the guest and classic servers.

### Authorship and trust

The person owns preferences, commitments, access and approval. Providers can propose checks, alternatives, observations and hypotheses. A provider cannot approve work, configure execution, assign its own check results or commit a choice. A trusted local client can act for the owner. MCP clients must obtain explicit authorization to change numerical policy or approve a job. Configure project access and container settings directly in Studio or the CLI.

Ordinary deterministic checks have no execution policy. Numerical experiments have separate bounded operations and budgets. The optional container adapter needs approved local images, an isolated snapshot, capability checks and explicit settings. A numerical simulation describes a model. An external result is an unverified observation until reviewed.

### Portability

The short answer, explanation and agent handoff select a decision and its prerequisites. An agent handoff retains the existing bundle fields, adds checks, limitations, active and withdrawn evidence, conditions and replay requests. The portable workspace retains all effective versions, graph and layouts needed for continued editing. Import discards cached answers and derives the checks again at each revision. Historical experiment reports cannot create jobs, approvals or permissions. A legacy graph becomes one baseline without invented source history.

## Consequences

Local files are sufficient for continuation and retry handling. Clients must handle revision conflicts and select the same data directory. Copy a portable workspace to move between machines. A handoff can contain sensitive excerpts and history. Check its scope before sharing. The finite kernels can establish a result within a supported model. The owner still needs to check that the model represents the real problem.

The [operation reference](../DECISION_API.md) describes the transport. The [evaluation protocol](../../benchmarks/grill_me_eval/v3/README.md) separates correctness, client behavior and comparative owner outcomes.
