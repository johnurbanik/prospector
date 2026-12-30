# Choosing the next action

The Rust API lives in [reasoning.rs](../crates/prospector-core/src/reasoning.rs).
`select_action(&input, &owners)` returns a proposal and a reason. It runs no
tools and writes no history. The host supplies current owner choices separately.

## A choice about publication

Use this JSON as the `ReasoningInput` argument.

```json
{
  "alternatives": ["Publish one version", "Keep the scene unresolved"],
  "counterexamples": ["Sync can converge while hiding one writer's ending."],
  "candidates": [
    {
      "id": "keep",
      "kind": "recommend",
      "text": "Save both versions before syncing.",
      "reason": "Both policies preserve each writer's work."
    },
    {
      "id": "visibility",
      "kind": "ask",
      "owner": "publishing",
      "text": "Who chooses the visible ending?",
      "reason": "The policy determines whether publication must wait.",
      "outcomes": [
        {"label": "automatic", "consequence": "Publish one ending and keep both in history."},
        {"label": "editor", "consequence": "Show both and block publication pending selection."}
      ]
    }
  ]
}
```

The second argument is a list of `OwnerChoice` records.

```json
[
  {"id":"publishing","question":"Who chooses the visible ending?","status":"open","consequential":true}
]
```

The result selects `visibility` and preserves both consequences. The host
can present the shared step immediately. The owner may reject both options.
When the host changes the status to `settled`, the same proposals select
`keep` and stop. An `ask` always requires a known owner choice.
`factual`, settled and inconsequential choices never prompt for approval.
Every open consequential choice appears in `open_owners`. The first takes
precedence, using the host's question even if the agent omits it.

## Ordinary conversation

The workspace builds a temporary set of action candidates during
`Decision::select` when a turn supplies no candidates, table, menu or joint
model. A recommendation can become the next step when the current checks
pass or a matching contingency covers the result. An alternative can
prompt exploration and a counterexample can guide a challenge. A next
test with no consequence mapping stays explicitly uncertain.

For example, suppose storage is unresolved and timing passes. The solver
compares the recorded advice for storage passing and failing **while timing
still passes**. If those branches say “keep raw” and “compress”, inspecting
storage could change the decision. A branch where timing also fails cannot
fill a missing answer. These candidates are rebuilt after edits and never
replace author-supplied proposals or owner commitments.

An open consequential owner choice still yields an `ask` in
`selection.action`. When a separate inspection or calculation has
decision-changing outcomes, `selection.immediate` can describe that work
alongside the question. With a loss table only the selected policy's next
step qualifies. An owner-linked check or active experiment cannot be proposed
as an independent step. Neither field grants permission to run anything.

## Qualitative decisions

Use `explanations`, `alternatives` and `counterexamples` to preserve competing
accounts, options and failure cases for the host. Put proposals in
`candidates`. Give each check a prediction for each outcome and describe
what would change in `consequence`.

* A check with different known consequences takes priority. With no supplied
  costs the selector tries `inspect`, `calculate`, then `experiment`.
  Proposal order resolves ties within each kind.
* A complete mapping with identical consequences suppresses a check.
  Fewer than two outcomes or a missing consequence leaves the check in
  `unknown_consequences`. The host can offer provisional advice while
  `stop` stays false. A common first step cannot settle an owner choice.
* Use `select_action_for(&input, &owners, intent)` to change the default
  `advise` behavior. `investigate` prioritizes a check with incomplete
  consequences over a recommendation. `challenge` prioritizes an explicit
  challenge proposal after owner choices.
* Multiple recommendations without a comparison rule remain unresolved.
  An `explore` proposal can show the tradeoff. If no action is selected,
  read `reason` and `stop` to distinguish missing information from a finished
  decision.

## Comparing finite costs

Provide a table only when the actions and states are explicit, every test is
available, and all losses and costs have a defensible common unit. Each
vector follows the order of `states`. Tests give one deterministic result
per state. `assess_table(&table)` accepts a `DecisionTable` directly.
This synthetic example uses hours.

```json
{
  "states": ["00","01","10","11"],
  "probabilities": [0.25,0.25,0.25,0.25],
  "actions": [
    {"id":"standard","losses":[6,6,6,6]},
    {"id":"fast","losses":[16,16,16,0]}
  ],
  "tests": [
    {"id":"first","cost":0.5,"outcomes":["fail","fail","pass","pass"]},
    {"id":"second","cost":0.5,"outcomes":["fail","pass","fail","pass"]}
  ],
  "depth": 2
}
```

Acting now costs 6 hours. Checking once and then acting costs 6.5.
Checking the second requirement only if the first passes costs 5.25
in expectation. The policy selects `standard` after any failure and
`fast` after two passes. The expected saving is 0.75 hours under these
assumptions. Setting `depth` to 1 selects `standard` immediately.

For `select_action`, place this object in `input.table`. Bind every action
ID to a `recommend` candidate and every test ID to an `inspect`, `calculate`
or `experiment` candidate. The table must cover all such candidates. If a
check also includes prose outcomes, their labels must match the table.

* With probabilities the selector minimizes expected loss. Zero-probability
  branches are omitted. Without probabilities it minimizes worst-case
  regret by subtracting the best attainable loss in each state before
  taking the worst case. Both objectives include costs along each path.
* `dominated` lists actions for which another action costs no more in every
  state and less in at least one. `stop_action` and `stop_value` describe
  acting now. Each test reports `one_step`, the cost of testing once,
  `value`, the cost with conditional follow-ups, and `reduction` from
  stopping. A negative reduction means the test costs more than it saves.
* Follow `policy.next` and then the matching `policy.outcomes` entry. A leaf
  names a terminal action. Branch values exclude costs already paid.
  Stopping wins ties. Equal test policies favor the better one-step result,
  then input order. Tied terminal actions use input order. These tie rules
  give reproducible results and establish no owner preference.
* The model supports 1–64 states, 1–32 actions, up to 16 tests and depth 1
  or 2 (default 2). Use an explicit empty `tests` array when none are
  available. Costs and losses must be finite and nonnegative. Supplied
  probabilities must lie in [0, 1] and sum to 1 within 1e-9.
* Use distinct IDs within each list and across actions and tests. Keys and
  outcome labels take up to 128 UTF-8 bytes, prose up to 2048 bytes per
  entry. Each context list, the candidates, owner choices and each
  candidate's outcomes allow up to 64 entries. Invalid input returns an
  error. Omit the table for incomparable commitments or incomplete costs.
