//! Bounded arithmetic on the caller's current evidence. See docs/CALCULATIONS.md.
//! No expression text, model calls, external solvers or ambient state.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upper: Option<f64>,
    pub unit: String,
    pub quality: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    /// Derive the exact additive threshold alarm. This proves the reduction,
    /// never a numerical percentile or an observed result for a time window.
    NearestRank {
        percentile: String,
        threshold: String,
    },
    Compare {
        left: Expr,
        op: Op,
        right: Expr,
    },
    Exponent {
        groups: Vec<Group>,
        threshold: f64,
        control: [f64; 2],
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Expr {
    Fact(String),
    Add(Vec<Expr>),
    Sub(Box<[Expr; 2]>),
    Mul(Vec<Expr>),
    Div(Box<[Expr; 2]>),
    Min(Vec<Expr>),
    Max(Vec<Expr>),
    Floor(Box<Expr>),
    /// Structural, dimensionless coefficient. Valid only in a product
    /// with evidence or as the divisor of an evidence-backed expression.
    #[serde(untagged)]
    Factor(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Le,
    Lt,
    Ge,
    Gt,
    Eq,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    pub short: String,
    pub long: String,
    pub control_short: String,
    pub control_long: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Met,
    Failed,
    Unresolved,
    Unsupported,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::Failed => "failed",
            Self::Unresolved => "unresolved",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Evaluation {
    pub status: Status,
    pub summary: String,
    pub detail: BTreeMap<String, f64>,
    pub coverage: BTreeMap<String, String>,
    pub assumptions: Vec<String>,
    pub limitations: Vec<String>,
}

impl Rule {
    /// Include every required control and every operand even when a sibling
    /// is missing. A later edit to any of them must trigger recomputation.
    pub fn references(&self) -> Vec<String> {
        let mut ids = BTreeSet::new();
        match self {
            Self::NearestRank {
                percentile,
                threshold,
            } => {
                ids.extend([percentile, threshold]);
            }
            Self::Compare { left, right, .. } => {
                let mut stack = vec![left, right];
                while let Some(node) = stack.pop() {
                    match node {
                        Expr::Fact(id) => {
                            ids.insert(id);
                        }
                        Expr::Add(xs) | Expr::Mul(xs) | Expr::Min(xs) | Expr::Max(xs) => {
                            stack.extend(xs)
                        }
                        Expr::Sub(xs) | Expr::Div(xs) => stack.extend(xs.iter()),
                        Expr::Floor(x) => stack.push(x),
                        Expr::Factor(_) => {}
                    }
                }
            }
            Self::Exponent { groups, .. } => {
                for g in groups {
                    ids.extend([&g.short, &g.long, &g.control_short, &g.control_long]);
                }
            }
        }
        ids.into_iter().cloned().collect()
    }
}

type Check<T> = Result<T, String>;
const RANGE: &str = "Value exceeds the supported exact range. Rescale the inputs.";
const SAFE_INTEGER: i128 = (1 << 53) - 1;

/// Decimal values are the shortest round-trip spelling of each supplied f64.
/// Reduced signed 63-bit components guarantee that every product, sum of two
/// products and cross-comparison fits i128, including both signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Number {
    n: i64,
    d: i64,
}

impl Number {
    const ZERO: Self = Self::int(0);
    const ONE: Self = Self::int(1);

    const fn int(n: i64) -> Self {
        Self { n, d: 1 }
    }

    fn new(mut n: i128, mut d: i128) -> Check<Self> {
        if d == 0 {
            return Err("Division by zero.".into());
        }
        if d < 0 {
            (n, d) = (-n, -d);
        }
        let (mut a, mut b) = (n.abs(), d);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        n /= a;
        d /= a;
        if n.abs() > i64::MAX as i128 || d > i64::MAX as i128 || n.abs() > SAFE_INTEGER * d {
            return Err(RANGE.into());
        }
        Ok(Self {
            n: n as i64,
            d: d as i64,
        })
    }

    fn decimal(value: f64) -> Check<Self> {
        if !value.is_finite() || value.abs() > SAFE_INTEGER as f64 {
            return Err(RANGE.into());
        }
        let s = value.to_string();
        let digits = s.split_once('.').map_or(0, |(_, tail)| tail.len());
        let d = 10_i128.checked_pow(digits as u32).ok_or(RANGE)?;
        let n = s.replace('.', "").parse::<i128>().map_err(|_| RANGE)?;
        Self::new(n, d)
    }

    fn display(self) -> f64 {
        self.n as f64 / self.d as f64
    }

    fn add(self, rhs: Self) -> Check<Self> {
        Self::new(
            self.n as i128 * rhs.d as i128 + rhs.n as i128 * self.d as i128,
            self.d as i128 * rhs.d as i128,
        )
    }

    fn neg(self) -> Self {
        Self { n: -self.n, ..self }
    }

    fn mul(self, rhs: Self) -> Check<Self> {
        Self::new(
            self.n as i128 * rhs.n as i128,
            self.d as i128 * rhs.d as i128,
        )
    }

    fn div(self, rhs: Self) -> Check<Self> {
        Self::new(
            self.n as i128 * rhs.d as i128,
            self.d as i128 * rhs.n as i128,
        )
    }

    fn floor(self) -> Self {
        Self::int(self.n.div_euclid(self.d))
    }
}

impl Ord for Number {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.n as i128 * other.d as i128).cmp(&(other.n as i128 * self.d as i128))
    }
}

impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A unit is a product of named factors with signed exponents. Unrecognized
/// atoms (e.g. "sacks") only cancel the very same atom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Unit(BTreeMap<String, i32>);

impl Unit {
    fn is_storage(&self) -> bool {
        self.0.len() == 1 && self.0.get("bytes") == Some(&1)
    }

    fn factor(&mut self, atom: &str, power: i32) {
        let exp = self.0.entry(atom.into()).or_default();
        *exp += power;
        if *exp == 0 {
            self.0.remove(atom);
        }
    }

    fn parse(text: &str) -> Check<(Self, Number)> {
        if text.len() > 96 {
            return Err("Unit exceeds 96 bytes.".into());
        }
        let mut unit = Self::default();
        let mut scale = Number::ONE;
        let mut sign = 1;
        for term in text.split_inclusive(['*', '/']) {
            let atom = term.trim_end_matches(['*', '/']);
            if atom.is_empty()
                || !atom
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_$%µπ^-".contains(c))
            {
                return Err(format!("Invalid unit {text:?}."));
            }
            let (base, numerator, denominator) = match atom {
                "1" | "dimensionless" | "ratio" => ("1", 1, 1),
                "bit" | "bits" => ("bytes", 1, 8),
                "B" | "byte" | "bytes" => ("bytes", 1, 1),
                "KiB" => ("bytes", 1 << 10, 1),
                "MiB" => ("bytes", 1 << 20, 1),
                "GiB" => ("bytes", 1 << 30, 1),
                "ns" => ("s", 1, 1_000_000_000),
                "us" | "µs" => ("s", 1, 1_000_000),
                "ms" => ("s", 1, 1_000),
                "s" | "sec" | "second" | "seconds" => ("s", 1, 1),
                "min" | "minute" | "minutes" => ("s", 60, 1),
                "h" | "hour" | "hours" => ("s", 3_600, 1),
                "d" | "day" | "days" => ("s", 86_400, 1),
                "Hz" => ("Hz", 1, 1),
                "kHz" => ("Hz", 1_000, 1),
                _ => (atom, 1, 1),
            };
            match base {
                "1" => {}
                "Hz" => unit.factor("s", -sign),
                _ => unit.factor(base, sign),
            }
            let factor = Number::new(numerator, denominator)?;
            scale = if sign > 0 {
                scale.mul(factor)?
            } else {
                scale.div(factor)?
            };
            sign = if term.ends_with('/') { -1 } else { 1 };
        }
        if text.is_empty() || text.ends_with(['*', '/']) {
            return Err(format!("Invalid unit {text:?}. Use 1 for a scalar."));
        }
        Ok((unit, scale))
    }

    fn label(&self) -> String {
        let parts: Vec<_> = self
            .0
            .iter()
            .map(|(atom, &power)| {
                if power == 1 {
                    atom.clone()
                } else {
                    format!("{atom}^{power}")
                }
            })
            .collect();
        if parts.is_empty() {
            "1".into()
        } else {
            parts.join("*")
        }
    }
}

#[derive(Clone, Debug)]
struct Quantity {
    low: Number,
    high: Number,
    unit: Unit,
}

impl Quantity {
    fn read(input: &Input) -> Check<Self> {
        let (unit, scale) = Unit::parse(&input.unit)?;
        let low = Number::decimal(input.value)?.mul(scale)?;
        let high = Number::decimal(input.upper.unwrap_or(input.value))?.mul(scale)?;
        if high < low {
            return Err("Interval endpoints are reversed.".into());
        }
        if (matches!(input.quality.as_str(), "exact" | "point") && low != high)
            || (input.quality == "above_through" && input.upper.is_some())
        {
            return Err("The evidence class requires a single value.".into());
        }
        if matches!(input.unit.as_str(), "bit" | "bits") {
            // A packed stream can contain multiple sub-byte values. Compare
            // the final storage allocation only if it fills whole bytes.
            if low < Number::ZERO || 8 % low.d != 0 || 8 % high.d != 0 {
                return Err("Bit counts must be nonnegative whole numbers.".into());
            }
        } else if unit.is_storage() && (low < Number::ZERO || low.d != 1 || high.d != 1) {
            return Err("Storage inputs must be nonnegative whole bytes.".into());
        }
        Ok(Self { low, high, unit })
    }

    fn same_unit(&self, rhs: &Self) -> Check<()> {
        if self.unit != rhs.unit {
            return Err(format!(
                "Incompatible units {} and {}.",
                self.unit.label(),
                rhs.unit.label()
            ));
        }
        Ok(())
    }

    fn product(mut self, rhs: Self, divide: bool) -> Check<Self> {
        if divide && rhs.low <= Number::ZERO && rhs.high >= Number::ZERO {
            return Err("Divisor interval contains zero.".into());
        }
        let op = if divide { Number::div } else { Number::mul };
        let values = [
            op(self.low, rhs.low)?,
            op(self.low, rhs.high)?,
            op(self.high, rhs.low)?,
            op(self.high, rhs.high)?,
        ];
        for (atom, power) in rhs.unit.0 {
            self.unit.factor(&atom, if divide { -power } else { power });
        }
        self.low = *values.iter().min().unwrap();
        self.high = *values.iter().max().unwrap();
        Ok(self)
    }

    fn minus(self, rhs: Self) -> Check<Self> {
        self.same_unit(&rhs)?;
        Ok(Self {
            low: self.low.add(rhs.high.neg())?,
            high: self.high.add(rhs.low.neg())?,
            unit: self.unit,
        })
    }

    fn display(&self) -> String {
        if self.low == self.high {
            if self.low.d == 1 {
                self.low.n.to_string()
            } else {
                self.low.display().to_string()
            }
        } else {
            format!("[{}, {}]", self.low.display(), self.high.display())
        }
    }

    fn readable(&self, preferred: Option<&str>) -> String {
        if let Some(name) = preferred
            && matches!(
                name,
                "ms" | "us" | "µs" | "ns" | "min" | "h" | "d" | "KiB" | "GiB"
            )
            && let Ok((unit, scale)) = Unit::parse(name)
            && self.unit == unit
            && let (Ok(low), Ok(high)) = (self.low.div(scale), self.high.div(scale))
        {
            let converted = Self { low, high, unit };
            return format!("{} {name}", converted.display());
        }
        let unit = self.unit.label();
        let raw = self.display();
        if self.unit.0.is_empty() {
            return raw;
        }
        if self.unit.is_storage() && self.low == self.high && self.low.n.unsigned_abs() >= 1_048_576
        {
            let mib = self.low.display() / 1_048_576.0;
            if self.low.n % 1_048_576 == 0 {
                format!("{mib} MiB ({raw} {unit})")
            } else if (mib * 100.0).round() % 100.0 == 0.0 {
                format!("≈{mib:.5} MiB ({raw} {unit})")
            } else {
                format!("≈{mib:.2} MiB ({raw} {unit})")
            }
        } else {
            format!("{raw} {unit}")
        }
    }

    fn record(&self, key: &str, out: &mut Evaluation) {
        if self.low == self.high {
            out.detail.insert(key.into(), self.low.display());
        } else {
            out.detail.insert(format!("{key}_low"), self.low.display());
            out.detail
                .insert(format!("{key}_high"), self.high.display());
        }
    }
}

type Values = BTreeMap<String, Quantity>;

struct Work {
    remaining: usize,
    factors: BTreeSet<u32>,
}

impl Expr {
    fn eval(
        &self,
        values: &Values,
        depth: usize,
        work: &mut Work,
        coefficient: bool,
    ) -> Check<Quantity> {
        if depth > 24 || work.remaining == 0 {
            return Err("Comparison exceeds 24 levels or 256 nodes.".into());
        }
        work.remaining -= 1;
        let mut child = |x: &Expr, scale| x.eval(values, depth + 1, work, scale);
        match self {
            Self::Factor(n) => {
                if *n == 0 || !coefficient {
                    return Err("Use a fact for a measurement or limit. Only positive integer multipliers and divisors may be bare numbers.".into());
                }
                work.factors.insert(*n);
                let exact = Number::new(i128::from(*n), 1)?;
                Ok(Quantity {
                    low: exact,
                    high: exact,
                    unit: Unit::default(),
                })
            }
            Self::Fact(id) => values
                .get(id)
                .cloned()
                .ok_or_else(|| format!("Missing {id:?}.")),
            Self::Sub(xs) => child(&xs[0], false)?.minus(child(&xs[1], false)?),
            Self::Div(xs) => child(&xs[0], false)?.product(child(&xs[1], true)?, true),
            Self::Floor(x) => {
                let q = child(x, false)?;
                Ok(Quantity {
                    low: q.low.floor(),
                    high: q.high.floor(),
                    ..q
                })
            }
            Self::Add(xs) | Self::Mul(xs) | Self::Min(xs) | Self::Max(xs) => {
                let (head, rest) = xs.split_first().ok_or("An expression has no operands.")?;
                let scale = matches!(self, Self::Mul(_))
                    && xs.iter().any(|x| !matches!(x, Self::Factor(_)));
                let mut acc = child(head, scale)?;
                for x in rest {
                    let rhs = child(x, scale)?;
                    if matches!(self, Self::Mul(_)) {
                        acc = acc.product(rhs, false)?;
                        continue;
                    }
                    acc.same_unit(&rhs)?;
                    (acc.low, acc.high) = match self {
                        Self::Add(_) => (acc.low.add(rhs.low)?, acc.high.add(rhs.high)?),
                        Self::Min(_) => (acc.low.min(rhs.low), acc.high.min(rhs.high)),
                        Self::Max(_) => (acc.low.max(rhs.low), acc.high.max(rhs.high)),
                        _ => unreachable!(),
                    };
                }
                Ok(acc)
            }
        }
    }
}

fn compare(
    left: &Expr,
    op: Op,
    right: &Expr,
    values: &Values,
    preferred: Option<&str>,
    out: &mut Evaluation,
) -> Check<()> {
    if values.len() != out.coverage.len() {
        out.summary = out.limitations.join(" ");
        return Ok(());
    }
    let mut work = Work {
        remaining: 256,
        factors: BTreeSet::new(),
    };
    let a = left.eval(values, 1, &mut work, false)?;
    let b = right.eval(values, 1, &mut work, false)?;
    let mut assumption = String::new();
    if !work.factors.is_empty() {
        let numbers = work
            .factors
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let note = format!("The calculation assumes fixed dimensionless factors ({numbers}).");
        out.assumptions.push(note.clone());
        assumption = format!("{note} ");
    }
    a.same_unit(&b)?;
    if a.unit.is_storage() && [a.low, a.high, b.low, b.high].iter().any(|n| n.d != 1) {
        return Err("Storage comparisons require whole bytes.".into());
    }
    a.record("left", out);
    b.record("right", out);
    let mut margin = match op {
        Op::Le | Op::Lt => b.clone().minus(a.clone())?,
        _ => a.clone().minus(b.clone())?,
    };
    let requirement = match op {
        Op::Le => "a maximum of",
        Op::Lt => "a requirement of strictly less than",
        Op::Ge => "a minimum of",
        Op::Gt => "a requirement of strictly more than",
        Op::Eq => {
            // Signed distance to equality is zero on a match, negative otherwise.
            let closest = margin.low.neg().min(margin.high).min(Number::ZERO);
            margin.low = margin.low.min(margin.high.neg());
            margin.high = closest;
            "a required value of"
        }
    };
    margin.record("margin", out);
    let gap = Quantity {
        low: margin.high.neg().max(Number::ZERO),
        high: margin.low.neg().max(Number::ZERO),
        unit: margin.unit.clone(),
    };
    gap.record("gap", out);
    let accepts = |v| {
        if matches!(op, Op::Lt | Op::Gt) {
            v > Number::ZERO
        } else {
            v >= Number::ZERO
        }
    };
    let status = if accepts(margin.low) {
        Status::Met
    } else if !accepts(margin.high) {
        Status::Failed
    } else {
        out.limitations
            .push("The intervals allow both outcomes.".into());
        Status::Unresolved
    };
    let mut reason = "";
    out.status = if out.coverage.values().any(|q| q == "estimate") {
        reason = "An estimate only gives a scenario.";
        Status::Unresolved
    } else if out.coverage.values().any(|q| q == "point") {
        // A direct counterexample can falsify a limit. A point cannot bound
        // future values. Aggregating points can invent a simultaneous state.
        let direct_point = matches!(left, Expr::Fact(id) if out.coverage[id] == "point");
        let certified_limit = matches!(right, Expr::Fact(id) if matches!(out.coverage[id].as_str(), "hard_bound" | "exact"));
        if direct_point && certified_limit && status == Status::Failed {
            reason = "A direct observation violates the limit.";
            Status::Failed
        } else {
            reason = "A point observation cannot establish a guarantee.";
            Status::Unresolved
        }
    } else {
        status
    };
    if !reason.is_empty() {
        out.limitations.push(reason.into());
    }
    let comparison = if matches!(op, Op::Eq) {
        format!("difference of {}", gap.readable(preferred))
    } else if margin.high < Number::ZERO {
        format!("shortfall of {}", gap.readable(preferred))
    } else if matches!(op, Op::Lt | Op::Gt) && margin.high == Number::ZERO {
        "fails even at equality".into()
    } else {
        format!("margin of {}", margin.readable(preferred))
    };
    out.summary = format!(
        "{assumption}{} against {requirement} {}. Calculated {comparison}. {}",
        a.readable(preferred),
        b.readable(preferred),
        out.limitations.join(" ")
    )
    .trim_end()
    .into();
    Ok(())
}

/// Integer limbs in most-significant-first order. The caller only needs
/// base^power * 2^shift, with power <= 100 and shift <= 1600. Each multiply
/// is one 64-bit limb times a positive 63-bit integer plus a 63-bit carry.
fn scaled_power(base: i64, power: i64, shift: i64) -> Vec<u64> {
    let mut limbs = vec![1_u64 << (shift % 64)];
    for _ in 0..power {
        let mut carry = 0_u128;
        for limb in &mut limbs {
            let value = *limb as u128 * base as u128 + carry;
            *limb = value as u64;
            carry = value >> 64;
        }
        if carry != 0 {
            limbs.push(carry as u64);
        }
    }
    limbs.reverse();
    limbs.resize(limbs.len() + (shift / 64) as usize, 0);
    limbs
}

fn exponent(value: f64) -> Check<Number> {
    let x = Number::decimal(value)?;
    if x.d > 100 || value.abs() > 16.0 {
        return Err("Exponent must be in [-16, 16] with reduced denominator at most 100.".into());
    }
    Ok(x)
}

/// log2(n/d) compared to p/q, equivalently n^q compared to d^q * 2^p.
/// Neither the displayed logarithm nor the rounded critical time decides it.
fn compare_log(ratio: Number, z: Number) -> Ordering {
    let a = scaled_power(ratio.n, z.d, (-z.n).max(0));
    let b = scaled_power(ratio.d, z.d, z.n.max(0));
    a.len().cmp(&b.len()).then_with(|| a.cmp(&b))
}

fn clock<'a>(
    id: &str,
    values: &'a Values,
    out: &mut Evaluation,
    allow_history: bool,
) -> Check<Option<&'a Quantity>> {
    let Some(x) = values.get(id) else {
        return Ok(None);
    };
    let quality = &out.coverage[id];
    if !(quality == "first_crossing" || allow_history && quality == "above_through") {
        out.limitations
            .push(format!("{id:?} needs a certified first crossing."));
        return Ok(None);
    }
    if x.low <= Number::ZERO {
        return Err(format!("Clock {id:?} must be positive."));
    }
    Ok(Some(x))
}

fn check_group(
    g: &Group,
    z: Number,
    band: [Number; 2],
    values: &Values,
    out: &mut Evaluation,
) -> Check<(Status, String)> {
    let name = &g.name;
    let short = clock(&g.short, values, out, false)?;
    let long = clock(&g.long, values, out, true)?;
    let control_short = clock(&g.control_short, values, out, false)?;
    let control_long = clock(&g.control_long, values, out, false)?;
    let mut units = [short, long, control_short, control_long]
        .into_iter()
        .flatten();
    if let Some(first) = units.next() {
        for other in units {
            first.same_unit(other)?;
        }
    }
    let mut put = |key: &str, value: f64| {
        out.detail.insert(format!("{name}.{key}"), value);
    };
    let control_ok = if let (Some(s), Some(l)) = (control_short, control_long) {
        let low = l.low.div(s.high)?;
        let high = l.high.div(s.low)?;
        put("control_z_low", low.display().log2());
        put("control_z_high", high.display().log2());
        compare_log(low, band[0]).is_ge() && compare_log(high, band[1]).is_le()
    } else {
        false
    };
    if !control_ok {
        out.limitations
            .push(format!("{name} needs a complete control inside the band."));
    }
    let Some(s) = short else {
        return Ok((Status::Unresolved, format!("{name} lacks a short clock.")));
    };
    let boundary = s.high.display() * z.display().exp2();
    put("short_upper", s.high.display());
    put("boundary", boundary);
    let unit = if s.unit.0.is_empty() {
        String::new()
    } else {
        format!(" {}", s.unit.label())
    };
    let line = format!(
        "short <= {}, need long > {} × 2^{} ≈ {boundary:.8}{unit}",
        s.high.display(),
        s.high.display(),
        z.display()
    );
    let Some(l) = long else {
        return Ok((
            Status::Unresolved,
            format!("{name} lacks a long clock, {line}."),
        ));
    };
    let history = out.coverage[&g.long] == "above_through";
    let low = l.low.div(s.high)?;
    let z_low = low.display().log2();
    put("z_low", z_low);
    let (below, bounds) = if history {
        (
            false,
            format!(
                "z lower endpoint ≈ {z_low:.6} (open, continuous through {})",
                l.display()
            ),
        )
    } else {
        let high = l.high.div(s.low)?;
        let z_high = high.display().log2();
        put("z_high", z_high);
        (
            compare_log(high, z).is_lt(),
            format!("z ≈ [{z_low:.6}, {z_high:.6}]"),
        )
    };
    let lower = compare_log(low, z);
    let side = if !control_ok {
        Status::Unresolved
    } else if lower.is_gt() || (history && lower.is_eq()) {
        Status::Met
    } else if below {
        Status::Failed
    } else {
        Status::Unresolved
    };
    Ok((side, format!("{name} {bounds}, {line}.")))
}

fn check_exponent(
    groups: &[Group],
    threshold: f64,
    control: [f64; 2],
    values: &Values,
    out: &mut Evaluation,
) -> Check<()> {
    let z = exponent(threshold)?;
    let band = [exponent(control[0])?, exponent(control[1])?];
    if band[0] > band[1] || groups.is_empty() || groups.len() > 16 {
        return Err("Supply 1 to 16 groups and an ordered control interval.".into());
    }
    if out.coverage.len() != 4 * groups.len() {
        return Err("Each clock and control requires a distinct fact ID.".into());
    }
    out.assumptions.push(format!(
        "Each group compares the same octave with z = log2(long/short). Require z > {threshold} and each control wholly in [{}, {}].",
        control[0], control[1]
    ));
    out.assumptions.push("Compare with the unrounded threshold. A first crossing must be strictly later. Certified continuous coverage through that threshold suffices, an isolated sample does not.".into());
    let mut names = BTreeSet::new();
    let mut sides = Vec::new();
    let mut summaries = Vec::new();
    for group in groups {
        if !valid_id(&group.name) || !names.insert(&group.name) {
            return Err("Group names must be valid and distinct.".into());
        }
        let (side, summary) = check_group(group, z, band, values, out)?;
        sides.push(side);
        summaries.push(summary);
    }
    out.status = if sides.iter().all(|&side| side == Status::Met) {
        Status::Met
    } else if sides.iter().all(|&side| side == Status::Failed) {
        Status::Failed
    } else {
        Status::Unresolved
    };
    if out.status == Status::Unresolved {
        summaries.extend(out.limitations.iter().cloned());
        summaries.push(format!("All groups must clear {threshold} together or all fall strictly below it with valid controls. Mixed results stay unresolved."));
    }
    out.summary = format!(
        "Joint test {} for z > {threshold} with controls in [{}, {}]. {}",
        out.status.as_str(),
        control[0],
        control[1],
        summaries.join(" ")
    );
    out.limitations
        .push("Applies only to the supplied octave and certified histories.".into());
    Ok(())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id == id.trim() && !id.chars().any(char::is_control)
}

/// At most floor((1-p)N) values may exceed a threshold if the nearest-rank
/// p-quantile is at or below it. Counter arithmetic stays integral even for
/// the largest u64 windows. Missing partitions must be checked by the caller.
pub fn exceeds_nearest_rank(
    percentile: f64,
    reports: &[(u64, u64)],
) -> Result<Option<bool>, String> {
    let (n, d) = allowed_tail(percentile)?;
    let mut total = 0_u64;
    let mut above = 0_u64;
    for &(count, over) in reports {
        if over > count {
            return Err("Exceedances cannot outnumber completions.".into());
        }
        total = total.checked_add(count).ok_or("Window count overflow.")?;
        above = above
            .checked_add(over)
            .ok_or("Exceedance count overflow.")?;
    }
    if total == 0 {
        return Ok(None);
    }
    Ok(Some(
        u128::from(above) > u128::from(total) * u128::from(n) / u128::from(d),
    ))
}

fn allowed_tail(percentile: f64) -> Check<(u64, u64)> {
    let p = Number::decimal(percentile)?.div(Number::new(100, 1)?)?;
    if p <= Number::ZERO || p > Number::ONE {
        return Err("Use a percentile above 0 and at most 100.".into());
    }
    Ok(((p.d - p.n) as u64, p.d as u64))
}

fn alarm_rule(
    percentile: &str,
    threshold: &str,
    facts: &BTreeMap<String, Input>,
    out: &mut Evaluation,
) -> Check<()> {
    let (Some(p), Some(t)) = (facts.get(percentile), facts.get(threshold)) else {
        out.summary = "Supply the percentile and fixed threshold.".into();
        return Ok(());
    };
    if !matches!(p.unit.as_str(), "%" | "percent" | "percentile") || percentile == threshold {
        return Err("Use separate percentile (%) and threshold inputs.".into());
    }
    if [p, t]
        .iter()
        .any(|v| v.upper.is_some() || !matches!(v.quality.as_str(), "hard_bound" | "exact"))
    {
        out.summary = "An exact alarm needs one fixed percentile and threshold.".into();
        return Ok(());
    }
    let (n, d) = allowed_tail(p.value)?;
    let rule = match n {
        0 => "E > 0".into(),
        1 => format!("E > floor(N / {d})"),
        _ => format!("E > floor({n} × N / {d}) using a widened integer product"),
    };
    out.summary = format!(
        "For each complete, nonempty window sum N completions and E strictly above {} {}. Nearest-rank p{} exceeds that limit exactly when {rule}. These counts do not recover the numerical percentile.",
        t.value, t.unit, p.value
    );
    out.status = Status::Met;
    out.assumptions.push("Each completion occurs once in the same window. Rank is ceil(p × N), with p expressed as a fraction.".into());
    out.limitations.push("Verifies the alarm formula only. Treat empty windows as undefined and missing reports as unknown.".into());
    Ok(())
}

fn evaluate(rule: &Rule, facts: &BTreeMap<String, Input>, out: &mut Evaluation) -> Check<()> {
    let refs = rule.references();
    if refs.len() > 256 || refs.iter().any(|id| !valid_id(id)) {
        return Err("Use at most 256 distinct fact IDs of 1 to 128 trimmed bytes.".into());
    }
    for id in &refs {
        let quality = facts.get(id).map_or("missing", |input| &input.quality);
        out.coverage.insert(id.clone(), quality.into());
    }
    let mut values = Values::new();
    for id in refs {
        let Some(input) = facts.get(&id) else {
            out.limitations.push(format!("Missing fact {id:?}."));
            continue;
        };
        let quality = input.quality.as_str();
        match quality {
            "sample" => {
                out.limitations.push(format!(
                    "A lone sample {id:?} cannot rule out an earlier crossing or establish a bound."
                ));
                continue;
            }
            "exact" | "hard_bound" | "estimate" | "point" => {}
            "first_crossing" | "above_through" if matches!(rule, Rule::Exponent { .. }) => {}
            _ => {
                out.limitations
                    .push(format!("{id:?} lacks applicable certified evidence."));
                continue;
            }
        }
        let q = Quantity::read(input).map_err(|why| format!("{id:?} {why}"))?;
        let number = match input.upper {
            Some(high) => format!("[{}, {high}]", input.value),
            None => input.value.to_string(),
        };
        out.assumptions
            .push(format!("{id:?} = {number} {} ({quality})", input.unit));
        values.insert(id, q);
    }
    match rule {
        Rule::NearestRank {
            percentile,
            threshold,
        } => alarm_rule(percentile, threshold, facts, out),
        Rule::Compare { left, op, right } => {
            out.assumptions.push("A single hard_bound is a fixed contractual number. Interval endpoints are inclusive.".into());
            let preferred = match right {
                Expr::Fact(id) => facts.get(id).map(|f| f.unit.as_str()),
                _ => None,
            };
            compare(left, *op, right, &values, preferred, out)
        }
        Rule::Exponent {
            groups,
            threshold,
            control,
        } => check_exponent(groups, *threshold, *control, &values, out),
    }
}

/// Recompute from scratch. The caller supplies only active, scope-matched
/// facts. Withdrawing a fact means omitting its ID on the next call.
pub fn compute(rule: &Rule, facts: &BTreeMap<String, Input>) -> Evaluation {
    let mut out = Evaluation {
        status: Status::Unresolved,
        summary: String::new(),
        detail: BTreeMap::new(),
        coverage: BTreeMap::new(),
        assumptions: Vec::new(),
        limitations: Vec::new(),
    };
    if let Err(why) = evaluate(rule, facts, &mut out) {
        out.status = Status::Unsupported;
        out.summary = why.clone();
        out.detail.clear();
        out.limitations.push(why);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_alarm_matches_direct_order_statistics_including_uint64_limits() {
        for n in 1_u64..=180 {
            for above in 0..=n {
                let rank = (99 * n).div_ceil(100);
                assert_eq!(
                    exceeds_nearest_rank(99.0, &[(n - above, 0), (above, above)]).unwrap(),
                    Some(rank > n - above)
                );
            }
        }
        let allowed = u64::MAX / 100;
        for above in [allowed, allowed + 1] {
            assert_eq!(
                exceeds_nearest_rank(99.0, &[(u64::MAX, above)]).unwrap(),
                Some(above > allowed)
            );
        }
        assert_eq!(
            exceeds_nearest_rank(99.9, &[(1000, 1)]).unwrap(),
            Some(false)
        );
        assert_eq!(exceeds_nearest_rank(100., &[(1, 1)]).unwrap(), Some(true));
        assert_eq!(exceeds_nearest_rank(95., &[(0, 0)]).unwrap(), None);
        assert!(exceeds_nearest_rank(0., &[(5, 0)]).is_err());
        assert!(exceeds_nearest_rank(99., &[(1, 2)]).is_err());
        assert!(exceeds_nearest_rank(99., &[(u64::MAX, 1), (1, 1)]).is_err());
    }

    #[test]
    fn an_alarm_formula_never_supplies_the_quantile_or_assumes_the_limit() {
        let rule = Rule::NearestRank {
            percentile: "rank".into(),
            threshold: "cut".into(),
        };
        let mut facts = BTreeMap::from([
            ("rank".into(), exact(99., "%")),
            ("cut".into(), input(250., "ms", "hard_bound")),
        ]);
        let result = compute(&rule, &facts);
        assert_eq!(result.status, Status::Met);
        assert!(result.summary.contains("E > floor(N / 100)"));
        assert!(result.summary.contains("strictly above 250 ms"));
        facts.remove("cut");
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("cut".into(), input(250., "ms", "estimate"));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
    }

    fn input(value: f64, unit: &str, quality: &str) -> Input {
        Input {
            value,
            upper: None,
            unit: unit.into(),
            quality: quality.into(),
        }
    }

    fn exact(value: f64, unit: &str) -> Input {
        input(value, unit, "exact")
    }

    fn fact(id: &str) -> Expr {
        Expr::Fact(id.into())
    }

    fn check(left: Expr, op: Op, right: Expr) -> Rule {
        Rule::Compare { left, op, right }
    }

    #[test]
    fn fixed_factors_are_conditional_and_preserve_the_live_inputs() {
        let subtotal = Expr::Sub(Box::new([
            fact("total"),
            Expr::Mul(vec![fact("gap"), Expr::Factor(6)]),
        ]));
        let rule = check(
            Expr::Div(Box::new([subtotal, Expr::Factor(7)])),
            Op::Ge,
            fact("minimum"),
        );
        assert_eq!(rule.references(), ["gap", "minimum", "total"]);
        let mut facts = BTreeMap::from([
            ("total".into(), exact(234.0, "min")),
            ("gap".into(), exact(4.0, "min")),
            ("minimum".into(), input(30.0, "min", "hard_bound")),
        ]);
        let result = compute(&rule, &facts);
        assert_eq!(result.status, Status::Met);
        assert_eq!(result.detail["margin"], 0.);
        assert!(
            result
                .summary
                .starts_with("The calculation assumes fixed dimensionless factors (6, 7)")
        );
        facts.insert("total".into(), exact(220.0, "min"));
        assert_eq!(compute(&rule, &facts).status, Status::Failed);
        facts.insert("gap".into(), input(4.0, "min", "point"));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.remove("gap");
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
    }

    #[test]
    fn integers_cannot_substitute_for_measurements_limits_or_unpriced_terms() {
        let facts = BTreeMap::from([
            ("visit".into(), exact(10.0, "min")),
            ("block".into(), exact(96.0, "min")),
        ]);
        let compare = |left| compute(&check(left, Op::Le, fact("block")), &facts);
        let n = Expr::Factor(10);
        let result = compare(Expr::Mul(vec![n.clone(), fact("visit")]));
        assert_eq!(result.status, Status::Failed);
        assert_eq!(result.detail["gap"], 240.);
        assert!(result.summary.contains("fixed dimensionless factors (10)"));
        for expr in [
            n.clone(),
            Expr::Add(vec![fact("visit"), n.clone()]),
            Expr::Mul(vec![n.clone(), n.clone()]),
            Expr::Mul(vec![Expr::Factor(0), fact("visit")]),
            Expr::Div(Box::new([n.clone(), fact("visit")])),
            Expr::Floor(Box::new(n.clone())),
            Expr::Min(vec![fact("visit"), n]),
        ] {
            assert_eq!(compare(expr).status, Status::Unsupported);
        }
    }

    #[test]
    fn two_shared_captures_and_disjoint_rolling_window() {
        let mut facts = BTreeMap::from([
            ("duration".into(), exact(45.0, "s")),
            ("spacing".into(), exact(120.0, "ms")),
            ("rate".into(), exact(48.0, "kHz")),
            ("stereo".into(), exact(2.0, "1")),
            ("sample".into(), exact(4.0, "bytes")),
            ("stall".into(), exact(90.0, "seconds")),
            ("reserve".into(), exact(2.0, "MiB")),
            ("cap".into(), input(128.0, "MiB", "hard_bound")),
        ]);
        let duration = Expr::Add(vec![
            fact("duration"),
            fact("spacing"),
            Expr::Min(vec![fact("stall"), fact("duration")]),
        ]);
        let media = Expr::Mul(vec![duration, fact("rate"), fact("stereo"), fact("sample")]);
        let rule = check(Expr::Add(vec![media, fact("reserve")]), Op::Le, fact("cap"));
        assert_eq!(rule.references().len(), 8);
        assert_eq!(compute(&rule, &facts).status, Status::Met);
        facts.get_mut("cap").unwrap().value = 32.0;
        let correction = compute(&rule, &facts);
        assert_eq!(correction.status, Status::Failed);
        assert_eq!(correction.detail["left"], 36_703_232.0);
        assert_eq!(correction.detail["right"], 33_554_432.0);
        assert_eq!(correction.detail["gap"], 3_148_800.0);
        assert_eq!(correction.detail["margin"], -3_148_800.0);
        assert!(correction.summary.contains("3148800 bytes"));
        facts.insert("sample".into(), exact(32.0, "bit"));
        assert_eq!(compute(&rule, &facts).detail["gap"], 3_148_800.0);
        facts.get_mut("cap").unwrap().value = 35.0;
        assert_eq!(compute(&rule, &facts).detail["gap"], 3_072.0);
        facts.get_mut("cap").unwrap().value = 32.0;
        facts.get_mut("stall").unwrap().value = 36.8;
        let tight = compute(&rule, &facts);
        assert_eq!(tight.status, Status::Met);
        assert_eq!(tight.detail["margin"], 0.0);
    }

    #[test]
    fn packed_bits_convert_exactly_without_rounding_partial_storage() {
        let mut facts = BTreeMap::from([
            ("width".into(), exact(12.0, "bits")),
            ("cap".into(), exact(3.0, "bytes")),
        ]);
        let packed = check(
            Expr::Add(vec![fact("width"), fact("width")]),
            Op::Eq,
            fact("cap"),
        );
        assert_eq!(compute(&packed, &facts).status, Status::Met);
        let partial = check(fact("width"), Op::Le, fact("cap"));
        let result = compute(&partial, &facts);
        assert_eq!(result.status, Status::Unsupported);
        assert_eq!(result.summary, "Storage comparisons require whole bytes.");
        facts.insert("width".into(), exact(12.25, "bit"));
        let result = compute(&packed, &facts);
        assert_eq!(result.status, Status::Unsupported);
        assert!(result.summary.contains("nonnegative whole numbers"));
    }

    #[test]
    fn city_storage_and_effect_of_one_more_entry() {
        let mut facts = BTreeMap::from([
            ("history".into(), exact(30.0, "days")),
            ("other".into(), exact(80.0, "MiB")),
            ("transfers".into(), exact(2.0, "transfers/s")),
            ("transfer".into(), exact(48.0, "bytes/transfers")),
            ("rejections".into(), exact(3.0, "entries/s")),
            ("entry".into(), exact(32.0, "bytes/entries")),
            ("cap".into(), input(500.0, "MiB", "hard_bound")),
            ("stage".into(), exact(0.0, "MiB")),
            ("extra".into(), exact(8.0, "bytes/entries")),
            ("queue".into(), exact(618_240.0, "entries")),
        ]);
        let each_second = Expr::Add(vec![
            Expr::Mul(vec![fact("transfers"), fact("transfer")]),
            Expr::Mul(vec![fact("rejections"), fact("entry")]),
        ]);
        let total = Expr::Add(vec![
            fact("other"),
            Expr::Mul(vec![fact("history"), each_second]),
        ]);
        let storage = check(total.clone(), Op::Le, fact("cap"));
        let raw = compute(&storage, &facts);
        assert_eq!(raw.detail["left"], 581_550_080.0);
        assert_eq!(raw.status, Status::Failed);
        facts.get_mut("cap").unwrap().value = 555.0;
        assert_eq!(compute(&storage, &facts).detail["margin"], 409_600.0);
        facts.get_mut("cap").unwrap().value = 500.0;
        facts.get_mut("entry").unwrap().value = 24.0;
        let compact = compute(&storage, &facts);
        assert_eq!(compact.detail["left"], 519_342_080.0);
        assert_eq!(compact.detail["margin"], 4_945_920.0);
        let left = Expr::Sub(Box::new([
            fact("cap"),
            Expr::Add(vec![total, fact("stage")]),
        ]));
        let ceiling = Expr::Floor(Box::new(Expr::Div(Box::new([left, fact("extra")]))));
        let queue = check(fact("queue"), Op::Le, ceiling);
        for (stage, max) in [(0.0, 618_240.0), (1.0, 487_168.0)] {
            facts.get_mut("stage").unwrap().value = stage;
            facts.get_mut("queue").unwrap().value = max;
            assert_eq!(compute(&queue, &facts).status, Status::Met);
            assert_eq!(compute(&queue, &facts).detail["right"], max);
            facts.get_mut("queue").unwrap().value += 1.0;
            assert_eq!(compute(&queue, &facts).status, Status::Failed);
        }
    }

    #[test]
    fn decimal_equality_strict_limits_and_interval_uncertainty() {
        let mut facts = BTreeMap::from([
            ("a".into(), exact(0.1, "s")),
            ("b".into(), exact(0.2, "s")),
            ("cap".into(), input(300.0, "ms", "hard_bound")),
        ]);
        let total = Expr::Add(vec![fact("a"), fact("b")]);
        for (op, expected) in [
            (Op::Le, Status::Met),
            (Op::Ge, Status::Met),
            (Op::Eq, Status::Met),
            (Op::Lt, Status::Failed),
            (Op::Gt, Status::Failed),
        ] {
            assert_eq!(
                compute(&check(total.clone(), op, fact("cap")), &facts).status,
                expected
            );
        }
        facts.insert(
            "b".into(),
            Input {
                upper: Some(0.3),
                ..input(0.1, "s", "hard_bound")
            },
        );
        let interval = compute(&check(total, Op::Le, fact("cap")), &facts);
        assert_eq!(interval.status, Status::Unresolved);
        assert_eq!(interval.detail["margin_low"], -0.1);
        assert_eq!(interval.detail["margin_high"], 0.1);
        let max = Expr::Max(vec![fact("a"), fact("b")]);
        assert_eq!(
            compute(&check(max, Op::Le, fact("cap")), &facts).status,
            Status::Met
        );
    }

    #[test]
    fn measurements_can_falsify_but_estimates_do_not_certify() {
        let rule = check(fact("burst"), Op::Le, fact("limit"));
        let mut facts = BTreeMap::from([("limit".into(), input(25.0, "ms", "hard_bound"))]);
        assert_eq!(compute(&rule, &facts).coverage["burst"], "missing");
        for quality in [
            "estimate",
            "point",
            "sample",
            "untrusted",
            "withdrawn",
            "ambiguous",
            "",
        ] {
            facts.insert("burst".into(), input(23.0, "ms", quality));
            assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        }
        facts.insert("burst".into(), input(29.0, "ms", "estimate"));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("burst".into(), input(29.0, "ms", "point"));
        assert_eq!(compute(&rule, &facts).status, Status::Failed);
        facts.get_mut("limit").unwrap().value = 29.0;
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("burst".into(), input(29.0, "ms", "hard_bound"));
        assert_eq!(compute(&rule, &facts).status, Status::Met);
    }

    fn crossing(low: f64, high: f64) -> Input {
        Input {
            upper: Some(high),
            ..input(low, "t", "first_crossing")
        }
    }

    fn study() -> (Rule, BTreeMap<String, Input>) {
        let groups = ["256", "512"].map(|x| Group {
            name: x.into(),
            short: format!("s{x}"),
            long: format!("l{x}"),
            control_short: format!("cs{x}"),
            control_long: format!("cl{x}"),
        });
        let rule = Rule::Exponent {
            groups: groups.into(),
            threshold: 1.8,
            control: [1.4, 1.6],
        };
        let facts = BTreeMap::from([
            ("s256".into(), crossing(39.0, 41.0)),
            ("l256".into(), crossing(150.0, 156.0)),
            ("s512".into(), crossing(39.5, 41.5)),
            ("l512".into(), crossing(149.0, 157.0)),
            ("cs256".into(), crossing(39.0, 41.0)),
            ("cl256".into(), crossing(111.0, 115.0)),
            ("cs512".into(), crossing(39.5, 41.5)),
            ("cl512".into(), crossing(112.0, 116.0)),
        ]);
        (rule, facts)
    }

    #[test]
    fn withdrawing_a_clock_keeps_its_critical_boundary() {
        let (rule, mut facts) = study();
        let prior = compute(&rule, &facts);
        assert_eq!(prior.status, Status::Met);
        assert_eq!(rule.references().len(), 8);
        facts.remove("l512");
        let withdrawn = compute(&rule, &facts);
        assert_eq!(withdrawn.status, Status::Unresolved);
        assert_eq!(withdrawn.detail["512.short_upper"], 41.5);
        assert!((withdrawn.detail["512.boundary"] - 144.511_393_507_156_6).abs() < 1e-11);
        assert!(!withdrawn.detail.contains_key("512.z_low"));
        assert_eq!(withdrawn.coverage["l512"], "missing");
        assert!(!withdrawn.summary.contains("149"));
        assert!(withdrawn.summary.contains("41.5"));
        for (evidence, expected) in [
            (input(125.0, "t", "above_through"), Status::Unresolved),
            (input(145.0, "t", "sample"), Status::Unresolved),
            (input(145.0, "t", "point"), Status::Unresolved),
            (input(144.511, "t", "above_through"), Status::Unresolved),
            (input(144.5113935, "t", "above_through"), Status::Unresolved),
            (input(144.51139351, "t", "above_through"), Status::Met),
            (input(145.0, "t", "above_through"), Status::Met),
            (crossing(144.52, 144.88), Status::Met),
            (crossing(137.0, 137.0), Status::Unresolved),
        ] {
            let quality = evidence.quality.clone();
            facts.insert("l512".into(), evidence);
            let result = compute(&rule, &facts);
            assert_eq!(result.status, expected, "{result:?}");
            if quality == "above_through" {
                assert!(!result.detail.contains_key("512.z_high"));
            }
            if quality == "sample" {
                assert!(!result.detail.contains_key("512.z_low"));
                assert!(result.summary.contains("sample"));
            }
        }
        facts.insert("l256".into(), crossing(129.0, 132.0));
        assert_eq!(compute(&rule, &facts).status, Status::Failed);
    }

    #[test]
    fn controls_are_required_for_both_joint_verdicts() {
        let (rule, mut facts) = study();
        facts.remove("cs256");
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("cs256".into(), crossing(39.0, 41.0));
        facts.insert("cl512".into(), crossing(112.0, 120.0));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("l256".into(), crossing(128.0, 129.0));
        facts.insert("l512".into(), crossing(129.0, 130.0));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("cl512".into(), crossing(112.0, 116.0));
        assert_eq!(compute(&rule, &facts).status, Status::Failed);
        facts.remove("cl512");
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
    }

    #[test]
    fn a_sample_cannot_extend_the_certified_history() {
        let (rule, mut facts) = study();
        facts.insert("l512".into(), input(125.0, "t", "above_through"));
        let certified = compute(&rule, &facts);
        assert_eq!(certified.status, Status::Unresolved);
        assert!((certified.detail["512.z_low"] - 1.590_744_853_315_16).abs() < 1e-12);
        facts.insert("sample512".into(), input(145.0, "t", "sample"));
        assert_eq!(compute(&rule, &facts), certified);
    }

    #[test]
    fn exact_powers_distinguish_nearby_decimals_and_open_endpoints() {
        let (mut rule, mut facts) = study();
        facts.insert("l512".into(), crossing(144.511_393_507_156_58, 145.0));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("l512".into(), crossing(144.511_393_507_156_64, 145.0));
        assert_eq!(compute(&rule, &facts).status, Status::Met);
        if let Rule::Exponent {
            groups,
            threshold,
            control,
        } = &mut rule
        {
            groups.remove(0);
            *threshold = 2.0;
            *control = [1.0, 2.0];
        }
        facts.insert("cs512".into(), crossing(1.0, 1.0));
        facts.insert("cl512".into(), crossing(2.0, 4.0));
        facts.insert("l512".into(), crossing(166.0, 167.0));
        assert_eq!(compute(&rule, &facts).status, Status::Unresolved);
        facts.insert("l512".into(), input(166.0, "t", "above_through"));
        assert_eq!(compute(&rule, &facts).status, Status::Met);
    }

    #[test]
    fn invalid_values_units_and_divisors_fail_closed() {
        let rule = check(fact("amount"), Op::Le, fact("limit"));
        let mut facts = BTreeMap::from([("limit".into(), exact(1.0, "MiB"))]);
        for bad in [
            exact(1.5, "bytes"),
            exact(-1.0, "bytes"),
            exact(1.0, "s"),
            exact(1.0, ""),
            exact(f64::NAN, "bytes"),
            exact(f64::INFINITY, "bytes"),
            exact(9_007_199_254_740_992.0, "bytes"),
            exact(9_007_199_254_740_991.0, "MiB"),
        ] {
            facts.insert("amount".into(), bad);
            assert_eq!(compute(&rule, &facts).status, Status::Unsupported);
        }
        facts.insert(
            "amount".into(),
            Input {
                upper: Some(1.0),
                ..input(-1.0, "1", "hard_bound")
            },
        );
        let ratio = Expr::Div(Box::new([fact("limit"), fact("amount")]));
        assert_eq!(
            compute(&check(ratio, Op::Gt, fact("limit")), &facts).status,
            Status::Unsupported
        );
        let (mut rule, mut facts) = study();
        for bad in [
            crossing(0.0, 1.0),
            crossing(145.0, 144.0),
            crossing(1.0, f64::NAN),
            input(145.0, "kg", "first_crossing"),
            Input {
                upper: Some(146.0),
                ..input(145.0, "t", "above_through")
            },
        ] {
            facts.insert("l512".into(), bad);
            let result = compute(&rule, &facts);
            assert_eq!(result.status, Status::Unsupported);
            assert!(result.detail.is_empty());
        }
        facts.insert("l512".into(), crossing(145.0, 146.0));
        if let Rule::Exponent { groups, .. } = &mut rule {
            groups[0].control_short = "s256".into();
        }
        assert_eq!(compute(&rule, &facts).status, Status::Unsupported);
    }

    #[test]
    fn adding_one_byte_at_the_json_limit_never_rounds_down() {
        let mut facts = BTreeMap::from([
            ("cap".into(), exact(9_007_199_254_740_991.0, "bytes")),
            ("used".into(), exact(9_007_199_254_740_990.0, "bytes")),
            ("extra".into(), exact(1.0, "bytes")),
        ]);
        let rule = check(
            Expr::Add(vec![fact("used"), fact("extra")]),
            Op::Le,
            fact("cap"),
        );
        let tight = compute(&rule, &facts);
        assert_eq!(tight.status, Status::Met);
        assert_eq!(tight.detail["margin"], 0.0);
        facts.get_mut("extra").unwrap().value = 2.0;
        let overflow = compute(&rule, &facts);
        assert_eq!(overflow.status, Status::Unsupported);
        assert!(overflow.detail.is_empty());
    }
}
