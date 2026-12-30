# Paste a cost table into a decision

For an exact additive comparison, give one group per line. Each option needs a unique ID and a cost in every column. Name the units, the one-time costs, each inclusive limit and the only limit that may change.

```text
Choose one option per row. Units: kg, days and USD. Costs are exact, additive and complete. Fixed costs: 1/2/0. Caps: 10 kg, 8 days and 55 USD. Only USD may increase.
Motors MX 3/2/34, MY 4/3/32.
Chassis CT 5/3/26, CB 6/1/23.
CB conflicts with MY.
```

This table has four combinations. MY with CB is forbidden and exceeds the weight limit. MX with CB weighs 10 kg, takes 5 days including setup and costs 57 USD. It needs 2 USD more. The other permitted combinations cost 58 USD and 60 USD.

Use a separate sentence for each conflict, or give a list such as `Forbidden pairs: MX with CB, MY with CT.` If there are none, say `No exclusions.` A binding selection can use `Require MX.`

Prospector can also recognize a single unbounded nonnegative integer charge and a single unresolved owner requirement, in separate comparisons. Preserve the original units and spell out the affected IDs. Check the interpreted inputs before relying on the result. A minimum applies to the supplied combinations and constraints only.

The automatic reader accepts a narrow English table format with at least two groups and two alternatives in each group. It preserves the nonempty lines as source excerpts. Ambiguous wording, missing inputs and unsupported interactions leave the table for conversational review. For complete control over assumptions, use the [structured comparison](MENU.md).
