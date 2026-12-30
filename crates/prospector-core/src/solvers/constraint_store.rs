//! Kernel 1: Unified Constraint & Feasibility Core.
//!
//! One assumption-based store (`check_sat(&[ConstraintId])`) that unifies four constraint
//! families human-scale plans actually mix, so that a single QuickXplain / MCS pass can
//! explain conflicts that *cross* domains:
//!
//! 1. **Finite-domain morphology** (Zwicky box / Toyota SBCE): every variable takes exactly one
//!    value of its domain; `Assign` / `Exclude` locks, n-ary `Nogood` incompatibilities and
//!    `Implies` requirements. Brave (viable-in-some-model) and cautious (forced-in-all-models)
//!    consequences are computed by [`ConstraintStore::consequences`].
//! 2. **Dung / Pollock defeasible argumentation**: arguments are `PutForward`, `Attack`
//!    each other as rebutters (symmetric counter-claims) or undercutters (attacks on the
//!    warrant), and are labelled IN / OUT / UNDEC under grounded semantics, plus credulous
//!    acceptance under admissible semantics. `Justifies` binds a design choice to the
//!    acceptance of its supporting argument; `RequireAccepted` demands acceptance outright.
//! 3. **Global additive resource borders** (`sum c_i x_i <= B`): `Draw`s contribute fixed or
//!    choice-dependent `[lower, upper]` amounts; `BorderCap`s bound the optimistic (lower) or
//!    robust (upper) sum. Caps prune search by bounds propagation.
//! 4. **Simple temporal difference constraints** (`lower <= t_to - t_from <= upper`), optionally
//!    conditional on a choice, checked by Bellman-Ford negative-cycle detection.
//!
//! Monotonicity: QuickXplain/MCS minimality relies on "adding constraints never restores
//! consistency". Every family above is monotone *except* argumentation attacks/put-forwards
//! (reinstatement is non-monotone). Callers wanting guaranteed-minimal explanations should keep
//! `PutForward`/`Attack` in the hard background and expose only `Justifies`/`RequireAccepted`
//! as relaxable assumptions (this is what `WorkspaceSolver` does).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

const EPS: f64 = 1e-9;
/// Integers through this bound, and their adjacent values, are exactly
/// representable in the kernel's f64 storage.
pub(crate) const MAX_RESOURCE_TICKS: u64 = (1 << 53) - 1;

/// Stable identifier of a constraint (used as a QuickXplain / MCS assumption literal).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConstraintId(pub String);

impl ConstraintId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConstraintId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for ConstraintId {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for ConstraintId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

/// The atomic proposition `var == value`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Literal {
    pub var: String,
    pub value: String,
}

impl Literal {
    pub fn new(var: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            var: var.into(),
            value: value.into(),
        }
    }
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", self.var, self.value)
    }
}

/// Pollock defeater kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttackKind {
    /// Attacks the conclusion (claim) directly.
    Rebut,
    /// Attacks the warrant / inferential link, not the conclusion.
    Undercut,
}

/// Which acceptance notion a `Justifies` / `RequireAccepted` constraint demands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceMode {
    /// IN under grounded semantics (sceptical: survives every rational position).
    #[default]
    Skeptical,
    /// Member of at least one admissible set (credulous: defensible position exists).
    Credulous,
}

/// Which modelling domain a constraint belongs to (used to flag cross-domain conflicts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintDomain {
    Morphology,
    Argumentation,
    ResourceBorder,
    Temporal,
}

/// One additive contribution to a resource border, optionally conditional on a choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostTerm {
    #[serde(default)]
    pub when: Option<Literal>,
    pub lower: f64,
    pub upper: f64,
}

impl CostTerm {
    pub fn fixed(lower: f64, upper: f64) -> Self {
        Self {
            when: None,
            lower,
            upper,
        }
    }

    pub fn on_choice(choice: Literal, lower: f64, upper: f64) -> Self {
        Self {
            when: Some(choice),
            lower,
            upper,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConstraintKind {
    /// Lock: `var == value`.
    Assign { choice: Literal },
    /// Forbid: `var != value`.
    Exclude { choice: Literal },
    /// n-ary incompatibility: the listed literals may not all hold together.
    Nogood { choices: Vec<Literal> },
    /// `antecedent -> consequent`.
    Implies {
        antecedent: Literal,
        consequent: Literal,
    },
    /// The argument participates in the argumentation framework.
    PutForward { argument: String },
    /// `attacker` attacks `target` (only effective when both are put forward).
    Attack {
        attacker: String,
        target: String,
        kind: AttackKind,
    },
    /// The argument must be accepted.
    RequireAccepted {
        argument: String,
        #[serde(default)]
        mode: AcceptanceMode,
    },
    /// If `choice` holds, `argument` must be accepted (choice is only as good as its rationale).
    Justifies {
        argument: String,
        choice: Literal,
        #[serde(default)]
        mode: AcceptanceMode,
    },
    /// Upper bound on a border's summed draws (lower sums unless `robust`, then upper sums).
    BorderCap {
        border: String,
        ceiling: f64,
        #[serde(default)]
        robust: bool,
    },
    /// Additive draw on a border.
    Draw { border: String, terms: Vec<CostTerm> },
    /// `lower <= t(to) - t(from) <= upper`, optionally only when `when` holds.
    Difference {
        from: String,
        to: String,
        lower: f64,
        upper: f64,
        #[serde(default)]
        when: Option<Literal>,
    },
}

impl ConstraintKind {
    pub fn domain(&self) -> ConstraintDomain {
        match self {
            Self::Assign { .. } | Self::Exclude { .. } | Self::Nogood { .. } | Self::Implies { .. } => {
                ConstraintDomain::Morphology
            }
            Self::PutForward { .. }
            | Self::Attack { .. }
            | Self::RequireAccepted { .. }
            | Self::Justifies { .. } => ConstraintDomain::Argumentation,
            Self::BorderCap { .. } | Self::Draw { .. } => ConstraintDomain::ResourceBorder,
            Self::Difference { .. } => ConstraintDomain::Temporal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Constraint {
    pub id: ConstraintId,
    pub label: String,
    pub kind: ConstraintKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FdVariable {
    pub id: String,
    pub domain: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentDecl {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgumentLabel {
    In,
    Out,
    Undec,
    /// Declared but not put forward under the current assumptions.
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentStatus {
    pub id: String,
    pub label: ArgumentLabel,
    /// Member of at least one admissible set (always true for IN).
    pub credulously_accepted: bool,
    /// Attackers that are themselves IN or UNDEC (the live defeaters).
    pub defeaters: Vec<String>,
}

impl ArgumentStatus {
    pub fn accepted(&self, mode: AcceptanceMode) -> bool {
        match mode {
            AcceptanceMode::Skeptical => self.label == ArgumentLabel::In,
            AcceptanceMode::Credulous => self.credulously_accepted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ArgumentLabelling {
    pub statuses: BTreeMap<String, ArgumentStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Model {
    pub assignment: BTreeMap<String, String>,
    /// Border id -> (sum of lower draws, sum of upper draws) under this assignment.
    pub border_usage: BTreeMap<String, (f64, f64)>,
    /// A consistent schedule (earliest time point normalized to 0).
    pub schedule: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SatOutcome {
    pub satisfiable: bool,
    pub model: Option<Model>,
    pub search_nodes: usize,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consequences {
    pub satisfiable: bool,
    /// Values appearing in at least one model (brave / SBCE "still viable").
    pub brave: BTreeMap<String, Vec<String>>,
    /// Values forced in every model (cautious / SBCE "already decided by the constraints").
    pub cautious: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BorderOptimum {
    pub border: String,
    pub min_lower: f64,
    pub upper_at_min: f64,
    pub assignment: BTreeMap<String, String>,
}

/// Minimum achievable *upper* (robust) sum of a border over all models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BorderUpperOptimum {
    pub border: String,
    pub min_upper: f64,
    pub assignment: BTreeMap<String, String>,
}

/// The unified assumption-based constraint store.
#[derive(Debug, Clone, Default)]
pub struct ConstraintStore {
    variables: Vec<FdVariable>,
    var_index: BTreeMap<String, usize>,
    arguments: Vec<ArgumentDecl>,
    arg_index: BTreeMap<String, usize>,
    constraints: Vec<Constraint>,
    con_index: BTreeMap<ConstraintId, usize>,
}

impl ConstraintStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_variable(&mut self, id: impl Into<String>, domain: Vec<String>) -> Result<(), String> {
        let id = id.into();
        if self.var_index.contains_key(&id) {
            return Err(format!("Variable '{id}' already declared."));
        }
        if domain.is_empty() {
            return Err(format!("Variable '{id}' needs a non-empty domain."));
        }
        let unique: BTreeSet<&String> = domain.iter().collect();
        if unique.len() != domain.len() {
            return Err(format!("Variable '{id}' has duplicate domain values."));
        }
        self.var_index.insert(id.clone(), self.variables.len());
        self.variables.push(FdVariable { id, domain });
        Ok(())
    }

    pub fn add_argument(&mut self, id: impl Into<String>, label: impl Into<String>) -> Result<(), String> {
        let id = id.into();
        if self.arg_index.contains_key(&id) {
            return Err(format!("Argument '{id}' already declared."));
        }
        self.arg_index.insert(id.clone(), self.arguments.len());
        self.arguments.push(ArgumentDecl {
            id,
            label: label.into(),
        });
        Ok(())
    }

    pub fn add_constraint(
        &mut self,
        id: impl Into<ConstraintId>,
        label: impl Into<String>,
        kind: ConstraintKind,
    ) -> Result<ConstraintId, String> {
        let id = id.into();
        if self.con_index.contains_key(&id) {
            return Err(format!("Constraint '{id}' already declared."));
        }
        self.validate_kind(&kind)
            .map_err(|e| format!("Constraint '{id}': {e}"))?;
        self.con_index.insert(id.clone(), self.constraints.len());
        self.constraints.push(Constraint {
            id: id.clone(),
            label: label.into(),
            kind,
        });
        Ok(id)
    }

    pub fn variables(&self) -> &[FdVariable] {
        &self.variables
    }

    pub fn arguments(&self) -> &[ArgumentDecl] {
        &self.arguments
    }

    pub fn constraints(&self) -> &[Constraint] {
        &self.constraints
    }

    /// Convert a private preview store to integral resource units. Keep
    /// schedules in their native units. Bound even intermediate sums in
    /// propagation so comparisons, pruning and reported totals all see
    /// exact integers. An unsuccessful conversion consumes the partial copy.
    pub(crate) fn with_resource_ticks(
        mut self,
        ticks: impl Fn(&str, f64) -> Result<u64, String>,
    ) -> Result<Self, String> {
        let mut sums = BTreeMap::<String, u64>::new();
        for constraint in &mut self.constraints {
            match &mut constraint.kind {
                ConstraintKind::BorderCap { border, ceiling, .. } => {
                    let cap = ticks(border, *ceiling)?;
                    if cap > MAX_RESOURCE_TICKS {
                        return Err(format!("Limit '{border}' exceeds the exact numeric range."));
                    }
                    *ceiling = cap as f64;
                }
                ConstraintKind::Draw { border, terms } => {
                    let sum = sums.entry(border.clone()).or_default();
                    for term in terms {
                        let lower = ticks(border, term.lower)?;
                        let upper = ticks(border, term.upper)?;
                        // Include alternatives too. This conservative bound
                        // covers every partial assignment and replacement.
                        if lower > upper || upper > MAX_RESOURCE_TICKS - *sum {
                            return Err(format!("Costs on '{border}' exceed the exact numeric range."));
                        }
                        *sum += upper;
                        term.lower = lower as f64;
                        term.upper = upper as f64;
                    }
                }
                _ => {}
            }
        }
        Ok(self)
    }

    pub fn constraint(&self, id: &ConstraintId) -> Option<&Constraint> {
        self.con_index.get(id).map(|&i| &self.constraints[i])
    }

    pub fn all_ids(&self) -> Vec<ConstraintId> {
        self.constraints.iter().map(|c| c.id.clone()).collect()
    }

    pub fn validate_ids(&self, ids: &[ConstraintId]) -> Result<(), String> {
        match ids.iter().find(|id| !self.con_index.contains_key(*id)) {
            Some(id) => Err(format!("Unknown constraint id '{id}'.")),
            None => Ok(()),
        }
    }

    /// Decide satisfiability of exactly the given assumption set (plus variable domains).
    pub fn check_sat(&self, assumptions: &[ConstraintId]) -> Result<SatOutcome, String> {
        let act = self.compile(assumptions)?;
        if let Some(reason) = act.contradiction.clone() {
            return Ok(SatOutcome {
                satisfiable: false,
                model: None,
                search_nodes: 0,
                reason: Some(reason),
            });
        }
        let mut search = Search::new(&act, Goal::First);
        search.dfs(act.init_domains.clone());
        Ok(match search.best.take() {
            Some(assign) => SatOutcome {
                satisfiable: true,
                model: Some(self.build_model(&act, &assign)),
                search_nodes: search.nodes,
                reason: None,
            },
            None => SatOutcome {
                satisfiable: false,
                model: None,
                search_nodes: search.nodes,
                reason: Some(
                    "Search exhausted: no configuration satisfies all active constraints.".into(),
                ),
            },
        })
    }

    /// First witness, or the exact optimum of one (border, upper-envelope)
    /// objective. Reaching the preview budget cannot prove infeasibility or
    /// minimality, even if branch and bound has found an incumbent.
    pub(crate) fn bounded_model(
        &self,
        assumptions: &[ConstraintId],
        minimize: Option<(&str, bool)>,
        max_nodes: usize,
    ) -> Result<Option<Model>, String> {
        let act = self.compile(assumptions)?;
        if act.contradiction.is_some() {
            return Ok(None);
        }
        let goal = match minimize {
            None => Goal::First,
            Some((border, robust)) => {
                let index = act.borders.iter().position(|b| b.id == border)
                    .ok_or_else(|| format!("No costs found for '{border}'."))?;
                if robust { Goal::MinimizeBorderUpper(index) } else { Goal::MinimizeBorder(index) }
            }
        };
        let mut search = Search::new(&act, goal);
        search.max_nodes = max_nodes;
        search.dfs(act.init_domains.clone());
        if search.nodes > max_nodes {
            return Err(format!("Search exceeded the preview budget of {max_nodes} nodes."));
        }
        Ok(search.best.map(|assignment| self.build_model(&act, &assignment)))
    }

    /// Boolean oracle for QuickXplain / MCS. Unknown ids count as inconsistent.
    pub fn is_consistent(&self, assumptions: &[ConstraintId]) -> bool {
        matches!(self.check_sat(assumptions), Ok(o) if o.satisfiable)
    }

    /// Grounded + credulous labelling of the argument framework induced by `assumptions`.
    pub fn argument_labelling(&self, assumptions: &[ConstraintId]) -> Result<ArgumentLabelling, String> {
        let active = self.resolve(assumptions)?;
        Ok(self.label_arguments(&active))
    }

    /// Brave / cautious consequences of every variable under `assumptions`.
    pub fn consequences(&self, assumptions: &[ConstraintId]) -> Result<Consequences, String> {
        let act = self.compile(assumptions)?;
        let nv = self.variables.len();
        let mut brave: Vec<Vec<bool>> = self
            .variables
            .iter()
            .map(|v| vec![false; v.domain.len()])
            .collect();
        let mut satisfiable = false;

        if act.contradiction.is_none() {
            if nv == 0 {
                let mut search = Search::new(&act, Goal::First);
                search.dfs(Vec::new());
                satisfiable = search.best.is_some();
            }
            for v in 0..nv {
                for val in 0..self.variables[v].domain.len() {
                    if brave[v][val] || !act.init_domains[v][val] {
                        continue;
                    }
                    let mut doms = act.init_domains.clone();
                    doms[v] = one_hot(doms[v].len(), val);
                    let mut search = Search::new(&act, Goal::First);
                    search.dfs(doms);
                    if let Some(assign) = search.best {
                        satisfiable = true;
                        for (var, &chosen) in assign.iter().enumerate() {
                            brave[var][chosen] = true;
                        }
                    }
                }
            }
        }

        let mut brave_map = BTreeMap::new();
        let mut cautious_map = BTreeMap::new();
        for (v, var) in self.variables.iter().enumerate() {
            let opts: Vec<String> = var
                .domain
                .iter()
                .enumerate()
                .filter(|(i, _)| satisfiable && brave[v][*i])
                .map(|(_, o)| o.clone())
                .collect();
            let forced = if opts.len() == 1 { opts.clone() } else { Vec::new() };
            brave_map.insert(var.id.clone(), opts);
            cautious_map.insert(var.id.clone(), forced);
        }
        Ok(Consequences {
            satisfiable,
            brave: brave_map,
            cautious: cautious_map,
        })
    }

    /// Branch-and-bound minimum of a border's optimistic (lower) sum over all models.
    pub fn min_border_usage(
        &self,
        assumptions: &[ConstraintId],
        border: &str,
    ) -> Result<Option<BorderOptimum>, String> {
        let act = self.compile(assumptions)?;
        if act.contradiction.is_some() {
            return Ok(None);
        }
        let goal = match act.borders.iter().position(|b| b.id == border) {
            Some(i) => Goal::MinimizeBorder(i),
            None => Goal::First,
        };
        let mut search = Search::new(&act, goal);
        search.dfs(act.init_domains.clone());
        Ok(search.best.map(|assign| {
            let model = self.build_model(&act, &assign);
            let (lo, hi) = model.border_usage.get(border).copied().unwrap_or((0.0, 0.0));
            BorderOptimum {
                border: border.to_string(),
                min_lower: lo,
                upper_at_min: hi,
                assignment: model.assignment,
            }
        }))
    }

    /// Branch-and-bound minimum of a border's upper (robust) sum over all
    /// models: the cheapest *worst-case* envelope any surviving configuration
    /// can achieve. This is the right quantity for tail-risk checks — a border
    /// is within its ceiling iff this minimum fits, even when the
    /// lowest-lower-bound configuration has a scary upper envelope.
    pub fn min_border_usage_upper(
        &self,
        assumptions: &[ConstraintId],
        border: &str,
    ) -> Result<Option<BorderUpperOptimum>, String> {
        let act = self.compile(assumptions)?;
        if act.contradiction.is_some() {
            return Ok(None);
        }
        let goal = match act.borders.iter().position(|b| b.id == border) {
            Some(i) => Goal::MinimizeBorderUpper(i),
            None => Goal::First,
        };
        let mut search = Search::new(&act, goal);
        search.dfs(act.init_domains.clone());
        Ok(search.best.map(|assign| {
            let model = self.build_model(&act, &assign);
            let (_, hi) = model.border_usage.get(border).copied().unwrap_or((0.0, 0.0));
            BorderUpperOptimum {
                border: border.to_string(),
                min_upper: hi,
                assignment: model.assignment,
            }
        }))
    }

    // ---------------------------------------------------------------- internals

    fn validate_kind(&self, kind: &ConstraintKind) -> Result<(), String> {
        let lit = |l: &Literal| self.lit_index(l).map(|_| ());
        let arg = |a: &str| {
            if self.arg_index.contains_key(a) {
                Ok(())
            } else {
                Err(format!("unknown argument '{a}'"))
            }
        };
        let num = |x: f64, what: &str| {
            if x.is_nan() {
                Err(format!("{what} is NaN"))
            } else {
                Ok(())
            }
        };
        match kind {
            ConstraintKind::Assign { choice } | ConstraintKind::Exclude { choice } => lit(choice),
            ConstraintKind::Nogood { choices } => {
                if choices.is_empty() {
                    return Err("nogood needs at least one literal".into());
                }
                choices.iter().try_for_each(lit)
            }
            ConstraintKind::Implies {
                antecedent,
                consequent,
            } => lit(antecedent).and_then(|_| lit(consequent)),
            ConstraintKind::PutForward { argument } => arg(argument),
            ConstraintKind::Attack {
                attacker, target, ..
            } => arg(attacker).and_then(|_| arg(target)),
            ConstraintKind::RequireAccepted { argument, .. } => arg(argument),
            ConstraintKind::Justifies {
                argument, choice, ..
            } => arg(argument).and_then(|_| lit(choice)),
            ConstraintKind::BorderCap { ceiling, .. } => num(*ceiling, "ceiling"),
            ConstraintKind::Draw { terms, .. } => terms.iter().try_for_each(|t| {
                num(t.lower, "draw lower")?;
                num(t.upper, "draw upper")?;
                if !t.lower.is_finite() || !t.upper.is_finite() {
                    return Err("draws must be finite".into());
                }
                if t.lower > t.upper {
                    return Err(format!("draw lower {} > upper {}", t.lower, t.upper));
                }
                t.when.as_ref().map_or(Ok(()), lit)
            }),
            ConstraintKind::Difference {
                lower, upper, when, ..
            } => {
                num(*lower, "lower")?;
                num(*upper, "upper")?;
                if lower > upper {
                    return Err(format!("difference lower {lower} > upper {upper}"));
                }
                when.as_ref().map_or(Ok(()), lit)
            }
        }
    }

    fn lit_index(&self, lit: &Literal) -> Result<(usize, usize), String> {
        let v = *self
            .var_index
            .get(&lit.var)
            .ok_or_else(|| format!("unknown variable '{}'", lit.var))?;
        let val = self.variables[v]
            .domain
            .iter()
            .position(|o| *o == lit.value)
            .ok_or_else(|| format!("'{}' is not in the domain of '{}'", lit.value, lit.var))?;
        Ok((v, val))
    }

    fn resolve(&self, ids: &[ConstraintId]) -> Result<Vec<&Constraint>, String> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let &i = self
                .con_index
                .get(id)
                .ok_or_else(|| format!("Unknown constraint id '{id}'."))?;
            if seen.insert(i) {
                out.push(&self.constraints[i]);
            }
        }
        Ok(out)
    }

    fn label_arguments(&self, active: &[&Constraint]) -> ArgumentLabelling {
        let n = self.arguments.len();
        let mut put = vec![false; n];
        let mut raw_attacks = Vec::new();
        for c in active {
            match &c.kind {
                ConstraintKind::PutForward { argument } => put[self.arg_index[argument]] = true,
                ConstraintKind::Attack {
                    attacker, target, ..
                } => raw_attacks.push((self.arg_index[attacker], self.arg_index[target])),
                _ => {}
            }
        }
        let mut attackers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (a, t) in raw_attacks {
            if put[a] && put[t] && !attackers[t].contains(&a) {
                attackers[t].push(a);
            }
        }

        let mut label: Vec<Option<ArgumentLabel>> = (0..n)
            .map(|i| if put[i] { None } else { Some(ArgumentLabel::Absent) })
            .collect();
        loop {
            let mut changed = false;
            for t in 0..n {
                if label[t].is_some() {
                    continue;
                }
                if attackers[t].iter().all(|&a| label[a] == Some(ArgumentLabel::Out)) {
                    label[t] = Some(ArgumentLabel::In);
                    changed = true;
                } else if attackers[t].iter().any(|&a| label[a] == Some(ArgumentLabel::In)) {
                    label[t] = Some(ArgumentLabel::Out);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut statuses = BTreeMap::new();
        for (i, decl) in self.arguments.iter().enumerate() {
            let lab = label[i].unwrap_or(ArgumentLabel::Undec);
            let credulous = match lab {
                ArgumentLabel::In => true,
                ArgumentLabel::Undec => admissible_containing(i, &attackers),
                _ => false,
            };
            let defeaters = attackers[i]
                .iter()
                .filter(|&&a| matches!(label[a], Some(ArgumentLabel::In) | None))
                .map(|&a| self.arguments[a].id.clone())
                .collect();
            statuses.insert(
                decl.id.clone(),
                ArgumentStatus {
                    id: decl.id.clone(),
                    label: lab,
                    credulously_accepted: credulous,
                    defeaters,
                },
            );
        }
        ArgumentLabelling { statuses }
    }

    fn compile(&self, ids: &[ConstraintId]) -> Result<Active, String> {
        let active = self.resolve(ids)?;
        let labelling = self.label_arguments(&active);
        let nv = self.variables.len();
        let mut act = Active {
            init_domains: self
                .variables
                .iter()
                .map(|v| vec![true; v.domain.len()])
                .collect(),
            nogoods: Vec::new(),
            implies: Vec::new(),
            borders: Vec::new(),
            diffs: Vec::new(),
            timepoints: Vec::new(),
            contradiction: None,
        };
        let mut tp_index: BTreeMap<String, usize> = BTreeMap::new();
        let mut tp = |name: &str, act: &mut Active| -> usize {
            *tp_index.entry(name.to_string()).or_insert_with(|| {
                act.timepoints.push(name.to_string());
                act.timepoints.len() - 1
            })
        };
        let border_slot = |name: &str, act: &mut Active| -> usize {
            if let Some(i) = act.borders.iter().position(|b| b.id == name) {
                return i;
            }
            act.borders.push(BorderModel {
                id: name.to_string(),
                fixed_lower: 0.0,
                fixed_upper: 0.0,
                cost_lower: self.variables.iter().map(|v| vec![0.0; v.domain.len()]).collect(),
                cost_upper: self.variables.iter().map(|v| vec![0.0; v.domain.len()]).collect(),
                has_choice_terms: vec![false; nv],
                caps: Vec::new(),
            });
            act.borders.len() - 1
        };

        for c in &active {
            match &c.kind {
                ConstraintKind::Assign { choice } => {
                    let (v, val) = self.lit_index(choice)?;
                    for (i, allowed) in act.init_domains[v].iter_mut().enumerate() {
                        if i != val {
                            *allowed = false;
                        }
                    }
                }
                ConstraintKind::Exclude { choice } => {
                    let (v, val) = self.lit_index(choice)?;
                    act.init_domains[v][val] = false;
                }
                ConstraintKind::Nogood { choices } => {
                    let lits = choices
                        .iter()
                        .map(|l| self.lit_index(l))
                        .collect::<Result<Vec<_>, _>>()?;
                    act.nogoods.push(lits);
                }
                ConstraintKind::Implies {
                    antecedent,
                    consequent,
                } => {
                    act.implies
                        .push((self.lit_index(antecedent)?, self.lit_index(consequent)?));
                }
                ConstraintKind::PutForward { .. } | ConstraintKind::Attack { .. } => {}
                ConstraintKind::RequireAccepted { argument, mode } => {
                    let st = &labelling.statuses[argument];
                    if !st.accepted(*mode) && act.contradiction.is_none() {
                        act.contradiction = Some(format!(
                            "Argument '{argument}' is required ({mode:?}) but labelled {:?}{}.",
                            st.label,
                            defeater_suffix(&st.defeaters)
                        ));
                    }
                }
                ConstraintKind::Justifies {
                    argument,
                    choice,
                    mode,
                } => {
                    if !labelling.statuses[argument].accepted(*mode) {
                        let (v, val) = self.lit_index(choice)?;
                        act.init_domains[v][val] = false;
                    }
                }
                ConstraintKind::BorderCap {
                    border,
                    ceiling,
                    robust,
                } => {
                    let b = border_slot(border, &mut act);
                    act.borders[b].caps.push((*ceiling, *robust));
                }
                ConstraintKind::Draw { border, terms } => {
                    let b = border_slot(border, &mut act);
                    for t in terms {
                        match &t.when {
                            None => {
                                act.borders[b].fixed_lower += t.lower;
                                act.borders[b].fixed_upper += t.upper;
                            }
                            Some(l) => {
                                let (v, val) = self.lit_index(l)?;
                                act.borders[b].cost_lower[v][val] += t.lower;
                                act.borders[b].cost_upper[v][val] += t.upper;
                                act.borders[b].has_choice_terms[v] = true;
                            }
                        }
                    }
                }
                ConstraintKind::Difference {
                    from,
                    to,
                    lower,
                    upper,
                    when,
                } => {
                    let f = tp(from, &mut act);
                    let t = tp(to, &mut act);
                    let when = when.as_ref().map(|l| self.lit_index(l)).transpose()?;
                    act.diffs.push(DiffC {
                        from: f,
                        to: t,
                        lower: *lower,
                        upper: *upper,
                        when,
                    });
                }
            }
        }

        if act.contradiction.is_none()
            && let Some(v) = act.init_domains.iter().position(|d| !d.iter().any(|&b| b))
        {
            act.contradiction = Some(format!(
                "Variable '{}' has no remaining admissible value.",
                self.variables[v].id
            ));
        }
        if act.contradiction.is_none() && temporal_solution(&act, None).is_none() {
            act.contradiction =
                Some("Temporal difference constraints contain a negative cycle.".into());
        }
        Ok(act)
    }

    fn build_model(&self, act: &Active, assign: &[usize]) -> Model {
        let assignment = self
            .variables
            .iter()
            .zip(assign)
            .map(|(v, &i)| (v.id.clone(), v.domain[i].clone()))
            .collect();
        let border_usage = act
            .borders
            .iter()
            .map(|b| {
                let lo = b.fixed_lower
                    + assign.iter().enumerate().map(|(v, &i)| b.cost_lower[v][i]).sum::<f64>();
                let hi = b.fixed_upper
                    + assign.iter().enumerate().map(|(v, &i)| b.cost_upper[v][i]).sum::<f64>();
                (b.id.clone(), (lo, hi))
            })
            .collect();
        let schedule = temporal_solution(act, Some(assign))
            .map(|times| {
                let min = times.iter().copied().fold(f64::INFINITY, f64::min);
                act.timepoints
                    .iter()
                    .zip(times)
                    .map(|(name, t)| (name.clone(), t - min))
                    .collect()
            })
            .unwrap_or_default();
        Model {
            assignment,
            border_usage,
            schedule,
        }
    }
}

fn defeater_suffix(defeaters: &[String]) -> String {
    if defeaters.is_empty() {
        String::new()
    } else {
        format!(" (defeated by {})", defeaters.join(", "))
    }
}

fn one_hot(len: usize, idx: usize) -> Vec<bool> {
    (0..len).map(|i| i == idx).collect()
}

/// Is there an admissible (conflict-free, self-defending) set containing `target`?
fn admissible_containing(target: usize, attackers: &[Vec<usize>]) -> bool {
    fn attacks(attackers: &[Vec<usize>], a: usize, b: usize) -> bool {
        attackers[b].contains(&a)
    }
    fn extend(set: &mut Vec<usize>, attackers: &[Vec<usize>]) -> bool {
        let undefended = set.iter().flat_map(|&x| attackers[x].iter().copied()).find(|&b| {
            !attackers[b].iter().any(|c| set.contains(c))
        });
        let Some(b) = undefended else {
            return true;
        };
        for &c in &attackers[b] {
            let compatible = !attacks(attackers, c, c)
                && !set
                    .iter()
                    .any(|&x| attacks(attackers, c, x) || attacks(attackers, x, c));
            if compatible {
                set.push(c);
                if extend(set, attackers) {
                    return true;
                }
                set.pop();
            }
        }
        false
    }
    if attacks(attackers, target, target) {
        return false;
    }
    let mut set = vec![target];
    extend(&mut set, attackers)
}

struct BorderModel {
    id: String,
    fixed_lower: f64,
    fixed_upper: f64,
    cost_lower: Vec<Vec<f64>>,
    cost_upper: Vec<Vec<f64>>,
    has_choice_terms: Vec<bool>,
    /// (ceiling, robust)
    caps: Vec<(f64, bool)>,
}

impl BorderModel {
    fn bound(&self, doms: &[Vec<bool>], robust: bool) -> f64 {
        let (fixed, costs) = if robust {
            (self.fixed_upper, &self.cost_upper)
        } else {
            (self.fixed_lower, &self.cost_lower)
        };
        fixed
            + doms
                .iter()
                .enumerate()
                .filter(|(v, _)| self.has_choice_terms[*v])
                .map(|(v, d)| min_allowed(&costs[v], d))
                .sum::<f64>()
    }
}

fn min_allowed(costs: &[f64], dom: &[bool]) -> f64 {
    costs
        .iter()
        .zip(dom)
        .filter(|(_, a)| **a)
        .map(|(c, _)| *c)
        .fold(f64::INFINITY, f64::min)
}

struct DiffC {
    from: usize,
    to: usize,
    lower: f64,
    upper: f64,
    when: Option<(usize, usize)>,
}

struct Active {
    init_domains: Vec<Vec<bool>>,
    nogoods: Vec<Vec<(usize, usize)>>,
    implies: Vec<((usize, usize), (usize, usize))>,
    borders: Vec<BorderModel>,
    diffs: Vec<DiffC>,
    timepoints: Vec<String>,
    contradiction: Option<String>,
}

/// Bellman-Ford over active difference constraints. With `assign = None` only unconditional
/// constraints are considered. Returns a feasible schedule or `None` on a negative cycle.
fn temporal_solution(act: &Active, assign: Option<&[usize]>) -> Option<Vec<f64>> {
    let n = act.timepoints.len();
    let mut edges: Vec<(usize, usize, f64)> = Vec::new();
    for d in &act.diffs {
        let active = match (d.when, assign) {
            (None, _) => true,
            (Some((v, val)), Some(a)) => a[v] == val,
            (Some(_), None) => false,
        };
        if !active {
            continue;
        }
        if d.upper.is_finite() {
            edges.push((d.from, d.to, d.upper));
        }
        if d.lower.is_finite() {
            edges.push((d.to, d.from, -d.lower));
        }
    }
    let mut dist = vec![0.0f64; n];
    for _ in 0..=n {
        let mut changed = false;
        for &(u, v, w) in &edges {
            if dist[u] + w < dist[v] - EPS {
                dist[v] = dist[u] + w;
                changed = true;
            }
        }
        if !changed {
            return Some(dist);
        }
    }
    None
}

fn is_singleton(d: &[bool]) -> bool {
    d.iter().filter(|&&b| b).count() == 1
}

/// Forward-checking + bounds propagation to fixpoint. Returns `false` on domain wipe-out.
fn propagate(act: &Active, doms: &mut [Vec<bool>]) -> bool {
    loop {
        let mut changed = false;
        if doms.iter().any(|d| !d.iter().any(|&b| b)) {
            return false;
        }
        for ng in &act.nogoods {
            let mut open = None;
            let mut open_count = 0;
            let mut dead = false;
            for &(v, val) in ng {
                if !doms[v][val] {
                    dead = true;
                    break;
                }
                if !is_singleton(&doms[v]) {
                    open_count += 1;
                    open = Some((v, val));
                }
            }
            if dead {
                continue;
            }
            match (open_count, open) {
                (0, _) => return false,
                (1, Some((v, val))) => {
                    doms[v][val] = false;
                    changed = true;
                }
                _ => {}
            }
        }
        for &((a, va), (c, vc)) in &act.implies {
            if doms[a][va] && is_singleton(&doms[a]) {
                if !doms[c][vc] {
                    return false;
                }
                if !is_singleton(&doms[c]) {
                    doms[c] = one_hot(doms[c].len(), vc);
                    changed = true;
                }
            } else if doms[a][va] && !doms[c][vc] {
                doms[a][va] = false;
                changed = true;
            }
        }
        for b in &act.borders {
            for &(ceiling, robust) in &b.caps {
                let base = b.bound(doms, robust);
                if base > ceiling + EPS {
                    return false;
                }
                let costs = if robust { &b.cost_upper } else { &b.cost_lower };
                for v in 0..doms.len() {
                    if !b.has_choice_terms[v] {
                        continue;
                    }
                    let min_v = min_allowed(&costs[v], &doms[v]);
                    for val in 0..doms[v].len() {
                        if doms[v][val] && base - min_v + costs[v][val] > ceiling + EPS {
                            doms[v][val] = false;
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            return !doms.iter().any(|d| !d.iter().any(|&b| b));
        }
    }
}

#[derive(Clone, Copy)]
enum Goal {
    First,
    MinimizeBorder(usize),
    MinimizeBorderUpper(usize),
}

struct Search<'a> {
    act: &'a Active,
    goal: Goal,
    nodes: usize,
    max_nodes: usize,
    best_value: f64,
    best: Option<Vec<usize>>,
}

impl<'a> Search<'a> {
    fn new(act: &'a Active, goal: Goal) -> Self {
        Self {
            act,
            goal,
            nodes: 0,
            max_nodes: usize::MAX,
            best_value: f64::INFINITY,
            best: None,
        }
    }

    /// Returns `true` when the search should stop.
    fn dfs(&mut self, mut doms: Vec<Vec<bool>>) -> bool {
        self.nodes += 1;
        if self.nodes > self.max_nodes {
            return true;
        }
        if !propagate(self.act, &mut doms) {
            return false;
        }
        let target: Option<(usize, bool)> = match self.goal {
            Goal::First => None,
            Goal::MinimizeBorder(b) => Some((b, false)),
            Goal::MinimizeBorderUpper(b) => Some((b, true)),
        };
        if let Some((b, robust)) = target
            && self.best.is_some()
            && self.act.borders[b].bound(&doms, robust) >= self.best_value - EPS
        {
            return false;
        }
        let pick = doms
            .iter()
            .enumerate()
            .map(|(v, d)| (v, d.iter().filter(|&&x| x).count()))
            .filter(|&(_, n)| n > 1)
            .min_by_key(|&(_, n)| n)
            .map(|(v, _)| v);
        match pick {
            None => {
                let assign: Vec<usize> = doms
                    .iter()
                    .map(|d| d.iter().position(|&x| x).unwrap_or(0))
                    .collect();
                if temporal_solution(self.act, Some(&assign)).is_none() {
                    return false;
                }
                match target {
                    None => {
                        self.best = Some(assign);
                        true
                    }
                    Some((b, robust)) => {
                        let value = self.act.borders[b].bound(&doms, robust);
                        if self.best.is_none() || value < self.best_value - EPS {
                            self.best_value = value;
                            self.best = Some(assign);
                        }
                        false
                    }
                }
            }
            Some(v) => {
                for val in 0..doms[v].len() {
                    if !doms[v][val] {
                        continue;
                    }
                    let mut child = doms.clone();
                    child[v] = one_hot(child[v].len(), val);
                    if self.dfs(child) {
                        return true;
                    }
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<ConstraintId> {
        v.iter().map(|s| ConstraintId::from(*s)).collect()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn morph_store() -> ConstraintStore {
        let mut s = ConstraintStore::new();
        s.add_variable("power", strings(&["cr2032", "lipo"])).unwrap();
        s.add_variable("radio", strings(&["ble", "wifi"])).unwrap();
        s.add_constraint(
            "ng",
            "CR2032 cannot source Wi-Fi TX",
            ConstraintKind::Nogood {
                choices: vec![Literal::new("power", "cr2032"), Literal::new("radio", "wifi")],
            },
        )
        .unwrap();
        s.add_constraint(
            "lock_wifi",
            "Lock Wi-Fi",
            ConstraintKind::Assign {
                choice: Literal::new("radio", "wifi"),
            },
        )
        .unwrap();
        s.add_constraint(
            "lock_coin",
            "Lock coin cell",
            ConstraintKind::Assign {
                choice: Literal::new("power", "cr2032"),
            },
        )
        .unwrap();
        s
    }

    #[test]
    fn finite_domain_nogood_and_locks() {
        let s = morph_store();
        assert!(s.is_consistent(&ids(&["ng"])));
        assert!(s.is_consistent(&ids(&["ng", "lock_wifi"])));
        assert!(!s.is_consistent(&ids(&["ng", "lock_wifi", "lock_coin"])));
        assert!(s.is_consistent(&ids(&["lock_wifi", "lock_coin"])));

        let out = s.check_sat(&ids(&["ng", "lock_wifi"])).unwrap();
        let model = out.model.unwrap();
        assert_eq!(model.assignment["power"], "lipo");
        assert!(s.check_sat(&ids(&["nope"])).is_err());
    }

    #[test]
    fn brave_and_cautious_consequences() {
        let s = morph_store();
        let free = s.consequences(&ids(&["ng"])).unwrap();
        assert!(free.satisfiable);
        assert_eq!(free.brave["power"], strings(&["cr2032", "lipo"]));
        assert!(free.cautious["power"].is_empty());

        let driven = s.consequences(&ids(&["ng", "lock_wifi"])).unwrap();
        assert_eq!(driven.brave["power"], strings(&["lipo"]));
        assert_eq!(driven.cautious["power"], strings(&["lipo"]));

        let dead = s.consequences(&ids(&["ng", "lock_wifi", "lock_coin"])).unwrap();
        assert!(!dead.satisfiable);
        assert!(dead.brave["power"].is_empty());
    }

    #[test]
    fn implication_propagates_both_directions() {
        let mut s = ConstraintStore::new();
        s.add_variable("a", strings(&["x", "y"])).unwrap();
        s.add_variable("b", strings(&["p", "q"])).unwrap();
        s.add_constraint(
            "imp",
            "x requires p",
            ConstraintKind::Implies {
                antecedent: Literal::new("a", "x"),
                consequent: Literal::new("b", "p"),
            },
        )
        .unwrap();
        s.add_constraint("bq", "", ConstraintKind::Assign { choice: Literal::new("b", "q") })
            .unwrap();
        s.add_constraint("ax", "", ConstraintKind::Assign { choice: Literal::new("a", "x") })
            .unwrap();
        let c = s.consequences(&ids(&["imp", "bq"])).unwrap();
        assert_eq!(c.cautious["a"], strings(&["y"]));
        assert!(!s.is_consistent(&ids(&["imp", "bq", "ax"])));
    }

    #[test]
    fn linear_resource_border_bounds_and_optimum() {
        let mut s = ConstraintStore::new();
        s.add_variable("mcu", strings(&["cheap", "fast"])).unwrap();
        s.add_variable("case", strings(&["abs", "alu"])).unwrap();
        s.add_constraint(
            "fixed",
            "PCB fab",
            ConstraintKind::Draw {
                border: "bom".into(),
                terms: vec![CostTerm::fixed(10.0, 12.0)],
            },
        )
        .unwrap();
        s.add_constraint(
            "costs",
            "option costs",
            ConstraintKind::Draw {
                border: "bom".into(),
                terms: vec![
                    CostTerm::on_choice(Literal::new("mcu", "cheap"), 1.0, 1.5),
                    CostTerm::on_choice(Literal::new("mcu", "fast"), 6.0, 7.0),
                    CostTerm::on_choice(Literal::new("case", "abs"), 2.0, 2.0),
                    CostTerm::on_choice(Literal::new("case", "alu"), 8.0, 9.0),
                ],
            },
        )
        .unwrap();
        s.add_constraint(
            "cap",
            "BOM <= 20",
            ConstraintKind::BorderCap {
                border: "bom".into(),
                ceiling: 20.0,
                robust: false,
            },
        )
        .unwrap();
        s.add_constraint(
            "robust_cap",
            "BOM upper <= 15",
            ConstraintKind::BorderCap {
                border: "bom".into(),
                ceiling: 15.0,
                robust: true,
            },
        )
        .unwrap();
        s.add_constraint("fast", "", ConstraintKind::Assign { choice: Literal::new("mcu", "fast") })
            .unwrap();
        s.add_constraint("alu", "", ConstraintKind::Assign { choice: Literal::new("case", "alu") })
            .unwrap();

        let base = ids(&["fixed", "costs", "cap"]);
        let c = s.consequences(&base).unwrap();
        // fast+alu = 24 > 20, others fine.
        assert_eq!(c.brave["mcu"], strings(&["cheap", "fast"]));
        assert!(!s.is_consistent(&ids(&["fixed", "costs", "cap", "fast", "alu"])));
        assert!(s.is_consistent(&ids(&["fixed", "costs", "cap", "fast"])));

        // Robust cap: 12 + 1.5 + 2 = 15.5 > 15 even for the cheapest -> infeasible.
        assert!(!s.is_consistent(&ids(&["fixed", "costs", "robust_cap"])));

        let opt = s.min_border_usage(&ids(&["fixed", "costs"]), "bom").unwrap().unwrap();
        assert!((opt.min_lower - 13.0).abs() < 1e-9);
        assert!((opt.upper_at_min - 15.5).abs() < 1e-9);
        assert_eq!(opt.assignment["mcu"], "cheap");

        let out = s.check_sat(&ids(&["fixed", "costs", "fast"])).unwrap();
        let (lo, _) = out.model.unwrap().border_usage["bom"];
        assert!(lo >= 18.0 - 1e-9);
    }

    fn argument_store() -> ConstraintStore {
        let mut s = ConstraintStore::new();
        for (id, label) in [
            ("claim", "Li-SOCl2 lasts 24 months"),
            ("undercut", "Capacitor leakage unverified"),
            ("measure", "Leakage measured at 2uA"),
            ("pro", "LoRa needed for range"),
            ("con", "BLE mesh covers range"),
        ] {
            s.add_argument(id, label).unwrap();
            s.add_constraint(
                format!("put_{id}"),
                label,
                ConstraintKind::PutForward {
                    argument: id.into(),
                },
            )
            .unwrap();
        }
        let attack = |s: &mut ConstraintStore, id: &str, a: &str, t: &str, k: AttackKind| {
            s.add_constraint(
                id,
                "",
                ConstraintKind::Attack {
                    attacker: a.into(),
                    target: t.into(),
                    kind: k,
                },
            )
            .unwrap();
        };
        attack(&mut s, "u1", "undercut", "claim", AttackKind::Undercut);
        attack(&mut s, "m1", "measure", "undercut", AttackKind::Rebut);
        attack(&mut s, "r1", "pro", "con", AttackKind::Rebut);
        attack(&mut s, "r2", "con", "pro", AttackKind::Rebut);
        s
    }

    #[test]
    fn grounded_reinstatement_and_credulous_rebuttal() {
        let s = argument_store();
        let puts = ids(&["put_claim", "put_undercut", "put_pro", "put_con"]);
        let mut with_u = puts.clone();
        with_u.extend(ids(&["u1", "r1", "r2"]));
        let l = s.argument_labelling(&with_u).unwrap();
        assert_eq!(l.statuses["claim"].label, ArgumentLabel::Out);
        assert_eq!(l.statuses["claim"].defeaters, strings(&["undercut"]));
        assert_eq!(l.statuses["pro"].label, ArgumentLabel::Undec);
        assert!(l.statuses["pro"].credulously_accepted);
        assert_eq!(l.statuses["measure"].label, ArgumentLabel::Absent);

        let mut reinstated = with_u.clone();
        reinstated.extend(ids(&["put_measure", "m1"]));
        let l = s.argument_labelling(&reinstated).unwrap();
        assert_eq!(l.statuses["undercut"].label, ArgumentLabel::Out);
        assert_eq!(l.statuses["claim"].label, ArgumentLabel::In);
    }

    #[test]
    fn odd_cycle_is_not_credulously_accepted() {
        let mut s = ConstraintStore::new();
        for a in ["a", "b", "c"] {
            s.add_argument(a, a).unwrap();
            s.add_constraint(format!("p{a}"), "", ConstraintKind::PutForward { argument: a.into() })
                .unwrap();
        }
        for (x, y) in [("a", "b"), ("b", "c"), ("c", "a")] {
            s.add_constraint(
                format!("{x}{y}"),
                "",
                ConstraintKind::Attack {
                    attacker: x.into(),
                    target: y.into(),
                    kind: AttackKind::Rebut,
                },
            )
            .unwrap();
        }
        let l = s.argument_labelling(&s.all_ids()).unwrap();
        for a in ["a", "b", "c"] {
            assert_eq!(l.statuses[a].label, ArgumentLabel::Undec);
            assert!(!l.statuses[a].credulously_accepted);
        }
    }

    #[test]
    fn justification_and_required_acceptance() {
        let mut s = argument_store();
        s.add_variable("power", strings(&["lisocl2", "lipo"])).unwrap();
        s.add_constraint(
            "just",
            "Li-SOCl2 justified by claim",
            ConstraintKind::Justifies {
                argument: "claim".into(),
                choice: Literal::new("power", "lisocl2"),
                mode: AcceptanceMode::Skeptical,
            },
        )
        .unwrap();
        s.add_constraint(
            "lock",
            "",
            ConstraintKind::Assign {
                choice: Literal::new("power", "lisocl2"),
            },
        )
        .unwrap();
        s.add_constraint(
            "need_pro",
            "",
            ConstraintKind::RequireAccepted {
                argument: "pro".into(),
                mode: AcceptanceMode::Skeptical,
            },
        )
        .unwrap();
        s.add_constraint(
            "need_pro_cred",
            "",
            ConstraintKind::RequireAccepted {
                argument: "pro".into(),
                mode: AcceptanceMode::Credulous,
            },
        )
        .unwrap();

        let defeated = ids(&["put_claim", "put_undercut", "u1", "just", "lock"]);
        let out = s.check_sat(&defeated).unwrap();
        assert!(!out.satisfiable);

        let mut reinstated = defeated.clone();
        reinstated.extend(ids(&["put_measure", "m1"]));
        assert!(s.is_consistent(&reinstated));

        let rebut = ids(&["put_pro", "put_con", "r1", "r2"]);
        let mut sk = rebut.clone();
        sk.push("need_pro".into());
        let out = s.check_sat(&sk).unwrap();
        assert!(!out.satisfiable);
        assert!(out.reason.unwrap().contains("defeated by con"));
        let mut cr = rebut;
        cr.push("need_pro_cred".into());
        assert!(s.is_consistent(&cr));
    }

    #[test]
    fn conditional_difference_constraints() {
        let mut s = ConstraintStore::new();
        s.add_variable("vendor", strings(&["express", "cheap"])).unwrap();
        s.add_constraint(
            "deadline",
            "boards within 14 days",
            ConstraintKind::Difference {
                from: "order".into(),
                to: "boards".into(),
                lower: 0.0,
                upper: 14.0,
                when: None,
            },
        )
        .unwrap();
        s.add_constraint(
            "cheap_lead",
            "cheap vendor lead time >= 21 days",
            ConstraintKind::Difference {
                from: "order".into(),
                to: "boards".into(),
                lower: 21.0,
                upper: 30.0,
                when: Some(Literal::new("vendor", "cheap")),
            },
        )
        .unwrap();
        let c = s.consequences(&s.all_ids()).unwrap();
        assert_eq!(c.cautious["vendor"], strings(&["express"]));
        let model = s.check_sat(&s.all_ids()).unwrap().model.unwrap();
        let dt = model.schedule["boards"] - model.schedule["order"];
        assert!((0.0..=14.0).contains(&dt));

        s.add_constraint(
            "impossible",
            "",
            ConstraintKind::Difference {
                from: "boards".into(),
                to: "order".into(),
                lower: 1.0,
                upper: 5.0,
                when: None,
            },
        )
        .unwrap();
        let out = s.check_sat(&s.all_ids()).unwrap();
        assert!(!out.satisfiable);
        assert!(out.reason.unwrap().contains("negative cycle"));
    }

    #[test]
    fn rejects_malformed_constraints() {
        let mut s = morph_store();
        assert!(s
            .add_constraint("x", "", ConstraintKind::Assign { choice: Literal::new("power", "nuclear") })
            .is_err());
        assert!(s
            .add_constraint("ng", "", ConstraintKind::Nogood { choices: vec![] })
            .is_err());
        assert!(s
            .add_constraint(
                "d",
                "",
                ConstraintKind::Draw {
                    border: "b".into(),
                    terms: vec![CostTerm::fixed(3.0, 1.0)]
                }
            )
            .is_err());
        assert!(s.add_variable("power", strings(&["x"])).is_err());
        assert!(s.add_variable("empty", vec![]).is_err());
    }
}
