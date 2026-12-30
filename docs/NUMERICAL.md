# Bounded numerical experiments

Use `prospector_core::numerical::run(&spec, &cancel)` to check a small model
without changing a workspace. The examples below are the JSON representation of
`NumericalSpec`. Keep the input, units, assumptions and seed with the result.
A result describes the supplied model. Real-world measurements and guarantees
need their own evidence.

Each result records the experiment `kind`, actual work in `steps`, named
`metrics` and an ordered array of `points` with numeric `x` and `y` fields.

## Sweep a parameter

Suppose a machine starts at 12 units per hour, gains two per extra worker and
can produce at most 19. How much does the fourth worker add?

```json
{"kind":"sweep","start":1,"step":1,"count":4,"expression":"x 2 * 12 + 19 min"}
```

The points give 14, 16, 18 and 19 units per hour. The fourth worker adds one.
The `count`, `min`, `max` and `mean` metrics cover the whole sweep.

Expressions use postfix notation. Separate tokens with ASCII whitespace.
For example, `x 2 * 12 +` means `(x × 2) + 12`. A binary operation uses the
earlier operand on the left. The expression must leave exactly one number.

| Tokens | Meaning |
| --- | --- |
| `x` | Grid value or zero-based simulation trial number |
| `-2.5`, `3`, `1e-6` | Examples of finite numeric literals |
| `+`, `-`, `*`, `/`, `min`, `max` | Binary arithmetic |
| `abs`, `floor`, `ceil` | Unary arithmetic |
| `<`, `<=`, `>`, `>=` | Comparison returning 1 for true and 0 for false |
| `rand` | Next uniform draw in [0, 1) in a seeded simulation |

## Find the first sufficient setting

If each worker handles 50 units per hour, how many reach 180?

```json
{"kind":"threshold","start":1,"step":1,"count":4,"expression":"x 50 *","target":180,"comparison":"at_least"}
```

Three workers reach 150. Four reach 200. The result preserves both observations.

```json
{
  "kind": "threshold",
  "steps": 16,
  "metrics": {
    "evaluated": 4, "found": 1,
    "failing_x": 3, "failing_y": 150,
    "first_x": 4, "first_y": 200
  },
  "points": [{"x":3,"y":150},{"x":4,"y":200}]
}
```

Use `at_least` or `at_most` for inclusive comparisons. Both sweep and
threshold visit `start + i × step` with `i` starting at zero. A threshold stops
at the first passing point, so even a nonmonotonic response is valid. When the
first point passes, there is no failing point. If the search exhausts its grid,
`found` is 0 and only the last failure is retained. That conclusion is limited
to the requested grid. This operation has no implicit knowledge of workspace
locks, costs or other constraints.

## Replay a sampled outcome

Assume two independent delays, each uniform from zero up to one second.
Estimate the fraction of trials longer than 1.5 seconds.

```json
{"kind":"simulation","seed":42,"trials":10000,"expression":"rand rand + 1.5 >"}
```

This seed gives 1,272 exceedances, so `mean` is 0.1272. Each `rand` consumes a
new SplitMix64 value. Its high 53 bits divided by 2⁵³ give the draw. The
`count`, `min`, `max` and `mean` metrics cover every trial. The points retain
the first 256 trials at most. The same input replays the same sequence.

## Check repeated bursts

A microscope sends 420 frames per second for eight seconds, then 120 per
second for 52 seconds. Repeat that minute three times with a 2,048-frame
buffer. Each array entry represents one second.

```json
{
  "kind": "queue",
  "arrivals": [
    420, 420, 420, 420, 420, 420, 420, 420, 120, 120,
    120, 120, 120, 120, 120, 120, 120, 120, 120, 120,
    120, 120, 120, 120, 120, 120, 120, 120, 120, 120,
    120, 120, 120, 120, 120, 120, 120, 120, 120, 120,
    120, 120, 120, 120, 120, 120, 120, 120, 120, 120,
    120, 120, 120, 120, 120, 120, 120, 120, 120, 120
  ],
  "service_per_tick": 180,
  "capacity": 2048,
  "repeats": 3
}
```

The queue starts empty. Each tick adds arrivals, serves up to the service
limit and drops the waiting excess above capacity. The backlog carries across
cycles. The points show actual end-of-tick backlog for up to 256 ticks,
numbered from 1. The model stops at the final tick with no extra drain period.

| Metric after three minutes | 180 frames/s | 150 frames/s |
| --- | ---: | ---: |
| `arrivals` | 28,800 | 28,800 |
| `served` | 28,800 | 27,000 |
| `dropped` | 0 | 1,312 |
| `peak_backlog` | 1,920 | 2,048 |
| `final_backlog` | 0 | 488 |
| `peak_required` | 1,920 | 3,360 |
| `peak_tick` | 8 | 128 |
| `final_required` | 0 | 1,800 |
| `first_overflow_tick` | absent | 8 |
| `first_drained_tick` | 40 | absent |

For the actual queue, `served + dropped + final_backlog = arrivals`. A second
calculation retains every frame to measure the buffer required. It supplies
`peak_required`, the first tick of that peak, `final_required` and the first
tick when positive backlog returns to zero. At 150 frames/s the first burst
alone needs 2,160 slots. The lossless backlog grows by 600 frames each minute.
At 180 frames/s the buffer has 128 slots to spare under this arrival pattern.
Testing a physical codec still requires checking frame identity and order.

## Bounds and failures

| Limit | Maximum |
| --- | ---: |
| Sweep points | 1,024 |
| Threshold candidates, simulation trials or total queue ticks | 100,000 |
| Entries in one queue cycle | 1,024 |
| Expression size | 1,024 bytes and 128 tokens |
| Work per run | 1,000,000 steps |
| Elapsed time per run | 1 second |
| Seed, total arrivals, capacity or service per tick | 9,007,199,254,740,991 |

Each sample costs one step plus one per expression token. Each queue tick
costs one step. The full requested search must fit the work budget even if it
might stop early. Counts and grid increments must be positive. Queue quantities
and seeds are nonnegative integers. The kernel uses a fixed 128-number stack,
bounded traces and running aggregates. It executes only the listed operations.
There is no file, network or process access. Callers should limit encoded input
size before deserialization.

`NumericalSpec::validate()` checks structure, syntax and planned work.
`run` also checks every visited grid point and intermediate result. Arithmetic
uses binary64, so use scaled integer units for exact boundaries where possible.
Division by zero, overflow, non-finite values and duplicate grid points fail
the run. Setting the supplied `AtomicBool` to true requests cancellation.
The kernel checks the flag and elapsed time before and after execution and
between samples or ticks. A failed run returns an error without partial results.
