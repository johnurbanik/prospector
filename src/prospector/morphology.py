"""General Morphological Analysis (Zwicky Box) & Two-Stage Cross-Consistency Assessment.

Grounded in:
- Tom Ritchey (2006) 'General Morphological Analysis', p. 6:
  Strictly separate Logical & Empirical cross-consistency (what is *possible*) from
  Normative preferences (what is *desirable*) during initial solution-space pruning.
- Raudberget (2012) Set-Based Concurrent Engineering: Keep viable option sets alive and
  narrow by intersection of feasibility envelopes.
"""

from enum import StrEnum
from itertools import product
from pydantic import BaseModel, Field


class ConsistencyLayer(StrEnum):
    LOGICAL = "logical"
    EMPIRICAL = "empirical"
    NORMATIVE = "normative"


class MorphologicalDimension(BaseModel):
    id: str
    label: str
    options: list[str] = Field(min_length=1)


class CrossConsistencyRule(BaseModel):
    """Pairwise incompatibility between (dim_a=opt_a) and (dim_b=opt_b)."""

    dim_a: str
    opt_a: str
    dim_b: str
    opt_b: str
    layer: ConsistencyLayer = ConsistencyLayer.EMPIRICAL
    reason: str = ""


class MorphologicalPropagationResult(BaseModel):
    total_formal_configurations: int
    surviving_count: int
    brave_viable_options: dict[str, list[str]] = Field(
        description="Options appearing in AT LEAST ONE consistent configuration."
    )
    cautious_forced_options: dict[str, list[str]] = Field(
        description="Options required across ALL surviving configurations."
    )


class MorphologicalField(BaseModel):
    dimensions: list[MorphologicalDimension] = Field(default_factory=list)
    incompatibilities: list[CrossConsistencyRule] = Field(default_factory=list)

    def propagate(
        self,
        locked_drivers: dict[str, str] | None = None,
        include_normative: bool = False,
    ) -> MorphologicalPropagationResult:
        """Compute brave (viable) and cautious (forced) option sets.

        By default (`include_normative=False`), enforces Ritchey's Rule: only Logical and
        Empirical incompatibilities prune the design space. Note: On large fields (>10^5),
        Phase 1.1 delegates this exact semantics to Clingo ASP (`--enum-mode=brave/cautious`).
        """
        drivers = locked_drivers or {}
        active_layers = {ConsistencyLayer.LOGICAL, ConsistencyLayer.EMPIRICAL}
        if include_normative:
            active_layers.add(ConsistencyLayer.NORMATIVE)

        blocked_pairs: set[tuple[tuple[str, str], tuple[str, str]]] = set()
        for rule in self.incompatibilities:
            if rule.layer in active_layers:
                a = (rule.dim_a, rule.opt_a)
                b = (rule.dim_b, rule.opt_b)
                blocked_pairs.add((a, b))
                blocked_pairs.add((b, a))

        total_formal = 1
        candidate_domains: list[list[tuple[str, str]]] = []
        for dim in self.dimensions:
            total_formal *= len(dim.options)
            if dim.id in drivers:
                candidate_domains.append([(dim.id, drivers[dim.id])])
            else:
                candidate_domains.append([(dim.id, opt) for opt in dim.options])

        brave: dict[str, set[str]] = {d.id: set() for d in self.dimensions}
        cautious: dict[str, set[str]] | None = None
        surviving = 0

        for combo in product(*candidate_domains):
            conflict = False
            for i in range(len(combo)):
                for j in range(i + 1, len(combo)):
                    if (combo[i], combo[j]) in blocked_pairs:
                        conflict = True
                        break
                if conflict:
                    break
            if not conflict:
                surviving += 1
                for dim_id, opt in combo:
                    brave[dim_id].add(opt)
                if cautious is None:
                    cautious = {dim_id: {opt} for dim_id, opt in combo}
                else:
                    for dim_id, opt in combo:
                        cautious[dim_id].intersection_update({opt})

        return MorphologicalPropagationResult(
            total_formal_configurations=total_formal,
            surviving_count=surviving,
            brave_viable_options={
                d.id: [o for o in d.options if o in brave[d.id]] for d in self.dimensions
            },
            cautious_forced_options={
                d.id: [o for o in d.options if cautious and o in cautious[d.id]]
                for d in self.dimensions
            },
        )
