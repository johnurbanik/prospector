use super::*;

fn check(spec: &NumericalSpec) -> NumericalResult {
    spec.validate().unwrap();
    let result = run(spec, &AtomicBool::new(false)).unwrap();
    assert!(result.metrics.values().all(|v| v.is_finite()));
    assert!(
        result
            .points
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite())
    );
    result
}

fn sweep(start: f64, step: f64, count: u32, expression: &str) -> NumericalSpec {
    NumericalSpec::Sweep {
        start,
        step,
        count,
        expression: expression.into(),
    }
}

fn simulation(seed: u64, trials: u32, expression: &str) -> NumericalSpec {
    NumericalSpec::Simulation {
        seed,
        trials,
        expression: expression.into(),
    }
}

fn burst(arrivals: Vec<u64>, service_per_tick: u64, capacity: u64, repeats: u32) -> NumericalSpec {
    NumericalSpec::Queue {
        arrivals,
        service_per_tick,
        capacity,
        repeats,
    }
}

#[test]
fn sweep_keeps_grid_points_and_measures_a_saturated_resource() {
    let result = check(&sweep(1.0, 1.0, 4, "x 2 * 12 + 19 min"));
    assert_eq!(result.kind, "sweep");
    assert_eq!(result.steps, 32);
    assert_eq!(
        result.points,
        [
            Point { x: 1.0, y: 14.0 },
            Point { x: 2.0, y: 16.0 },
            Point { x: 3.0, y: 18.0 },
            Point { x: 4.0, y: 19.0 },
        ]
    );
    assert_eq!(result.metrics["min"], 14.0);
    assert_eq!(result.metrics["max"], 19.0);
    assert_eq!(result.metrics["mean"], 16.75);
}

#[test]
fn threshold_finds_a_narrow_pass_without_monotonicity() {
    let spec = NumericalSpec::Threshold {
        start: 0.0,
        step: 1.0,
        count: 30,
        expression: "x 3 - abs".into(),
        target: 0.0,
        comparison: Comparison::AtMost,
    };
    let result = check(&spec);
    assert_eq!(result.steps, 20);
    assert_eq!(result.metrics["found"], 1.0);
    assert_eq!(result.metrics["evaluated"], 4.0);
    assert_eq!(result.metrics["first_x"], 3.0);
    assert_eq!(result.metrics["failing_x"], 2.0);
    assert_eq!(
        result.points,
        [Point { x: 2.0, y: 1.0 }, Point { x: 3.0, y: 0.0 }]
    );
}

#[test]
fn threshold_reports_only_observed_boundaries() {
    let search = |target| NumericalSpec::Threshold {
        start: 1.0,
        step: 1.0,
        count: 4,
        expression: "x 50 *".into(),
        target,
        comparison: Comparison::AtLeast,
    };
    let early = check(&search(50.0));
    assert_eq!(early.metrics["first_x"], 1.0);
    assert!(!early.metrics.contains_key("failing_x"));
    let last = check(&search(180.0));
    assert_eq!(last.metrics["failing_y"], 150.0);
    assert_eq!(last.metrics["first_y"], 200.0);
    let miss = check(&search(201.0));
    assert_eq!(miss.metrics["found"], 0.0);
    assert!(!miss.metrics.contains_key("first_x"));
    assert_eq!(miss.points, [Point { x: 4.0, y: 200.0 }]);
    assert!(search(f64::INFINITY).validate().is_err());
}

#[test]
fn simulation_replays_independent_draws_and_aggregates_the_whole_run() {
    let spec = simulation(42, 10_000, "rand rand + 1.5 >");
    let a = check(&spec);
    assert_eq!(a, check(&spec));
    assert_eq!(a.metrics["count"], 10_000.0);
    assert_eq!(a.steps, 60_000);
    assert_eq!(a.points.len(), MAX_TRACE);
    assert_eq!(a.metrics["mean"], 1_272.0 / 10_000.0);
    let draws = check(&simulation(42, 2, "rand"));
    assert_eq!(draws.points[0].y, 0.7415648787718233);
    assert_eq!(draws.points[1].y, 0.1599103928769201);
    assert_ne!(draws, check(&simulation(43, 2, "rand")));
}

#[test]
fn microscope_codec_preserves_all_frames_or_exposes_accumulating_shortfall() {
    let mut arrivals = vec![420; 8];
    arrivals.resize(60, 120);
    let fast = check(&burst(arrivals.clone(), 180, 2_048, 3));
    assert_eq!(fast.metrics["peak_required"], 1_920.0);
    assert_eq!(fast.metrics["peak_tick"], 8.0);
    assert_eq!(fast.metrics["first_drained_tick"], 40.0);
    assert_eq!(fast.metrics["dropped"], 0.0);
    assert_eq!(fast.metrics["served"], 28_800.0);
    assert!(!fast.metrics.contains_key("first_overflow_tick"));
    for cycle in fast.points.as_chunks::<60>().0 {
        assert_eq!(cycle[7].y, 1_920.0);
        assert_eq!(cycle[38].y, 60.0);
        assert!(cycle[39..].iter().all(|p| p.y == 0.0));
    }

    let one = check(&burst(arrivals.clone(), 150, 2_048, 1));
    assert_eq!(one.metrics["peak_required"], 2_160.0);
    assert_eq!(one.metrics["final_required"], 600.0);
    let slow = check(&burst(arrivals, 150, 2_048, 3));
    assert_eq!(slow.metrics["first_overflow_tick"], 8.0);
    assert_eq!(slow.metrics["peak_required"], 3_360.0);
    assert_eq!(slow.metrics["peak_tick"], 128.0);
    assert_eq!(slow.metrics["peak_backlog"], 2_048.0);
    assert_eq!(slow.metrics["final_required"], 1_800.0);
    assert_eq!(slow.metrics["final_backlog"], 488.0);
    assert_eq!(slow.metrics["dropped"], 1_312.0);
    assert_eq!(slow.metrics["served"], 27_000.0);
    assert!(!slow.metrics.contains_key("first_drained_tick"));
}

#[test]
fn queue_conserves_arrivals_including_no_buffer_or_no_service() {
    for capacity in 0..=5 {
        for service in 0..=5 {
            let result = check(&burst(vec![0, 4, 1, 0, 8], service, capacity, 100));
            let m = result.metrics;
            assert_eq!(result.steps, 500);
            assert_eq!(result.points.len(), MAX_TRACE);
            assert_eq!(m["arrivals"], 1_300.0);
            assert_eq!(
                m["served"] + m["dropped"] + m["final_backlog"],
                m["arrivals"]
            );
            assert_eq!(m["dropped"] > 0.0, m["peak_required"] > capacity as f64);
            assert!(m["peak_backlog"] <= capacity as f64);
        }
    }
}

#[test]
fn validation_rejects_invalid_grid_or_resource_bounds_before_evaluation() {
    for spec in [
        sweep(f64::NAN, 1.0, 1, "x"),
        sweep(0.0, -1.0, 3, "x"),
        sweep(0.0, 0.0, 3, "x"),
        sweep(f64::MAX, f64::MAX, 2, "x"),
        sweep(1e30, 1.0, 2, "x"),
        sweep(0.0, 1.0, 0, "x"),
        sweep(0.0, 1.0, MAX_SWEEP + 1, "x"),
        simulation(42, 0, "rand"),
        simulation(42, MAX_COUNT + 1, "rand"),
        simulation(MAX_EXACT_INT + 1, 1, "rand"),
        simulation(42, MAX_COUNT, "rand 1 + 2 * 3 * 4 * 5 *"),
        burst(vec![], 1, 1, 1),
        burst(vec![1; MAX_PATTERN + 1], 1, 1, 1),
        burst(vec![1], 1, 1, 0),
        burst(vec![1, 2], 1, 1, u32::MAX),
        burst(vec![1, 2], 1, 1, MAX_COUNT),
        burst(vec![1, u64::MAX], 1, 1, 1),
        burst(vec![u64::MAX], 1, 1, 2),
        burst(vec![MAX_EXACT_INT], 1, 1, 2),
        burst(vec![1], u64::MAX, 1, 1),
        burst(vec![1], 1, u64::MAX, 1),
    ] {
        assert!(spec.validate().is_err(), "{spec:?}");
        assert!(run(&spec, &AtomicBool::new(false)).is_err(), "{spec:?}");
    }
}

#[test]
fn expressions_have_bounded_syntax_and_cannot_invoke_programs() {
    for expression in [
        "",
        "1 2",
        "+",
        "x -",
        "x abs /",
        "NaN",
        "-inf",
        "1e999",
        "rand",
        "x; exit",
        "read(file)",
    ] {
        assert!(
            sweep(1.0, 1.0, 1, expression).validate().is_err(),
            "{expression}"
        );
    }
    let many = format!("x {}", "abs ".repeat(MAX_TOKENS));
    let long = format!("x{}", " ".repeat(MAX_EXPRESSION_BYTES));
    for expression in [many, long] {
        assert!(simulation(1, 1, &expression).validate().is_err());
    }
}

#[test]
fn arithmetic_failure_never_yields_partial_or_masked_results() {
    for spec in [
        sweep(0.0, 1.0, 3, "1 x 1 - / 2 min"),
        sweep(1.0, 1.0, 3, "1e308 x *"),
        sweep(1.0, 1.0, 2, "1e308"),
        sweep(9_007_199_254_740_991.0, 1.0, 3, "x"),
    ] {
        assert!(run(&spec, &AtomicBool::new(false)).is_err());
    }
}

#[test]
fn cancelled_or_expired_experiments_never_publish_results() {
    let spec = simulation(0, 10, "rand");
    let cancel = AtomicBool::new(true);
    assert!(run(&spec, &cancel).unwrap_err().contains("cancelled"));
    cancel.store(false, Ordering::Relaxed);
    let expired = Budget {
        cancel: &cancel,
        start: Instant::now(),
        limit: Duration::ZERO,
    };
    assert!(
        run_with_budget(&spec, &expired)
            .unwrap_err()
            .contains("wall-clock")
    );
    assert!(run(&spec, &cancel).is_ok());
}

#[test]
fn tagged_spec_and_result_round_trip_and_reject_extra_fields() {
    let input = "kind = 'simulation'\nseed = 0\ntrials = 5\nexpression = 'x'";
    let spec = toml::from_str::<NumericalSpec>(input).unwrap();
    assert_eq!(spec, simulation(0, 5, "x"));
    let result = check(&spec);
    assert_eq!(result.metrics["mean"], 2.0);
    let saved = toml::to_string(&result).unwrap();
    assert_eq!(toml::from_str::<NumericalResult>(&saved).unwrap(), result);
    assert!(toml::from_str::<NumericalSpec>(&format!("{input}\ncommand = 'echo'")).is_err());
}
