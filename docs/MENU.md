# Compare finite choices under resource limits

Use `prospector_core::menu::compare(&MenuSpec)` when the owner can raise one
ceiling and each stage has a finite list of options. The solver keeps all
other ceilings, forbidden pairs and commitments in force. It can also compare
one proposed requirement or one unknown nonnegative integer charge.

## A complete input

A crew can work three hours. Setup takes one hour, and the two options
take three and five hours respectively.

```json
{
  "evidence": "exact_additive",
  "units": ["hours"],
  "caps": [3],
  "fixed": [1],
  "target": "hours",
  "groups": [{"A": [3], "B": [5]}],
  "banned": [],
  "locked": [],
  "condition": null
}
```

Both combinations count setup once. A needs four hours and B needs six, so
the smallest possible increase is one hour. In the returned `MenuReport`,
`examined` is 2, `eligible` is 2 and `outcome` is

```json
{
  "kind": "exact",
  "best": {"options": ["A"], "totals": [4], "at": 4, "limit": 4, "increase": 1}
}
```

## When to use the model

By setting `evidence` to `exact_additive`, the caller confirms that the menu
is complete and every listed value is an exact additive cost. The single
declared condition may still be unresolved. Include positive evidence from
the brief before making that assertion. Separate stage p99s cannot establish
an end-to-end p99. With `evidence: "individual_p99"`, the solver asks for
joint traces or a measured end-to-end guarantee. Unknown or missing evidence
also blocks optimization.

The solver checks the supplied model. It cannot detect missing alternatives,
verify a quotation against the original brief, or infer the meaning of a
number from its unit label. A translator should stop and identify missing
evidence if the brief cannot support the model.

| Field | Meaning |
| --- | --- |
| `units` | Distinct unit names in tuple order. Convert all costs and caps exactly to these units before calling. |
| `caps`, `fixed` | Inclusive maxima and one-time costs, one nonnegative integer per unit. Supply explicit zeros. |
| `target` | The only unit whose ceiling may increase. |
| `groups` | One object per stage in order. Each maps a globally unique option ID to a complete cost tuple. Pick exactly one option per stage. |
| `banned` | Pairs of incompatible IDs from different stages. List each pair once. |
| `locked` | Binding option IDs. List at most one per stage. |
| `condition` | Omit or use `null` for complete costs and commitments. Otherwise use one condition below. |
| `status`, `support` | Optional translator metadata. Status accepts `model` or `check`. Support holds up to 16 nonempty quotes of at most 1,024 bytes each. |

Empty rules still require `"banned": []` and `"locked": []`. Unknown fields,
references outside the menu, duplicate options, negative or fractional
costs, and mismatched tuple sizes are errors. Deserialize directly into
`MenuSpec` to catch repeated JSON object keys before a generic map drops them.

## Read the result

`summary` gives the decision and any remaining measurement or owner question.
`examined` counts every combination. `eligible` counts combinations that
respect the locks, pairs and other ceilings at zero extra cost, before a
proposed requirement. `units`, `caps` and `target` preserve the input order.

Every plan lists its `options` by stage and `totals` by unit. The target total
is `at`. The smallest ceiling that keeps the current allowance is
`limit = max(cap, at)`, and `increase = limit - cap`. If the current ceiling
already works, the increase is zero. By default a null plan means no allowed increase
can make that branch feasible.

By default the solver checks every selection and minimizes the target total among
eligible ones. The selected plan attains this lower bound. Any smaller
target total would have appeared in the enumeration. Ties use option ID
order within the original stage order. When an extra charge applies, ties
prefer an exempt plan, then a plan with more room for the charge.

### Choose the longest visit that fits

When the owner wants more of the target itself and the cap is firm, ask
for the maximum within all limits. This requires exact costs and settled
rules. A conditional menu must resolve its unknown first.

```json
{
  "evidence": "exact_additive", "units": ["minutes"], "caps": [240],
  "fixed": [24], "target": "minutes", "maximize_within_limit": true,
  "groups": [{"7 at 28": [196], "7 at 29": [203], "7 at 30": [210],
              "7 at 31": [217], "7 at 32": [224]}],
  "locked": [], "banned": []
}
```

Seven visits at 30 minutes with six four-minute gaps need 234 minutes.
The next option needs 241. The cheapest option uses only 220 minutes.
Maximizing use is appropriate here because the gaps and number of visits
are fixed. Lowering the cap to 219 yields a null `best` and the first
over-limit option at 220. Prospector leaves the cap unchanged.

For an unconditional menu, `range` shows the least and most use that fits
and the next eligible option above the cap. It appears when the endpoints
differ or maximization is requested. Endpoints can be absent. They describe
the options supplied, with no assumption that intermediate amounts exist.

### Compare an owner's two policies

Set `"condition": {"type": "choice", "require": "A"}` and keep A out of
`locked`. The `choice` outcome compares `free` with `required`. Free choice
still allows A. A binding decision belongs in `locked` with no open question.

### Find the point where an extra charge matters

Set `"condition": {"type": "extra", "unit": "hours", "when": ["A"]}`.
The unknown amount `d` is an integer from zero upward, with no upper bound.
Charge it **once** when all listed options are present. In the example,
A needs `4 + d` hours and B always needs 6. The minimum increase is
`min(1 + d, 3)` hours. The plans tie at two extra hours, so B is a safe
choice from that amount onward.

The `extra` outcome reports the best `affected` plan at zero charge and the
best unaffected `safe` plan. Either may be null.

- For a charge on the target, all affected totals rise at the same rate.
  `switch` is their best plan's nonnegative tie point with the safe plan,
  or null if there is no such tie.
- For a charge on a fixed ceiling, an affected plan remains feasible
  through exactly `cap - base_total` additional units. The solver considers
  these boundaries in target-cost order and keeps each new winning range.
  For example, a plan using 491 us under a 500 us deadline still works
  with 9 us extra. Starting at 10 us a different plan may be required.
- `steps` covers every integer amount. Each range includes `from` and
  `through`. A null `through` means unbounded. A null `base` marks an
  infeasible range. When `adds_extra` is true, add the full `d` to the
  specified unit of `base.totals` and recompute the target limit and increase.
- `changes_answer` indicates whether a measurement can change the minimum
  increase or feasibility. If a safe plan already attains the smallest
  increase at zero, it stays optimal for that purpose at every larger
  charge. A measurement can be skipped even if the lowest raw total changes.

## Calculation limits

The solver allows 1–8 units, 1–16 nonempty groups, 64 options in total,
256 forbidden pairs, 65,536 combinations before filtering and 128 winning
ranges. Unit names and IDs are limited to 64 bytes without control characters
or surrounding whitespace. Inputs, computed totals and numeric boundaries
must fit the exact JSON integer range from zero through 9,007,199,254,740,991.
Unbounded charges remain symbolic. Invalid inputs, overflow and exceeded
budgets return errors without any partial optimum.
