# Check a decision against the current facts

Use `prospector_core::solvers::calculation::compute(&rule, &facts)` for a
bounded comparison or a joint test of clock ratios. The first argument is a
`Rule`. The second is a `BTreeMap<String, Input>` keyed by stable fact ID.
The function reads only its arguments and returns an `Evaluation`.

Use `rule.references()` to get the sorted, distinct dependencies, including
controls and missing inputs. The caller selects the current, confirmed
revision of each fact for the same scope and assignment. Omit withdrawn,
hypothetical, ambiguous and superseded revisions. Reject conflicting or
duplicate IDs before constructing the map. Recompute after any change. For a
preview, change a copy of the map.

The caller retains each original quotation and revision with the fact ID.
The calculator records the ID, supplied number, unit and evidence class in
`assumptions`. It cannot inspect the quotation, determine whether an
experiment was independent or prove that the supplied facts cover every
cost. The worked examples below use synthetic inputs.

## Can a 32 MiB buffer keep both captures?

Two overlapping 45-second takes pin 17,326,080 bytes. Assume perfect sharing,
120 ms between endpoints, a later disjoint rolling window and a fixed
metadata reservation. Compare the minimum required storage with the cap.

Use this rule.

```json
{
  "kind": "compare",
  "left": {"add": [{"fact":"pinned"}, {"fact":"rolling"}, {"fact":"reserve"}]},
  "op": "le",
  "right": {"fact":"cap"}
}
```

Supply these facts.

```json
{
  "pinned":  {"value":17326080, "unit":"bytes", "quality":"exact"},
  "rolling": {"value":17280000, "unit":"bytes", "quality":"exact"},
  "reserve": {"value":2, "unit":"MiB", "quality":"exact"},
  "cap":     {"value":32, "unit":"MiB", "quality":"hard_bound"}
}
```

The test returns `failed`. The 36,703,232-byte minimum exceeds 33,554,432
bytes by 3,148,800. Even 35 MiB leaves a gap of 3,072 bytes. Page alignment,
callback timing, writer recovery and later captures need separate evidence.

To model elapsed stall time, multiply the byte rate by the sum of the
duration, spacing and the lesser of stall time and duration. Add the
reservation once. With 48 kHz, two channels and four bytes per sample, the
idealized 32 MiB case reaches zero margin after 36.8 seconds.

## What can a comparison prove?

Use `{"fact":"id"}` for quantities and limits. Use `add`, `mul`, `min` or `max` with a
nonempty array of expressions. Use `sub` or `div` with exactly two operands.
`floor` takes one expression directly. The operations accept no executable
text. `op` accepts `lt`, `le`, `eq`, `ge` and `gt`.

A fixed number of copies can be a positive integer multiplier. For example,
`{"mul":[10,{"fact":"visit"}]}` tests a design with ten visits. A fixed
positive integer divisor works the same way. Each coefficient must fit in
32 unsigned bits. Prospector prints these dimensionless assumptions with
the result. Every operand tree still needs evidence. Keep counts that may
change in facts with unit `1` so a correction will recompute the model.

| Evidence class | Treatment |
| --- | --- |
| `exact` | Fixed number. |
| `hard_bound` | A single value is a fixed contractual number such as a cap. Supply `value` and `upper` for a closed range of possible values. |
| `point` | A direct observation on the left can falsify a fixed or bounded requirement on the right. A passing point or a calculation involving points remains unresolved. |
| `estimate` | The calculator reports the arithmetic as a scenario and leaves the guarantee unresolved. |
| `sample`, unknown class or missing fact | The calculator withholds the comparison. |

An upper estimate of an actual cost needs a justified lower endpoint before
it can be modeled as a hard interval. A single budget ceiling states the
ceiling itself. A sum of separate percentiles cannot certify the joint
percentile. Supply a joint bound or get the missing observation.

An inequality is `met` if every allowed value satisfies it and `failed` if
every value violates it, subject to the evidence rules above. Overlapping
possibilities are `unresolved`. Interval arithmetic treats separate uses of a
quantity independently. This conservative enclosure can leave a correlated
expression unresolved. The `detail` keys are `left`, `right`, signed `margin`
and nonnegative `gap`. A range uses suffixes `_low` and `_high`. Equality
uses negative absolute difference as margin. A strict inequality fails at
zero margin even with zero gap.

### How many raw entries can wait for compression?

For a 500 MiB history cap, known inline storage of 519,342,080 bytes and an
extra eight bytes per queued entry, the arithmetic ceiling is 618,240
entries. A 1 MiB staging reserve reduces it to 487,168. One more entry
exceeds the cap in each case. A queue at that ceiling has zero spare bytes.
Drain rate, simultaneous copies and burst timing need separate checks.

```json
{
  "kind": "compare",
  "left": {"fact":"queued"},
  "op": "le",
  "right": {"floor":{"div":[
    {"sub":[{"fact":"cap"}, {"add":[{"fact":"inline"}, {"fact":"staging"}]}]},
    {"fact":"extra"}
  ]}}
}
```

```json
{
  "queued":  {"value":487168, "unit":"entries", "quality":"exact"},
  "cap":     {"value":500, "unit":"MiB", "quality":"hard_bound"},
  "inline":  {"value":519342080, "unit":"bytes", "quality":"exact"},
  "staging": {"value":1, "unit":"MiB", "quality":"exact"},
  "extra":   {"value":8, "unit":"bytes/entries", "quality":"exact"}
}
```

## Does every clock clear the same threshold?

Choose the groups, a strict exponent threshold and an inclusive control
window. Each group needs distinct short and long observations and its own
pair of controls. Here both rings use the same physical octave.

```json
{
  "kind": "exponent",
  "threshold": 1.8,
  "control": [1.4, 1.6],
  "groups": [
    {"name":"256", "short":"s256", "long":"l256", "control_short":"cs256", "control_long":"cl256"},
    {"name":"512", "short":"s512", "long":"l512", "control_short":"cs512", "control_long":"cl512"}
  ]
}
```

```json
{
  "s256":  {"value":39, "upper":41, "unit":"t", "quality":"first_crossing"},
  "l256":  {"value":150, "upper":156, "unit":"t", "quality":"first_crossing"},
  "s512":  {"value":39.5, "upper":41.5, "unit":"t", "quality":"first_crossing"},
  "l512":  {"value":149, "upper":157, "unit":"t", "quality":"first_crossing"},
  "cs256": {"value":39, "upper":41, "unit":"t", "quality":"first_crossing"},
  "cl256": {"value":111, "upper":115, "unit":"t", "quality":"first_crossing"},
  "cs512": {"value":39.5, "upper":41.5, "unit":"t", "quality":"first_crossing"},
  "cl512": {"value":112, "upper":116, "unit":"t", "quality":"first_crossing"}
}
```

For a positive short bracket [a, b] and long bracket [c, d], the exponent
interval runs from log₂(c / b) to log₂(d / a). A `first_crossing` without an
upper endpoint means an exact first crossing. `above_through` on a long
experimental clock attests continuous above-half history from the start
through time c. The lower endpoint is then open and no finite upper endpoint
is known. Short clocks and all controls require certified first crossings.
The caller is responsible for the certification and simultaneous coverage
of any confidence intervals.

Both control intervals must lie wholly in [1.4, 1.6]. With valid controls,
the joint test is `met` if every exponent is strictly above 1.8. It is
`failed` if every upper endpoint is strictly below 1.8. Missing controls,
mixed results and uncertain crossings give `unresolved`. These conclusions
apply only to the specified octave.

The supplied study initially meets the rule. Withdrawing `l512` leaves
`512.short_upper` at 41.5 and `512.boundary` at 41.5 × 2^1.8 ≈ 144.51139351.
Change only that fact to test these independent scenarios.

| Replacement for `l512` | Joint verdict | Why |
| --- | --- | --- |
| Omitted | unresolved | The previous bracket has no current support. |
| `above_through` 125 | unresolved | The surviving lower endpoint is about 1.591. |
| `sample` 145 | unresolved | One observation allows an earlier crossing. |
| `above_through` 145 | met | Continuous history excludes an earlier crossing. |
| `first_crossing` [144.52, 144.88] | met | Its entire interval clears the boundary. |
| `first_crossing` 137 | unresolved | The groups point in opposite directions. |

## Numeric limits and interpretation

- Use `1` for a scalar. Products and quotients of unit atoms read left to
  right, as in `entries/s` and `bytes/entries`. Storage totals use whole bytes.
  One byte is eight bits. Use `bit` or `bits` for a packed sample width
  and include any padding in the calculation. Fractional bits and totals
  that would require rounding up to whole bytes return `unsupported`.
  `KiB`, `MiB` and `GiB` are binary multiples. Time values normalize to
  seconds, including `ms`, `min`, `hours` and `days`. `Hz` means reciprocal
  seconds and `kHz` means 1,000 Hz. Other atoms match literally. Use explicit
  conversion factors for other systems. Apply `floor` in normalized units.
- Inputs are finite `f64` values. The calculator uses their shortest
  round-trip decimal representations as exact fractions. Preserve precision
  before parsing. Every magnitude must stay at most 2^53 − 1. Reduced
  numerators and denominators must fit 63 bits. Overflow, incompatible
  units, reversed intervals and division across zero return `unsupported`.
- The exponent rule compares integer powers exactly. For 1.8 it compares
  the fifth power of the ratio with 2^9. Displayed logarithms and critical
  times are approximate. Thresholds and control endpoints must lie in
  [−16, 16] with reduced denominator at most 100.
- Comparisons accept up to 256 nodes and 24 levels. Exponent rules accept
  1 to 16 named groups. IDs and group names are trimmed, nonempty and at
  most 128 bytes each. A unit is at most 96 bytes. Bound the request size
  before deserializing untrusted input.

## A threshold without a histogram

Use `{"kind":"nearest_rank","percentile":"rank","threshold":"limit"}`. Supply distinct fact IDs. The rank is an exact percentage in `%`. The threshold is a fixed quantity with a unit. Estimates and point measurements cannot define a guaranteed rule.

For a complete nonempty window let N count all completions. Let E count those **strictly** above the threshold. The nearest-rank value exceeds the threshold exactly when fewer than ceil(p × N) observations are at or below it, where p is a fraction. Equivalently E > floor((1 − p) × N). At p99 use E > floor(N / 100). Equality is green. Keep an empty window undefined and a missing report unknown.

Each source sends its two counts for the same window. The Rust function `exceeds_nearest_rank` checks the counts and evaluates the comparison with widened integer arithmetic. These counts cannot recover the numerical percentile. Ask which display the owner needs when the choice is open.
