//! Bounded, read-only computations on an explicit model. See docs/NUMERICAL.md.
//! The caller bounds the encoded request before decoding it. The kernel limits
//! work, storage and elapsed time independently of the model's author.

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

const MAX_EXPRESSION_BYTES: usize = 1_024;
const MAX_TOKENS: usize = 128;
const MAX_SWEEP: u32 = 1_024;
const MAX_PATTERN: usize = 1_024;
const MAX_COUNT: u32 = 100_000;
const MAX_TRACE: usize = 256;
const MAX_STEPS: u64 = 1_000_000;
const MAX_TIME: Duration = Duration::from_secs(1);
// Queue metrics and JSON numbers consumed by Studio must preserve whole counts.
const MAX_EXACT_INT: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NumericalSpec {
    Sweep {
        start: f64,
        step: f64,
        count: u32,
        expression: String,
    },
    Threshold {
        start: f64,
        step: f64,
        count: u32,
        expression: String,
        target: f64,
        comparison: Comparison,
    },
    Simulation {
        seed: u64,
        trials: u32,
        expression: String,
    },
    /// One arrival pattern repeated without clearing the buffer between cycles.
    Queue {
        arrivals: Vec<u64>,
        service_per_tick: u64,
        capacity: u64,
        repeats: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    AtLeast,
    AtMost,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A successful run contains finite numbers only. Keep the spec alongside the
/// result for replay. No timing data or environment information enters it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericalResult {
    pub kind: String,
    pub steps: u64,
    pub metrics: BTreeMap<String, f64>,
    pub points: Vec<Point>,
}

impl NumericalResult {
    fn new(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            steps: 0,
            metrics: BTreeMap::new(),
            points: Vec::new(),
        }
    }

    fn metric(&mut self, key: &str, value: f64) {
        self.metrics.insert(key.into(), value);
    }
}

struct Budget<'a> {
    cancel: &'a AtomicBool,
    start: Instant,
    limit: Duration,
}

impl Budget<'_> {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("numerical experiment cancelled".into());
        }
        if self.start.elapsed() >= self.limit {
            return Err("numerical experiment exceeded its wall-clock limit".into());
        }
        Ok(())
    }
}

/// Check cancellation before any work and between samples. A stopped or invalid
/// experiment never returns partial evidence.
pub fn run(spec: &NumericalSpec, cancel: &AtomicBool) -> Result<NumericalResult, String> {
    run_with_budget(
        spec,
        &Budget {
            cancel,
            start: Instant::now(),
            limit: MAX_TIME,
        },
    )
}

fn run_with_budget(spec: &NumericalSpec, budget: &Budget<'_>) -> Result<NumericalResult, String> {
    budget.check()?;
    let result = match spec.prepare()? {
        Plan::Samples(samples) => samples.run(budget)?,
        Plan::Queue {
            arrivals,
            service,
            capacity,
            ticks,
        } => queue(arrivals, service, capacity, ticks, budget)?,
    };
    budget.check()?;
    Ok(result)
}

enum Plan<'a> {
    Samples(Samples),
    Queue {
        arrivals: &'a [u64],
        service: u64,
        capacity: u64,
        ticks: u32,
    },
}

struct Samples {
    start: f64,
    step: f64,
    count: u32,
    model: Model,
    operations: Vec<Op>,
}

#[derive(Clone, Copy)]
enum Model {
    Sweep,
    Threshold(f64, Comparison),
    Simulation(u64),
}

impl NumericalSpec {
    /// Validate syntax, grid bounds and worst-case work without running the model.
    /// Runtime checks also cover arithmetic and the resolution of each visited x.
    pub fn validate(&self) -> Result<(), String> {
        self.prepare().map(drop)
    }

    fn prepare(&self) -> Result<Plan<'_>, String> {
        let (start, step, count, expression, model) = match *self {
            Self::Sweep {
                start,
                step,
                count,
                ref expression,
            } => {
                if count > MAX_SWEEP {
                    return Err(format!("a sweep allows at most {MAX_SWEEP} points"));
                }
                (start, step, count, expression, Model::Sweep)
            }
            Self::Threshold {
                start,
                step,
                count,
                ref expression,
                target,
                comparison,
            } => {
                finite(target)?;
                (
                    start,
                    step,
                    count,
                    expression,
                    Model::Threshold(target, comparison),
                )
            }
            Self::Simulation {
                seed,
                trials,
                ref expression,
            } => {
                if seed > MAX_EXACT_INT {
                    return Err(format!("seed must be at most {MAX_EXACT_INT}"));
                }
                (0.0, 1.0, trials, expression, Model::Simulation(seed))
            }
            Self::Queue {
                ref arrivals,
                service_per_tick,
                capacity,
                repeats,
            } => {
                if arrivals.is_empty() || arrivals.len() > MAX_PATTERN {
                    return Err(format!("arrivals must contain 1 to {MAX_PATTERN} ticks"));
                }
                let ticks = (arrivals.len() as u32)
                    .checked_mul(repeats)
                    .filter(|n| (1..=MAX_COUNT).contains(n))
                    .ok_or_else(|| format!("queue must span 1 to {MAX_COUNT} ticks"))?;
                // Every intermediate queue count is bounded by total input.
                let total = arrivals
                    .iter()
                    .copied()
                    .try_fold(0_u64, u64::checked_add)
                    .and_then(|n| n.checked_mul(u64::from(repeats)));
                if total.is_none_or(|n| n > MAX_EXACT_INT)
                    || service_per_tick > MAX_EXACT_INT
                    || capacity > MAX_EXACT_INT
                {
                    return Err(format!(
                        "total arrivals, service and capacity must each be at most {MAX_EXACT_INT}"
                    ));
                }
                return Ok(Plan::Queue {
                    arrivals,
                    service: service_per_tick,
                    capacity,
                    ticks,
                });
            }
        };

        if !(1..=MAX_COUNT).contains(&count) {
            return Err(format!("count or trials must be 1 to {MAX_COUNT}"));
        }
        if !start.is_finite()
            || !step.is_finite()
            || step <= 0.0
            || !grid_x(start, step, count - 1).is_finite()
            || (count > 1 && start + step <= start)
        {
            return Err("grid requires finite endpoints and a positive, resolvable step".into());
        }
        let operations = compile(expression, matches!(model, Model::Simulation(_)))?;
        // One step for each sample plus each token it executes. No jumps or loops.
        let steps = u64::from(count) * (operations.len() as u64 + 1);
        if steps > MAX_STEPS {
            return Err(format!("numerical experiment exceeds {MAX_STEPS} steps"));
        }
        Ok(Plan::Samples(Samples {
            start,
            step,
            count,
            model,
            operations,
        }))
    }
}

fn grid_x(start: f64, step: f64, index: u32) -> f64 {
    start + step * f64::from(index)
}

fn finite(value: f64) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("non-finite numerical value or arithmetic overflow".into())
    }
}

// Only these host-defined operations can execute. The arity check establishes
// 0 <= stack depth <= MAX_TOKENS throughout evaluation, with one final value.
enum Op {
    Number(f64),
    X,
    Random,
    Unary(fn(f64) -> f64),
    Binary(fn(f64, f64) -> f64),
}

fn compile(expression: &str, simulation: bool) -> Result<Vec<Op>, String> {
    if expression.len() > MAX_EXPRESSION_BYTES {
        return Err(format!("expression exceeds {MAX_EXPRESSION_BYTES} bytes"));
    }
    let mut operations = Vec::new();
    let mut depth = 0_usize;
    for token in expression.split_ascii_whitespace() {
        if operations.len() == MAX_TOKENS {
            return Err(format!("expression exceeds {MAX_TOKENS} tokens"));
        }
        let op = match token {
            "x" => Op::X,
            "rand" if simulation => Op::Random,
            "rand" => return Err("rand requires a seeded simulation".into()),
            "abs" => Op::Unary(f64::abs),
            "floor" => Op::Unary(f64::floor),
            "ceil" => Op::Unary(f64::ceil),
            "+" => Op::Binary(|a, b| a + b),
            "-" => Op::Binary(|a, b| a - b),
            "*" => Op::Binary(|a, b| a * b),
            "/" => Op::Binary(|a, b| a / b),
            "min" => Op::Binary(f64::min),
            "max" => Op::Binary(f64::max),
            "<" => Op::Binary(|a, b| f64::from(u8::from(a < b))),
            "<=" => Op::Binary(|a, b| f64::from(u8::from(a <= b))),
            ">" => Op::Binary(|a, b| f64::from(u8::from(a > b))),
            ">=" => Op::Binary(|a, b| f64::from(u8::from(a >= b))),
            _ => {
                let number = token.parse::<f64>().map_err(|_| {
                    format!(
                        "unknown expression token at position {}",
                        operations.len() + 1
                    )
                })?;
                Op::Number(finite(number)?)
            }
        };
        let arity = match op {
            Op::Unary(_) => 1,
            Op::Binary(_) => 2,
            _ => 0,
        };
        depth = depth
            .checked_sub(arity)
            .ok_or("missing expression operand")?
            + 1;
        operations.push(op);
    }
    if depth != 1 {
        return Err("expression must produce exactly one number".into());
    }
    Ok(operations)
}

// SplitMix64, with the most significant 53 bits mapped into [0, 1). Only the
// generator's prescribed modular arithmetic wraps. Each run owns its state.
struct Random(u64);

impl Random {
    fn draw(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

fn evaluate(operations: &[Op], x: f64, random: &mut Random) -> Result<f64, String> {
    let mut stack = [0.0; MAX_TOKENS];
    let mut depth = 0_usize;
    for op in operations {
        let value = match *op {
            Op::Number(n) => n,
            Op::X => x,
            Op::Random => random.draw(),
            Op::Unary(f) => {
                depth -= 1;
                f(stack[depth])
            }
            Op::Binary(f) => {
                depth -= 2;
                f(stack[depth], stack[depth + 1])
            }
        };
        stack[depth] = finite(value)?;
        depth += 1;
    }
    Ok(stack[0])
}

impl Samples {
    fn run(self, budget: &Budget<'_>) -> Result<NumericalResult, String> {
        let (kind, seed) = match self.model {
            Model::Sweep => ("sweep", 0),
            Model::Threshold(..) => ("threshold", 0),
            Model::Simulation(seed) => ("simulation", seed),
        };
        let mut result = NumericalResult::new(kind);
        let mut random = Random(seed);
        let mut previous: Option<Point> = None;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut sum: f64 = 0.0;
        let mut correction = 0.0;
        for index in 0..self.count {
            budget.check()?;
            let x = finite(grid_x(self.start, self.step, index))?;
            if previous.is_some_and(|p| x <= p.x) {
                return Err("grid step too small to resolve consecutive points".into());
            }
            let y = evaluate(&self.operations, x, &mut random)
                .map_err(|e| format!("{e} at x = {x}"))?;
            let point = Point { x, y };
            result.steps += self.operations.len() as u64 + 1;
            if let Model::Threshold(target, comparison) = self.model {
                let passes = match comparison {
                    Comparison::AtLeast => y >= target,
                    Comparison::AtMost => y <= target,
                };
                if passes || index + 1 == self.count {
                    result.metric("found", f64::from(u8::from(passes)));
                    result.metric("evaluated", f64::from(index + 1));
                    if let Some(failing) = if passes { previous } else { Some(point) } {
                        result.metric("failing_x", failing.x);
                        result.metric("failing_y", failing.y);
                        result.points.push(failing);
                    }
                    if passes {
                        result.metric("first_x", x);
                        result.metric("first_y", y);
                        result.points.push(point);
                    }
                    return Ok(result);
                }
            } else {
                if matches!(self.model, Model::Sweep) || result.points.len() < MAX_TRACE {
                    result.points.push(point);
                }
                min = min.min(y);
                max = max.max(y);
                // Neumaier compensated sum retains small terms across cancellation.
                let next = finite(sum + y)?;
                let lost = if sum.abs() >= y.abs() {
                    (sum - next) + y
                } else {
                    (y - next) + sum
                };
                correction = finite(correction + lost)?;
                sum = next;
            }
            previous = Some(point);
        }
        result.metric("count", f64::from(self.count));
        result.metric("min", min);
        result.metric("max", max);
        result.metric("mean", finite(sum + correction)? / f64::from(self.count));
        Ok(result)
    }
}

fn queue(
    arrivals: &[u64],
    service: u64,
    capacity: u64,
    ticks: u32,
    budget: &Budget<'_>,
) -> Result<NumericalResult, String> {
    let mut result = NumericalResult::new("queue");
    let (mut backlog, mut required) = (0_u64, 0_u64);
    let (mut peak_backlog, mut peak_required, mut peak_tick) = (0, 0, 1);
    let (mut input, mut served, mut dropped) = (0, 0, 0);
    let (mut first_overflow, mut first_drained) = (None, None);
    for tick in 1..=ticks {
        budget.check()?;
        let incoming = arrivals[(tick - 1) as usize % arrivals.len()];
        input += incoming;
        // Arrivals can be served this tick. Only the waiting remainder occupies
        // the buffer. Lost items never reappear in the finite-capacity run.
        let available = backlog + incoming;
        let completed = available.min(service);
        served += completed;
        let waiting = available - completed;
        if waiting > capacity {
            first_overflow.get_or_insert(tick);
            dropped += waiting - capacity;
        }
        backlog = waiting.min(capacity);
        peak_backlog = peak_backlog.max(backlog);
        // Keep a separate lossless trajectory. An overflowing buffer may appear
        // to drain earlier than the buffer needed to deliver every item.
        let before = required;
        required = (required + incoming).saturating_sub(service);
        if required > peak_required {
            peak_required = required;
            peak_tick = tick;
        }
        if before > 0 && required == 0 {
            first_drained.get_or_insert(tick);
        }
        if result.points.len() < MAX_TRACE {
            result.points.push(Point {
                x: f64::from(tick),
                y: backlog as f64,
            });
        }
    }
    result.steps = u64::from(ticks);
    result.metric("arrivals", input as f64);
    result.metric("served", served as f64);
    result.metric("dropped", dropped as f64);
    result.metric("peak_backlog", peak_backlog as f64);
    result.metric("peak_required", peak_required as f64);
    result.metric("peak_tick", f64::from(peak_tick));
    result.metric("final_backlog", backlog as f64);
    result.metric("final_required", required as f64);
    if let Some(tick) = first_overflow {
        result.metric("first_overflow_tick", f64::from(tick));
    }
    if let Some(tick) = first_drained {
        result.metric("first_drained_tick", f64::from(tick));
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
