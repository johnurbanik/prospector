# Experiment lifecycle

A private workspace can run one experiment at a time. Each proposal states
the question, possible outcomes, decision effects, cost and exact inputs.
A numerical result describes the model and its requested range. Confirm
physical performance with separate evidence.

## Enable experiments

Both settings default to false. Use `prospector decision create --json -`
with the following request to start a saved decision.

```json
{
  "operation_id": "queue-start-1",
  "decision_id": "queue",
  "text": "Can a four-slot buffer absorb our repeated bursts?"
}
```

Substitute the returned workspace ID and latest revision in each edit. Give
every edit a fresh operation ID. To retry a lost response, resend the exact
request with the original operation ID. Each CLI command below reads JSON
from standard input.

Use `prospector decision settings --json -` to enable automatic execution.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "revision": 1,
  "operation_id": "queue-settings-1",
  "settings": {
    "enabled": true,
    "require_approval": false
  }
}
```

Settings replace the previous configuration. To review each job first,
set `require_approval` to true. To stop new runs, set `enabled` to false.
While disabled, experiments cannot start or probe Docker. Ordinary
calculations remain available. See [local experiments](LOCAL_EXPERIMENTS.md)
for the additional Docker policy and source selection.

## Use one result to choose a second test

Send this request to `prospector decision experiment --json -`. The first
model tests a service rate of four items per tick. If it drops any items,
the next model tests five items per tick with the same buffer and arrivals.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "decision_id": "queue",
  "revision": 2,
  "operation_id": "queue-bursts-1",
  "experiment": {
    "purpose": "Can we process four items per tick without losing any?",
    "outcomes": [
      {"label": "No drops", "effect": "Keep the current rate"},
      {"label": "Drops", "effect": "Test a faster service rate"}
    ],
    "expected_cost": "Eight simulated ticks",
    "fact_refs": [],
    "input": {
      "backend": "numerical",
      "spec": {
        "kind": "queue",
        "arrivals": [7, 7, 1, 1],
        "service_per_tick": 4,
        "capacity": 4,
        "repeats": 2
      }
    },
    "follow_up": {
      "metric": "dropped",
      "comparison": "at_least",
      "threshold": 1,
      "proposal": {
        "purpose": "Does processing five items per tick prevent drops?",
        "outcomes": [
          {"label": "No drops", "effect": "Trial the faster service rate"},
          {"label": "Drops", "effect": "Investigate more buffer capacity"}
        ],
        "expected_cost": "Eight more simulated ticks",
        "fact_refs": [],
        "input": {
          "backend": "numerical",
          "spec": {
            "kind": "queue",
            "arrivals": [7, 7, 1, 1],
            "service_per_tick": 5,
            "capacity": 4,
            "repeats": 2
          }
        }
      }
    }
  }
}
```

The first model drops four items across two bursts. The second drops zero.
Look for `result.value.metrics.dropped` on each successful job in
`experiments.jobs`. The second job's `parent_id` identifies the first.

- Omit `follow_up` for a single experiment. Only a successful numerical
  result can trigger a follow-up. Specify a [reported metric](NUMERICAL.md),
  a finite threshold and either `at_least` or `at_most`. Both comparisons
  include equality. Missing metrics never count as zero.
- The second proposal may use either enabled backend. It cannot contain
  another `follow_up`. Prospector checks both plans on submission and checks
  the second plan's original inputs again before scheduling it. Its linked
  assumptions include the first job's decision and fact references.
- If the comparison fails, the metric is missing, the second inputs change
  or the history fills, the first result remains available. Its
  `follow_up_note` explains the skipped step.
- A workspace holds up to 64 jobs. The complete proposal including its
  optional second step must fit in 64 KiB. Each step accepts up to 64
  live fact IDs and 2–16 distinct outcomes with at least two different
  decision effects.

## Approve, cancel or recover

When approval is required, submission creates a `pending` job. Review its
inputs and effects. Send its ID to `prospector decision approve --json -`.
A matched follow-up also starts as `pending`. It requires a new approval
using its own ID and the latest workspace revision.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "decision_id": "queue",
  "revision": 3,
  "operation_id": "approve-queue-1",
  "job_id": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
}
```

To cancel a pending or running job, send the same fields to
`prospector decision cancel --json -` with a fresh operation ID and current
revision. A second client can use `prospector decision get --json -` to
retrieve the current revision and job ID during a long run.

```json
{"workspace_id": "0123456789abcdef0123456789abcdef"}
```

The workspace saves a `running` job before starting its backend. A second
run cannot start until the first leaves that state. After an interruption,
cancel an abandoned running job before submitting a fresh proposal. Reopening
a workspace or retrying a saved operation never restarts the backend.

| Status | How to read the record |
| --- | --- |
| `pending` | Awaiting approval of these inputs |
| `running` | An execution attempt has been authorized |
| `succeeded` | Current output for the recorded inputs and scope |
| `failed` | Inspect the reason and any retained diagnostic output |
| `timed_out` | The run exceeded its time limit |
| `cancelled` | The owner stopped the job. Late publication is blocked |
| `stale` | Use for history only. Review the current inputs before a new run |

A settings change or a change to the decision, a linked fact or an input
file can make a job stale. Earlier published output remains under `result`.
Output arriving after the change is kept separately under `late_result`.
Neither can trigger a follow-up while the job is stale.

## Record an observation from another source

A failed, timed-out or stale job can retain an external observation, even
when experiments are disabled. For example, if the container runtime was
unavailable, keep the specification and attach a short excerpt from a
separate trial with `prospector decision import_result --json -`.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "decision_id": "queue",
  "revision": 8,
  "operation_id": "queue-observation-1",
  "job_id": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "observation": {
    "text": "The operator reported zero dropped items.",
    "quote": "trial 8, drops = 0",
    "source": "Bench log, trial 8",
    "scope": "One eight-tick trial at five items per tick"
  }
}
```

The job keeps its status and original result. Each entry in `observations`
records the import revision, `verification: "host_unverified"` and the
supplied `observation`. An import cannot start work, trigger a follow-up,
create a live fact or certify a bound. Keep sensitive details out of excerpts.

Each job accepts up to four distinct observations. All fields are required.
UTF-8 limits are 2,048 bytes for `text`, 4,096 for `quote` and 1,024 each
for `source` and `scope`. Only the excerpt accepts multiple lines or tabs.
