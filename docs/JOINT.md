# Check several limits on one design

A small design can be too slow. A fast design can consume too much memory. A report combining the smallest memory use with the fastest runtime might describe no available option.

Run the [two-codec example](../examples/joint.json) from the repository root.

```powershell
prospector decision compare --json examples/joint.json
```

The question is how far to raise the 20 MiB RAM limit while preserving the 25 ms deadline. Each row gives an inclusive interval of possible costs for the whole design.

| Codec | Memory | Time |
| --- | --- | --- |
| Compact | 16–18 MiB | 23–29 ms |
| Fast | 23–24 MiB | 19–20 ms |

**24 MiB is the first robust answer.** Fast needs at most 24 MiB and 20 ms. At 23 MiB Fast fails the memory guarantee and Compact fails the time guarantee. The independent 18 MiB minimum tells you how little worst-case RAM a design can use if you ignore the deadline.

Try the same input at the optimistic endpoints, then lock the design to Compact and restore robust accounting.

```powershell
$request = Get-Content examples/joint.json -Raw | ConvertFrom-Json
$request.joint.claim = 'optimistic'
$request | ConvertTo-Json -Depth 16 | prospector decision compare --json -
$request.joint.claim = 'robust'
$request.joint | Add-Member -NotePropertyName locks -NotePropertyValue @{Codec='Compact'}
$request | ConvertTo-Json -Depth 16 | prospector decision compare --json -
```

Compact fits at the lower endpoints under the original ceiling. With Compact locked, raising RAM alone cannot guarantee the deadline.

## Read the result

- `status` is `already_feasible`, `repaired`, `impossible` or `unsupported`. Only the first two include a feasible assignment.
- `witness.assignment` specifies one choice per dimension. Every row in `witness.totals` comes from that assignment, including fixed draws. Read the upper endpoints for `robust` and the lower endpoints for `optimistic`. Both describe the model under the stated bounds.
- `original_ceiling` is the enforced ceiling, including a stretch ceiling on an elastic border. `resolution` is the positive step from that ceiling, in its own unit. For a repair the solver checks both `passing_ceiling` and `nearest_failing_ceiling`. The search may use a different assignment at either step.
- `independent_minimum` excludes resource ceilings. The other constraints still apply. Keep it separate from the joint answer.
- `impossible` means lifting just the selected ceiling cannot meet the other commitments. `unsupported` means the model or search cannot justify a conclusion. Inspect `reasons` before changing a requirement.

Price each option on every border explicitly, including zeroes. Supply units consistently. Keep exclusions, prior locks and justified decisions in the graph. Additional request locks can restrict the assignment. They cannot undo an existing commitment. Incomplete coverage, an exhausted search, a grid too fine to represent or an unresolved contingent schedule can prevent a verified result. For a finite additive table with conditional charges, use [menu comparison](MENU.md).

## Larger regression case

The [planetarium](../benchmarks/grill_me_eval/v3/pipeline.toml) has four stages and five excluded pairs. With ceilings of 220 KiB, 200 µs and 240 mW, the independent RAM minimum is 223 KiB. Holding the last two limits fixed requires 274 KiB. A1, B1, C1 and D1 consume 274 KiB, 197 µs and 232 mW together. No assignment works at 273 KiB. The Rust census checks all 432 profiles and 987 interventions against a separate enumeration.
