# Baseline and reference checks

The observations below come from two 30 December 2026 synthetic studies and the repository's older v6 runs. There are **no new five-arm scores**. The current Python checks count saved labels and solve the finite exercises independently.

## Historical evidence

The older `results-v6/frontier_*` comparison used a local proxy for grill-me. It gave the proxy four user replies and Prospector five. The second judge saw the same six pairs as the first. `historical.py` verifies the paired memo identity and recomputes the unweighted means.

| Judge | Prospector mean | Proxy mean | Prospector held-out accuracy | Proxy held-out accuracy |
| --- | ---: | ---: | ---: | ---: |
| Muse | 58.1% | 37.6% | 65.8% | 78.3% |
| Claude | 58.5% | 49.6% | 61.7% | 81.7% |

The later first-response study used the actual pinned grilling skill. Each row below uses only observed responses. Stock Prospector showed question bundles. Three blocked stock requests are missing. The first decision prompt predates the revision in `policy.txt`.

| Recorded arm | Complete | Requests for input | Median words | Missing |
| --- | ---: | ---: | ---: | ---: |
| G · grading of grilling | 14/16 | 16/16 | 136.5 | 0 |
| C · first decision prompt | 14/16 | 4/16 | 145 | 0 |
| N · short instruction | 13/16 | 7/16 | 139.5 | 0 |
| P · stock opening | 0/5 | 5/5 | 44 | 3 |

On three follow-up pairs, G and the revised prompt D both asked for all three open choices. G requested further approval on three settled cases, D on zero. The first prompt C asked for zero open choices. The pairs totalled 591 words for G and 621 for D. These adaptive follow-ups are separate from the opening study.

For city, audio and physics the recorded interviews plus memo and correction totalled 6,700 words for G and 7,273 for P. G met six of six output limits and P met zero. Approximate summed client time through the original memo was 352.1 seconds for G and 439.8 for P. Each case had one pair, one operator and synthetic measurements. Human reading and reply time were unmeasured.

## Independent reference

| Reference | Expected result |
| --- | --- |
| Planetarium | 108 assignments, 59 compatible. Two lock settings and 6 × 6 × 6 ceilings yield 432 profiles. 77 free and 26 A4-locked profiles fit. |
| Coupled limits | 329 profiles fail. In 70 of these every individual minimum is within its limit. Exactly 127, 154, 43 and 5 profiles have zero, one, two and three possible single-limit changes respectively. |
| 987 interventions | 77 RAM, 107 latency and 71 power minima. The other 732 cannot be fixed on the requested axis alone. Every passing minimum has a concrete assignment and an infeasible predecessor. |
| 220 KiB / 200 us / 240 mW | A1 B1 C1 D1 uses 274 KiB / 197 us / 232 mW. 273 KiB fails. At 223 KiB, A1 B1 C2 D1 allows a latency-only change to 244 us, with 243 failing. |
| Dome, ring and tent | Across 1,186 raw assignments, the conditional controls switch at 9 us, 312 vs 318 GPUh, and a 3-hour tie. A surcharge on B2 cannot improve it. Separate stage p99s cannot justify an end-to-end guarantee. |
| City | Raw uses 581,550,080 bytes and 23 ms. Inline uses 519,342,080 bytes and 29 ms. Neither fits both caps. At most 618,240 entries can remain raw with zero overhead, or 487,168 with one MiB staging. Queue drainage is unproved. |
| Audio | Two accepted overlapping masters pin 17,326,080 bytes. With metadata and a disjoint rolling window the minimum reaches 36,703,232 bytes. At 32 MiB the theoretical limit is 36.8 seconds past the second Keep. |
| Physics | The initial finite verdict is withdrawn on audit. A continuous history through 125 leaves it unresolved. The comparison uses exact fifth powers. A history through 145 or a certified first crossing in [144.52, 144.88] clears the threshold with both controls. An isolated high sample is insufficient. |
| Fleet | Two worlds have identical local p99s and counts. The fleet threshold differs. Alert when the strictly above-threshold count exceeds total completions divided by 100, rounded down. Empty minutes have no percentile. |

During fixture preparation, the independent enumerator matched the archive's 432 feasibility records, 103 feasible witnesses and 987 intervention outcomes. This compared against recorded calls to the stock checker and its external search wrapper. The standard tests recompute the references without those archives. They exercise no product binary, extraction model, physical system or live assistants.

## Provenance

Both studies used the source revision `1a9558edcdef8aac9deb9f4f06c6a8ed2385085e`, a cached Windows 0.2.0 executable, Pi with `openai-codex/gpt-6.2-sol` at medium effort and the grilling implementation at `558baad362af1352fb24c7998d758ba15ed8d581`. The original research used synthetic inputs and investigator judgments. Recounting verifies arithmetic, leaving the judgment quality open.

- `prospector-research-20261230/evidence.zip` SHA-256 `c00f365657c39fd00d74988b26478500deeac1d1cc1cc6a9888d47039ec9789e`. The inputs come from the catalog, grid levels, literal menu definitions, authored briefs, paired cases and candidate prompt. `historical.csv` stores the three required bits, critical bit, demand indicator and word count per labeled response. `historical_pairs.csv` stores decoded pair scores and combined words.
- `prospector-comparison-20261230/evidence.zip` SHA-256 `7979447f5a256a59dd00ef9b6fff934f31c431ffe82ca915abe9a44dfba0eab5`. The technical goals and tests, owner disclosures and physics preview supply the interview cases. `historical_interviews.csv` retains only counts and elapsed seconds.

No archive, raw conversation, provider configuration, binary or third-party skill text is needed to rerun these checks.
