# Track predictions through a revision

In Studio, open the decision and choose **Add a prediction**. Link its
supporting facts, checks or earlier predictions. Describe what would make
you reconsider. After the test, choose **Record outcome**.

## Try a simulation budget

Send this synthetic example to `prospector decision decide --json -`.

```json
{
  "operation_id": "simulation-1",
  "patch": {
    "objective": "Can the simulation run on one device?",
    "facts": [
      {"id":"grid","text":"Grid allocation","value":64,"unit":"MiB","quality":"exact","source":"Design","quote":"64 MiB"},
      {"id":"limit","text":"Memory budget","value":128,"unit":"MiB","quality":"hard_bound","source":"Scheduler","quote":"128 MiB"}
    ],
    "checks": [
      {"id":"fits","label":"Grid fits","rule":{"kind":"compare","left":{"fact":"grid"},"op":"le","right":{"fact":"limit"}}}
    ],
    "claims": [
      {"id":"capacity","text":"The grid fits.","checks":["fits"]},
      {"id":"launch","text":"The simulation will start.","depends_on":["capacity"],"reverse_if":"the runtime needs extra scratch space."}
    ]
  }
}
```

Record an observation with a separate `decide` request. Substitute the
returned workspace ID and current revision.

```json
{
  "workspace_id": "WORKSPACE_ID",
  "revision": 1,
  "operation_id": "simulation-2",
  "patch": {
    "outcome": {"claim_id":"launch","verdict":"contradicted","text":"Scratch allocation failed during startup."}
  }
}
```

The grid still fits. The launch prediction is contradicted. Each entry in
`decision.outcomes` stores the report revision, prediction text, claim ID,
verdict and observation. Review the model, add the scratch requirement and
revise the prediction. Earlier outcomes retain the original wording.

## Read the results

- `supported` means the declared dependencies hold. Prospector cannot verify
  whether a free-text conclusion follows or whether the model is complete.
- `contradicted` indicates a failed linked check or a reported contradiction
  for that claim ID and prediction text.
- `unresolved` indicates missing, withdrawn, unverified or changed direct
  evidence, an inconclusive report, an inconclusive check or a prerequisite
  that needs review. A contradicted prerequisite leaves the dependent claim
  unresolved. A contradiction on the claim itself takes precedence.

Use `facts` for a qualitative assertion tied to an observed or supplied
source. Direct links compare against the first version containing that
claim definition, so editing the source calls for revision. Use `checks` for
a relationship that can be evaluated again with corrected values.
The `reverse_if` field is a written review trigger. Use a check for an
executable threshold.

By default an open claim suppresses advice and flags an existing commitment for owner review.
In Studio, choose **Advice depends on** to select required predictions. With the API,
send `"advice_claims":["launch"]` in the patch. The selected predictions and
their prerequisites gate advice. Evidence used solely by a separate prediction can
change without reopening the commitment. Its failed prediction stays visible.
Unclassified facts, standalone checks and decision dependencies remain relevant.
Contingencies, menu and joint comparisons keep the full evidence requirement.
Omit the field to keep the scope or use `[]` to restore the default.
The full view reports the effective checks and blocking prediction under `advice_support`
when a selection exists.

A `confirmed` report cannot override conflicting evidence or earlier
reports. Record a new prediction when the scope changes. Use `undo` to
reverse the latest mistaken edit. Local revisions reuse checks with the
same definition and input revisions. Portable import replays observations
and rebuilds calculations and derived `claim_results` from history.

Omitting `claims` preserves the list. Supplying it replaces the full list
of up to 64 claims. Use distinct IDs and at least one link per claim.
References must exist and form an acyclic graph within the decision.
`outcome` must be sent alone, against an existing claim. The accepted
verdicts are `confirmed`, `contradicted` and `inconclusive`.
