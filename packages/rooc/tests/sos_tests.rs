use rooc::{
    Comparison, LinearModel, LinearSosConstraint, OptimizationType, SolverError, SosKind,
    VariableType, lower_sos, sos_member_bounds, to_standard_form, validate_sos,
};
use std::borrow::Cow;

const UNBOUNDED: VariableType = VariableType::Real(f64::NEG_INFINITY, f64::INFINITY);

/// max x + y + z with x + y + z <= 5 and every variable in [0, 4]: the optimum
/// is 5 without sets.
fn continuous_model() -> LinearModel {
    let mut model = LinearModel::new();
    model.add_variable("x", VariableType::NonNegativeReal(0.0, 4.0));
    model.add_variable("y", VariableType::NonNegativeReal(0.0, 4.0));
    model.add_variable("z", VariableType::NonNegativeReal(0.0, 4.0));
    model.set_objective(vec![1.0, 1.0, 1.0], OptimizationType::Max);
    model.add_named_constraint(vec![1.0, 1.0, 1.0], Comparison::LessOrEqual, 5.0, "total");
    model
}

/// With at most one nonzero variable, the optimum of [`continuous_model`]
/// drops to 4.
fn with_set(mut model: LinearModel) -> LinearModel {
    model.add_named_sos(SosKind::Sos1, [(0, 1.0), (1, 2.0), (2, 3.0)], "pick");
    model
}

/// A model whose only set is malformed, it must be reported as such rather
/// than as unsupported.
fn with_malformed_set(mut model: LinearModel) -> LinearModel {
    model.add_sos2([(0, 1.0), (1, 1.0), (2, 2.0)]);
    model
}

/// microlp's piecewise-linear example: `f` goes through (0, 0), (1, 3),
/// (2, 1) and (3, 4), as a convex combination of the breakpoints with the
/// weights `l_0..l_3`. Minimizing `f` at `x = 1.5` gives 2 when the weights
/// form a type 2 set, while the plain LP mixes (0, 0) and (2, 1) into 0.75.
fn piecewise_linear(with_set: bool) -> LinearModel {
    let breakpoints = [0.0, 1.0, 2.0, 3.0];
    let values = [0.0, 3.0, 1.0, 4.0];
    let mut model = LinearModel::new();
    model.add_variable("x", UNBOUNDED);
    model.add_variable("f", UNBOUNDED);
    for i in 0..4 {
        model.add_variable(&format!("l_{i}"), VariableType::NonNegativeReal(0.0, 1.0));
    }
    model.set_objective(vec![0.0, 1.0], OptimizationType::Min);
    model.add_named_constraint(
        vec![0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
        Comparison::Equal,
        1.0,
        "convexity",
    );
    let mut x = vec![-1.0, 0.0];
    x.extend(breakpoints);
    model.add_named_constraint(x, Comparison::Equal, 0.0, "x_curve");
    let mut f = vec![0.0, -1.0];
    f.extend(values);
    model.add_named_constraint(f, Comparison::Equal, 0.0, "f_curve");
    model.add_named_constraint(vec![1.0], Comparison::Equal, 1.5, "at");
    if with_set {
        model.add_named_sos(
            SosKind::Sos2,
            (0..4).map(|i| (i + 2, breakpoints[i])),
            "curve",
        );
    }
    model
}

fn assert_unsupported<T: std::fmt::Debug>(result: Result<T, SolverError>) {
    match result {
        Err(SolverError::UnsupportedSpecialOrderedSets { solver }) => assert!(!solver.is_empty()),
        other => panic!("expected the sets to be rejected, got {:?}", other),
    }
}

fn assert_invalid<T: std::fmt::Debug>(result: Result<T, SolverError>) {
    match result {
        Err(SolverError::InvalidSpecialOrderedSet { set, reason }) => {
            assert_eq!(set, "#1");
            assert!(reason.contains("x and y"), "{reason}");
        }
        other => panic!("expected an invalid set, got {:?}", other),
    }
}

#[test]
fn sets_are_validated_in_order() {
    let mut model = continuous_model();
    model.add_named_sos(SosKind::Sos1, [(0, 1.0), (1, 1.0)], "fine");
    model.add_named_sos(SosKind::Sos2, [(0, 1.0), (7, 2.0)], "far");
    model.add_named_sos(SosKind::Sos1, [(0, 1.0), (0, 2.0)], "twice");
    match validate_sos(&model) {
        Err(SolverError::InvalidSpecialOrderedSet { set, reason }) => {
            assert_eq!(set, "far");
            assert!(reason.contains("index 7"), "{reason}");
        }
        other => panic!("expected the second set to be invalid, got {:?}", other),
    }
    assert!(validate_sos(&continuous_model()).is_ok());
}

#[test]
fn set_errors_explain_themselves() {
    let unsupported = SolverError::UnsupportedSpecialOrderedSets {
        solver: "Clarabel".to_string(),
    };
    assert!(
        unsupported
            .to_string()
            .starts_with("Clarabel does not support special ordered sets")
    );

    let invalid = SolverError::InvalidSpecialOrderedSet {
        set: "pick".to_string(),
        reason: "the variable x appears more than once".to_string(),
    };
    assert_eq!(
        invalid.to_string(),
        "The special ordered set pick is invalid: the variable x appears more than once"
    );

    let unbounded = SolverError::UnboundedSosMember {
        set: "#2".to_string(),
        variables: vec!["x".to_string(), "y".to_string()],
    };
    let message = unbounded.to_string();
    assert!(message.contains("#2"), "{message}");
    assert!(message.contains("x, y are unbounded"), "{message}");
    assert!(message.contains("finite bounds"), "{message}");
}

#[test]
fn sets_are_printed_with_the_model() {
    let mut model = with_set(continuous_model());
    model.add_sos_constraint(
        LinearSosConstraint::new(SosKind::Sos2, [(0, 0.0), (1, 2.5), (2, 4.0)]).with_name("curve"),
    );
    let printed = model.to_string();
    assert!(
        printed.contains("\n    pick: sos1 { x, y, z }\n"),
        "{printed}"
    );
    assert!(
        printed.contains("\n    curve: sos2 { 0 * x, 2.5 * y, 4 * z }\n"),
        "{printed}"
    );
    let lp = model.to_lp_format();
    assert!(
        lp.ends_with("SOS\n pick: S1:: x:1 y:2 z:3\n curve: S2:: x:0 y:2.5 z:4\nEnd\n"),
        "{lp}"
    );
}

#[test]
fn standard_form_rejects_sets() {
    assert!(to_standard_form(continuous_model()).is_ok());
    assert_unsupported(to_standard_form(with_set(continuous_model())));
    assert_invalid(to_standard_form(with_malformed_set(continuous_model())));
    assert_unsupported(with_set(continuous_model()).into_standard_form());
}

#[test]
fn the_simplex_solvers_reject_sets() {
    use rooc::{solve_real_lp_problem_micro_lp, solve_real_lp_problem_slow_simplex};

    let solution = solve_real_lp_problem_slow_simplex(&continuous_model(), 1000)
        .unwrap()
        .into_solution()
        .unwrap();
    assert!((solution.value() - 5.0).abs() < 1e-9);
    assert_unsupported(solve_real_lp_problem_slow_simplex(
        &with_set(continuous_model()),
        1000,
    ));
    assert_invalid(solve_real_lp_problem_slow_simplex(
        &with_malformed_set(continuous_model()),
        1000,
    ));

    let solution = solve_real_lp_problem_micro_lp(&continuous_model())
        .unwrap()
        .into_solution()
        .unwrap();
    assert!((solution.value() - 5.0).abs() < 1e-9);
    assert_unsupported(solve_real_lp_problem_micro_lp(
        &with_set(continuous_model()),
    ));
    assert_invalid(solve_real_lp_problem_micro_lp(&with_malformed_set(
        continuous_model(),
    )));
}

mod member_bounds {
    use super::*;

    /// x and y in [0, 10], with the row x <= 3.
    fn declared_model() -> LinearModel {
        let mut model = LinearModel::new();
        model.add_variable("x", VariableType::Real(0.0, 10.0));
        model.add_variable("y", VariableType::NonNegativeReal(0.0, 10.0));
        model.add_constraint(vec![1.0], Comparison::LessOrEqual, 3.0);
        model.add_named_sos(SosKind::Sos1, [(0, 1.0), (1, 2.0)], "pair");
        model
    }

    fn assert_unbounded(model: &LinearModel, expected_set: &str, expected: &[&str]) {
        match sos_member_bounds(model) {
            Err(SolverError::UnboundedSosMember { set, variables }) => {
                assert_eq!(set, expected_set);
                assert_eq!(variables, expected);
            }
            other => panic!("expected an unbounded member, got {:?}", other),
        }
    }

    #[test]
    fn declared_bounds_skip_propagation() {
        let bounds = sos_member_bounds(&declared_model()).unwrap();
        assert_eq!(bounds.keys().copied().collect::<Vec<_>>(), [0, 1]);
        let x = bounds[&0];
        // the row x <= 3 is not looked at
        assert_eq!((x.declaration.lower, x.declaration.upper), (0.0, 10.0));
        assert_eq!(x.declaration, x.big_m);
    }

    #[test]
    fn an_infinite_side_is_filled_and_declared_sides_are_kept() {
        let mut model = declared_model();
        model.add_variable("w", VariableType::non_negative_real());
        // w <= 4
        model.add_constraint(vec![0.0, 0.0, 1.0], Comparison::LessOrEqual, 4.0);
        model.add_sos1([(0, 1.0), (2, 2.0)]);
        let bounds = sos_member_bounds(&model).unwrap();

        // propagation ran: the declared side of x is kept for the declaration,
        // and only the big-M bound is tightened, slightly widened
        let x = bounds[&0];
        assert_eq!((x.declaration.lower, x.declaration.upper), (0.0, 10.0));
        assert_eq!(x.big_m.lower, 0.0);
        assert!(x.big_m.upper >= 3.0 && x.big_m.upper < 3.0 + 1e-5, "{x:?}");

        let w = bounds[&2];
        assert_eq!(w.declaration.lower, 0.0);
        assert!(w.declaration.upper >= 4.0 && w.declaration.upper < 4.0 + 1e-5);
        assert_eq!(w.declaration, w.big_m);
    }

    #[test]
    fn a_filled_side_never_excludes_zero() {
        let mut model = LinearModel::new();
        model.add_variable("v", UNBOUNDED);
        model.add_variable("n", UNBOUNDED);
        // 2 <= v <= 5 and -4 <= n <= -1
        model.add_constraint(vec![1.0], Comparison::GreaterOrEqual, 2.0);
        model.add_constraint(vec![1.0], Comparison::LessOrEqual, 5.0);
        model.add_constraint(vec![0.0, 1.0], Comparison::GreaterOrEqual, -4.0);
        model.add_constraint(vec![0.0, 1.0], Comparison::LessOrEqual, -1.0);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        let bounds = sos_member_bounds(&model).unwrap();

        let v = bounds[&0];
        assert_eq!(v.declaration.lower, 0.0);
        assert!(v.declaration.upper >= 5.0 && v.declaration.upper < 5.0 + 1e-5);
        assert!(v.big_m.lower <= 2.0 && v.big_m.lower > 2.0 - 1e-5, "{v:?}");
        assert_eq!(v.big_m.upper, v.declaration.upper);

        let n = bounds[&1];
        assert_eq!(n.declaration.upper, 0.0);
        assert!(n.declaration.lower <= -4.0 && n.declaration.lower > -4.0 - 1e-5);
        assert!(
            n.big_m.upper >= -1.0 && n.big_m.upper < -1.0 + 1e-5,
            "{n:?}"
        );
    }

    #[test]
    fn zero_is_never_widened() {
        let mut model = LinearModel::new();
        model.add_variable("v", UNBOUNDED);
        model.add_variable("y", VariableType::Boolean);
        // 0 <= v <= 0
        model.add_constraint(vec![1.0], Comparison::GreaterOrEqual, 0.0);
        model.add_constraint(vec![1.0], Comparison::LessOrEqual, 0.0);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        let v = sos_member_bounds(&model).unwrap()[&0];
        assert_eq!((v.declaration.lower, v.declaration.upper), (0.0, 0.0));
        assert_eq!(v.declaration, v.big_m);
    }

    #[test]
    fn two_to_the_52_counts_as_infinite() {
        let limit = 2f64.powi(52);
        let mut model = LinearModel::new();
        model.add_variable("x", VariableType::Real(0.0, limit));
        model.add_variable("y", VariableType::Real(-(limit - 1.0), limit - 1.0));
        model.add_named_sos(SosKind::Sos1, [(0, 1.0), (1, 2.0)], "huge");
        assert_unbounded(&model, "huge", &["x"]);

        // just below the limit, a declared bound is used as it is
        model.add_constraint(vec![1.0], Comparison::LessOrEqual, 7.0);
        let bounds = sos_member_bounds(&model).unwrap();
        assert_eq!(bounds[&1].declaration.upper, limit - 1.0);
        assert_eq!(bounds[&1].big_m.lower, -(limit - 1.0));
        // and a bound at the limit is filled from the rows
        assert!(bounds[&0].declaration.upper < 7.0 + 1e-5);
    }

    #[test]
    fn unbounded_members_are_named_with_their_set() {
        let mut model = declared_model();
        model.add_variable("a", VariableType::non_negative_real());
        model.add_variable("b", UNBOUNDED);
        // a set too small to constrain anything needs no bounds
        model.add_sos1([(2, 1.0)]);
        // b is bounded above only, a not at all
        model.add_constraint(vec![0.0, 0.0, 0.0, 1.0], Comparison::LessOrEqual, 1.0);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        model.add_named_sos(SosKind::Sos2, [(3, 1.0), (0, 2.0), (2, 3.0)], "curve");
        assert_unbounded(&model, "curve", &["b", "a"]);

        let mut unnamed = declared_model();
        unnamed.add_variable("a", VariableType::non_negative_real());
        unnamed.add_sos1([(0, 1.0), (2, 2.0)]);
        assert_unbounded(&unnamed, "#2", &["a"]);
    }

    #[test]
    fn an_infeasible_model_is_infeasible_not_unbounded() {
        let mut model = LinearModel::new();
        model.add_variable("x", UNBOUNDED);
        model.add_variable("y", VariableType::Real(0.0, 1.0));
        model.add_constraint(vec![0.0, 1.0], Comparison::GreaterOrEqual, 2.0);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        assert!(matches!(
            sos_member_bounds(&model),
            Err(SolverError::Infeasible)
        ));
    }

    #[test]
    fn only_sets_that_constrain_something_are_bounded() {
        let mut model = LinearModel::new();
        model.add_variable("x", UNBOUNDED);
        model.add_variable("y", UNBOUNDED);
        assert!(sos_member_bounds(&model).unwrap().is_empty());
        model.add_sos1([(0, 1.0)]);
        model.add_sos2([(0, 1.0), (1, 2.0)]);
        assert!(sos_member_bounds(&model).unwrap().is_empty());
        model.add_sos1([(0, 1.0), (1, f64::NAN)]);
        assert!(matches!(
            sos_member_bounds(&model),
            Err(SolverError::InvalidSpecialOrderedSet { .. })
        ));
    }
}

mod lowering {
    use super::*;

    #[test]
    fn a_model_without_sets_is_borrowed() {
        let model = continuous_model();
        assert!(matches!(lower_sos(&model).unwrap(), Cow::Borrowed(_)));
    }

    #[test]
    fn the_original_model_comes_first() {
        let mut model = LinearModel::new();
        model.add_variable("x", VariableType::Real(-1.0, 2.0));
        model.add_variable("$sos_0", VariableType::IntegerRange(0, 3));
        model.add_variable("y", VariableType::NonNegativeReal(0.0, 2.0));
        model.add_variable("$sos_2", VariableType::Real(-3.0, 0.0));
        model.set_objective(vec![1.0, 2.0, 3.0, 4.0], OptimizationType::Max);
        model.add_named_constraint(vec![1.0, 1.0, 1.0], Comparison::LessOrEqual, 4.0, "cap");
        model.add_constraint(vec![0.0, 1.0, 0.0, -1.0], Comparison::GreaterOrEqual, 1.0);
        model.add_sos1([(0, 1.0), (1, 2.0), (2, 3.0), (3, 4.0)]);

        let lowered = lower_sos(&model).unwrap().into_owned();
        assert!(!lowered.has_sos());
        assert_eq!(
            lowered.variables(),
            &[
                "x", "$sos_0", "y", "$sos_2", "$sos_1", "$sos_3", "$sos_4", "$sos_5"
            ]
        );
        for name in &lowered.variables()[4..] {
            assert!(matches!(
                lowered.domain()[name].get_type(),
                VariableType::Boolean
            ));
        }
        assert_eq!(&lowered.objective()[..4], model.objective().as_slice());
        assert!(lowered.objective()[4..].iter().all(|c| *c == 0.0));
        assert_eq!(lowered.objective_offset(), model.objective_offset());

        let original = model.constraints();
        for (row, lowered_row) in original.iter().zip(lowered.constraints()) {
            assert_eq!(row.name(), lowered_row.name());
            assert_eq!(row.indices(), lowered_row.indices());
            assert_eq!(row.values(), lowered_row.values());
            assert_eq!(row.rhs(), lowered_row.rhs());
        }
        // x has two link rows, $sos_0 and y one each (their lower bound is
        // 0), $sos_2 one (its upper bound is 0), and the set one
        let added = &lowered.constraints()[original.len()..];
        assert_eq!(added.len(), 6);
        assert!(added.iter().all(|row| row.name().is_empty()));
    }

    #[test]
    fn binary_members_are_their_own_indicators() {
        let mut model = LinearModel::new();
        model.add_variable("a", VariableType::Boolean);
        model.add_variable("b", VariableType::IntegerRange(0, 1));
        model.add_variable("c", VariableType::Boolean);
        model.add_sos1([(0, 1.0), (1, 2.0), (2, 3.0)]);
        let lowered = lower_sos(&model).unwrap();
        assert_eq!(lowered.variables().len(), 3);
        assert_eq!(lowered.constraints().len(), 1);
        let row = &lowered.constraints()[0];
        assert_eq!(row.indices(), &[0, 1, 2]);
        assert_eq!(row.values(), &[1.0, 1.0, 1.0]);
        assert_eq!(*row.constraint_type(), Comparison::LessOrEqual);
        assert_eq!(row.rhs(), 1.0);
    }

    #[test]
    fn indicators_are_shared_between_type_1_sets() {
        let mut model = LinearModel::new();
        for name in ["x", "y", "z"] {
            model.add_variable(name, VariableType::NonNegativeReal(0.0, 3.0));
        }
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        model.add_sos1([(1, 1.0), (2, 2.0)]);
        let lowered = lower_sos(&model).unwrap();
        // one indicator and one link row per variable, one row per set
        assert_eq!(lowered.variables().len(), 6);
        assert_eq!(lowered.constraints().len(), 5);
    }

    #[test]
    fn sets_that_constrain_nothing_are_dropped() {
        let mut model = continuous_model();
        model.add_sos1([(0, 1.0)]);
        model.add_sos2([(0, 1.0), (1, 2.0)]);
        model.add_sos1([]);
        let lowered = lower_sos(&model).unwrap();
        assert!(matches!(lowered, Cow::Owned(_)));
        assert!(!lowered.has_sos());
        assert_eq!(lowered.variables(), model.variables());
        assert_eq!(lowered.constraints().len(), model.constraints().len());

        // a member that is always zero leaves a single member free
        let mut model = continuous_model();
        model.add_variable("zero", VariableType::Real(0.0, 0.0));
        model.add_sos1([(0, 1.0), (3, 2.0)]);
        let lowered = lower_sos(&model).unwrap();
        assert_eq!(lowered.variables().len(), 4);
        assert_eq!(lowered.constraints().len(), 1);
    }

    #[test]
    fn lowering_reports_the_errors_of_the_bounds() {
        let mut model = continuous_model();
        model.add_variable("free", UNBOUNDED);
        model.add_named_sos(SosKind::Sos1, [(0, 1.0), (3, 2.0)], "pick");
        assert!(matches!(
            lower_sos(&model),
            Err(SolverError::UnboundedSosMember { set, .. }) if set == "pick"
        ));
        assert_invalid(lower_sos(&with_malformed_set(continuous_model())));
    }
}

#[cfg(feature = "microlp")]
mod microlp {
    use super::*;
    use rooc::{
        Auto, Microlp, MilpOptions, Solution, Solver, auto_solver, solve_milp_lp_problem,
        solve_milp_lp_problem_with,
    };

    /// Whether the assignment satisfies the domains, the rows and the sets of
    /// the model, read directly from their definitions.
    fn satisfies(model: &LinearModel, values: &[f64]) -> bool {
        const TOLERANCE: f64 = 1e-9;
        let in_domain = model.variables().iter().zip(values).all(|(name, value)| {
            match model.domain()[name].get_type() {
                VariableType::Boolean => *value == 0.0 || *value == 1.0,
                VariableType::IntegerRange(lower, upper) => {
                    value.fract() == 0.0 && *value >= *lower as f64 && *value <= *upper as f64
                }
                VariableType::Real(lower, upper) | VariableType::NonNegativeReal(lower, upper) => {
                    *value >= *lower && *value <= *upper
                }
            }
        });
        let rows = model.constraints().iter().all(|row| {
            let lhs = row.terms().map(|(i, c)| c * values[i]).sum::<f64>();
            match row.constraint_type() {
                Comparison::LessOrEqual => lhs <= row.rhs() + TOLERANCE,
                Comparison::GreaterOrEqual => lhs >= row.rhs() - TOLERANCE,
                Comparison::Equal => (lhs - row.rhs()).abs() <= TOLERANCE,
                other => panic!("unexpected comparison {other:?}"),
            }
        });
        let sets = model.sos_constraints().iter().all(|set| {
            let nonzero = set
                .ordered_members()
                .iter()
                .enumerate()
                .filter(|(_, (index, _))| values[*index] != 0.0)
                .map(|(position, _)| position)
                .collect::<Vec<_>>();
            match set.kind() {
                SosKind::Sos1 => nonzero.len() <= 1,
                SosKind::Sos2 => {
                    nonzero.len() <= 1 || (nonzero.len() == 2 && nonzero[1] == nonzero[0] + 1)
                }
            }
        });
        in_domain && rows && sets
    }

    /// Whether the model has a solution with its first variables fixed to
    /// `values`.
    fn feasible_with(model: &LinearModel, values: &[f64]) -> bool {
        let mut fixed = model.clone();
        for (index, value) in values.iter().enumerate() {
            let mut row = vec![0.0; index + 1];
            row[index] = 1.0;
            fixed.add_constraint(row, Comparison::Equal, *value);
        }
        fixed.set_objective(
            vec![0.0; fixed.variables().len()],
            OptimizationType::Satisfy,
        );
        match solve_milp_lp_problem(&fixed) {
            Ok(outcome) => outcome.has_solution(),
            Err(SolverError::Infeasible) => false,
            Err(error) => panic!("unexpected solver error: {error}"),
        }
    }

    fn assignments(grid: &[&[f64]]) -> Vec<Vec<f64>> {
        grid.iter().fold(vec![vec![]], |partial, values| {
            partial
                .iter()
                .flat_map(|prefix| {
                    values.iter().map(move |value| {
                        let mut next = prefix.clone();
                        next.push(*value);
                        next
                    })
                })
                .collect()
        })
    }

    /// Every assignment of the grid is feasible for the lowered model exactly
    /// when it satisfies the model with its sets.
    fn assert_lowering_matches(model: &LinearModel, grid: &[&[f64]]) {
        assert_eq!(grid.len(), model.variables().len());
        let lowered = lower_sos(model).unwrap().into_owned();
        assert!(!lowered.has_sos());
        let mut feasible = 0;
        let assignments = assignments(grid);
        for values in &assignments {
            let expected = satisfies(model, values);
            assert_eq!(
                feasible_with(&lowered, values),
                expected,
                "{values:?} in\n{model}\nlowered to\n{lowered}"
            );
            feasible += usize::from(expected);
        }
        // the grid must tell the two answers apart
        assert!(feasible > 0 && feasible < assignments.len(), "{feasible}");
    }

    fn integer_model(ranges: &[(i32, i32)]) -> LinearModel {
        let mut model = LinearModel::new();
        for (i, (lower, upper)) in ranges.iter().enumerate() {
            model.add_variable(&format!("v{i}"), VariableType::IntegerRange(*lower, *upper));
        }
        model
    }

    const SMALL: &[f64] = &[-1.0, 0.0, 1.0, 2.0];
    const TERNARY: &[f64] = &[-1.0, 0.0, 1.0];
    const BINARY: &[f64] = &[0.0, 1.0];

    #[test]
    fn sos1_with_mixed_signs() {
        let mut model = integer_model(&[(-1, 2), (-1, 2), (-1, 2)]);
        model.add_sos1([(0, 1.0), (1, 2.0), (2, 3.0)]);
        assert_lowering_matches(&model, &[SMALL, SMALL, SMALL]);
    }

    #[test]
    fn sos2_with_mixed_signs() {
        let mut model = integer_model(&[(-1, 1), (-1, 1), (-1, 1), (-1, 1)]);
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0), (3, 4.0)]);
        assert_lowering_matches(&model, &[TERNARY, TERNARY, TERNARY, TERNARY]);
    }

    #[test]
    fn bounds_that_exclude_zero() {
        // v0 is never zero, so the others must be
        let mut model = integer_model(&[(1, 2), (-1, 1)]);
        model.add_variable("r", VariableType::Real(-2.0, 0.5));
        model.add_sos1([(0, 1.0), (1, 2.0), (2, 3.0)]);
        assert_lowering_matches(
            &model,
            &[&[0.0, 1.0, 2.0], TERNARY, &[-2.0, -1.0, 0.0, 0.5]],
        );

        // v1 is never zero, so only its neighbours may be nonzero
        let mut model = integer_model(&[(0, 1), (-2, -1), (0, 1), (0, 1)]);
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0), (3, 4.0)]);
        assert_lowering_matches(&model, &[BINARY, &[-2.0, -1.0, 0.0], BINARY, BINARY]);
    }

    #[test]
    fn negative_ranges() {
        let mut model = integer_model(&[(-2, 0), (-2, 0), (-2, 0)]);
        model.add_variable("r", VariableType::Real(-1.5, 0.0));
        model.add_sos1([(0, 1.0), (1, 2.0), (3, 3.0)]);
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0), (3, 4.0)]);
        let range = &[-2.0, -1.0, 0.0][..];
        assert_lowering_matches(&model, &[range, range, range, &[-1.5, -0.5, 0.0]]);
    }

    #[test]
    fn binary_members() {
        let mut model = LinearModel::new();
        model.add_variable("a", VariableType::Boolean);
        model.add_variable("b", VariableType::Boolean);
        model.add_variable("c", VariableType::IntegerRange(0, 1));
        model.add_variable("d", VariableType::IntegerRange(0, 3));
        model.add_sos1([(0, 1.0), (1, 2.0), (2, 3.0)]);
        model.add_sos1([(0, 1.0), (3, 2.0)]);
        model.add_sos2([(1, 1.0), (2, 2.0), (3, 3.0)]);
        assert_lowering_matches(&model, &[BINARY, BINARY, BINARY, &[0.0, 1.0, 3.0]]);
    }

    #[test]
    fn continuous_members() {
        let mut model = LinearModel::new();
        model.add_variable("x", VariableType::Real(-1.5, 2.5));
        model.add_variable("y", VariableType::non_negative_real());
        model.add_variable("z", UNBOUNDED);
        // y <= 3 and -2 <= z <= 1 only come from rows
        model.add_constraint(vec![0.0, 1.0], Comparison::LessOrEqual, 3.0);
        model.add_constraint(vec![0.0, 0.0, 1.0], Comparison::LessOrEqual, 1.0);
        model.add_constraint(vec![0.0, 0.0, 1.0], Comparison::GreaterOrEqual, -2.0);
        model.add_sos1([(0, 1.0), (1, 2.0), (2, 3.0)]);
        let x = &[-1.5, -0.25, 0.0, 1.0, 2.5][..];
        let y = &[0.0, 0.5, 3.0, 3.5][..];
        let z = &[-2.0, -0.75, 0.0, 1.0][..];
        assert_lowering_matches(&model, &[x, y, z]);

        let mut model = model.clone();
        model.set_sos_constraints(vec![]);
        model.add_variable("w", VariableType::Real(0.0, 0.5));
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0), (3, 4.0)]);
        assert_lowering_matches(&model, &[x, y, z, &[0.0, 0.25]]);
    }

    #[test]
    fn overlapping_sets() {
        let mut model = integer_model(&[(-1, 1), (-1, 1), (0, 1), (0, 2)]);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        model.add_sos1([(1, 1.0), (2, 2.0)]);
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0), (3, 4.0)]);
        // and a row, so that the sets are not the only constraint
        model.add_constraint(vec![1.0, 1.0, 1.0, 1.0], Comparison::GreaterOrEqual, 1.0);
        assert_lowering_matches(&model, &[TERNARY, TERNARY, BINARY, &[0.0, 1.0, 2.0]]);
    }

    #[test]
    fn sets_of_one_two_and_three_members() {
        let mut model = integer_model(&[(0, 2), (0, 2), (0, 2), (0, 2)]);
        model.add_sos1([(0, 1.0)]);
        model.add_sos2([(0, 1.0), (1, 2.0)]);
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0)]);
        model.add_sos1([(2, 1.0), (3, 2.0)]);
        let range = &[0.0, 1.0, 2.0][..];
        assert_lowering_matches(&model, &[range, range, range, range]);
    }

    #[test]
    fn sos2_weights_out_of_order() {
        let mut model = integer_model(&[(0, 2), (0, 2), (0, 2), (0, 2)]);
        // the order is v0, v3, v2, v1
        model.add_sos2([(2, 3.0), (0, -1.0), (3, 2.0), (1, 4.0)]);
        let range = &[0.0, 1.0, 2.0][..];
        assert_lowering_matches(&model, &[range, range, range, range]);
    }

    #[test]
    fn members_that_are_always_zero() {
        let mut model = integer_model(&[(0, 2), (0, 2)]);
        model.add_variable("zero", VariableType::Real(0.0, 0.0));
        // v0 and v1 are not adjacent, zero is between them
        model.add_sos2([(0, 1.0), (2, 2.0), (1, 3.0)]);
        model.add_sos1([(0, 1.0), (2, 2.0)]);
        let range = &[0.0, 1.0, 2.0][..];
        assert_lowering_matches(&model, &[range, range, &[0.0, 1.0]]);
    }

    #[test]
    fn a_set_is_enforced_where_the_relaxation_would_not_be() {
        let model = with_set(continuous_model());
        let options = MilpOptions::default();
        let solutions = [
            solve_milp_lp_problem(&model),
            solve_milp_lp_problem_with(&model, &options),
            Microlp::new().solve(&model),
            auto_solver(&model),
            Auto.solve(&model),
        ];
        for solution in solutions {
            let solution = solution.unwrap().into_solution().unwrap();
            assert!((solution.value() - 4.0).abs() < 1e-9);
            let names = solution
                .assignment()
                .iter()
                .map(|assignment| assignment.name.as_str())
                .collect::<Vec<_>>();
            assert_eq!(names, ["x", "y", "z"]);
            assert!(solution.var_value("$sos_0").is_none());
            assert_eq!(solution.constraints().keys().collect::<Vec<_>>(), ["total"]);
        }
        assert_invalid(solve_milp_lp_problem(&with_malformed_set(
            continuous_model(),
        )));
        assert_invalid(auto_solver(&with_malformed_set(continuous_model())));
    }

    #[test]
    fn piecewise_linear_function() {
        let relaxed = solve_milp_lp_problem(&piecewise_linear(false))
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((relaxed.value() - 0.75).abs() < 1e-9);
        let solution = auto_solver(&piecewise_linear(true))
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((solution.value() - 2.0).abs() < 1e-9);
        let value = |name: &str| f64::from(solution.value_of(name).unwrap());
        assert!((value("l_1") - 0.5).abs() < 1e-9);
        assert!((value("l_2") - 0.5).abs() < 1e-9);
    }

    #[test]
    fn the_auto_solver_checks_the_sets_of_a_model_without_variables() {
        // a model without variables is answered without calling microlp, and
        // its sets must not be skipped on the way
        let mut model = LinearModel::new();
        model.add_sos1([]);
        assert!(auto_solver(&model).unwrap().has_solution());

        let mut model = LinearModel::new();
        model.add_sos1([(0, 1.0)]);
        match auto_solver(&model) {
            Err(SolverError::InvalidSpecialOrderedSet { set, .. }) => assert_eq!(set, "#1"),
            other => panic!("expected an invalid set, got {:?}", other),
        }
    }
}

#[cfg(feature = "clarabel")]
mod clarabel {
    use super::*;
    use rooc::{Clarabel, Solver, solve_real_lp_problem_clarabel};

    #[test]
    fn clarabel_rejects_sets() {
        let solution = solve_real_lp_problem_clarabel(&continuous_model())
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((solution.value() - 5.0).abs() < 1e-6);
        assert_unsupported(solve_real_lp_problem_clarabel(
            &with_set(continuous_model()),
        ));
        assert_invalid(solve_real_lp_problem_clarabel(&with_malformed_set(
            continuous_model(),
        )));
        assert_unsupported(Clarabel.solve(&with_set(continuous_model())));
    }

    #[test]
    fn clarabel_reports_sets_before_the_domain() {
        // the sets are rejected even when the domain would be rejected too
        let mut model = LinearModel::new();
        model.add_variable("a", VariableType::Boolean);
        model.add_variable("b", VariableType::Boolean);
        model.set_objective(vec![1.0, 1.0], OptimizationType::Max);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        assert_unsupported(solve_real_lp_problem_clarabel(&model));
    }
}

/// Every built-in solver deals with sets itself, so the builder never lowers
/// them on its behalf, while an outside solver gets them lowered.
mod builder_solvers {
    use super::*;
    use rooc::{LpSolution, SolveOutcome, Solver};

    struct Outside;

    impl Solver for Outside {
        type Solution = LpSolution<f64>;

        fn solve(&self, _: &LinearModel) -> Result<SolveOutcome<Self::Solution>, SolverError> {
            Err(SolverError::Other("not a solver".to_string()))
        }
    }

    #[test]
    fn outside_solvers_do_not_support_sets() {
        assert!(!Outside.supports_sos());
    }

    #[cfg(feature = "microlp")]
    #[test]
    fn microlp_supports_sets() {
        assert!(rooc::Microlp::new().supports_sos());
        assert!(rooc::Auto.supports_sos());
    }

    #[cfg(feature = "clarabel")]
    #[test]
    fn clarabel_rejects_sets_itself() {
        assert!(rooc::Clarabel.supports_sos());
    }
}

/// The backends behind good_lp solve the lowered model, and only report the
/// variables and rows of the original one.
#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "lpsolve",
    feature = "scip",
    feature = "scip_bundled",
    feature = "lp-solvers",
    feature = "cplex-rs"
))]
mod good_lp_backends {
    use super::*;
    use rooc::{ConstraintValues, Solution, Solver};

    fn assert_enforces_sets<S>(solver: S)
    where
        S: Solver,
        S::Solution: Solution + ConstraintValues,
    {
        assert!(solver.supports_sos());
        let solution = solver
            .solve(&with_set(continuous_model()))
            .unwrap()
            .into_solution()
            .expect("an unlimited solve must produce a solution");
        assert!((solution.objective_value() - 4.0).abs() < 1e-6);
        assert!(solution.var_value("$sos_0").is_none());
        assert!((solution.constraint_value("total").unwrap() - 4.0).abs() < 1e-6);

        let solution = solver
            .solve(&piecewise_linear(true))
            .unwrap()
            .into_solution()
            .expect("an unlimited solve must produce a solution");
        assert!((solution.objective_value() - 2.0).abs() < 1e-6);

        match solver.solve(&with_malformed_set(continuous_model())) {
            Err(SolverError::InvalidSpecialOrderedSet { set, .. }) => assert_eq!(set, "#1"),
            Err(error) => panic!("expected an invalid set, got {error}"),
            Ok(_) => panic!("expected an invalid set, got a solution"),
        }
    }

    #[cfg(feature = "coin_cbc")]
    #[test]
    fn coin_cbc_enforces_sets() {
        assert_enforces_sets(rooc::CoinCbc::new());
        // the lowered model is a MIP, so its best bound is read back
        let solution = rooc::solve_lp_problem_coin_cbc(&with_set(continuous_model()))
            .unwrap()
            .into_solution()
            .unwrap();
        assert!(solution.best_bound().is_some());
    }

    #[cfg(feature = "highs")]
    #[test]
    fn highs_enforces_sets() {
        assert_enforces_sets(rooc::Highs::new());
        // the lowered model is a MIP, which has no duals
        let solution = rooc::solve_lp_problem_highs(&with_set(continuous_model()))
            .unwrap()
            .into_solution()
            .unwrap();
        assert!(solution.shadow_prices().is_empty());
        let solution = rooc::solve_lp_problem_highs(&continuous_model())
            .unwrap()
            .into_solution()
            .unwrap();
        assert!(solution.shadow_prices().contains_key("total"));
    }

    #[cfg(feature = "highs")]
    #[test]
    fn highs_initial_solutions_name_the_original_variables() {
        let solution = rooc::Highs::new()
            .with_initial_solution([("x", 4.0), ("y", 0.0), ("z", 0.0)])
            .solve(&with_set(continuous_model()))
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((solution.value() - 4.0).abs() < 1e-6);
        let result = rooc::Highs::new()
            .with_initial_solution([("$sos_0", 1.0)])
            .solve(&with_set(continuous_model()));
        assert!(matches!(
            result,
            Err(SolverError::Other(message)) if message.contains("$sos_0")
        ));
    }

    #[cfg(feature = "lpsolve")]
    #[test]
    fn lp_solve_enforces_sets() {
        assert_enforces_sets(rooc::LpSolve::new());
    }

    #[cfg(any(feature = "scip", feature = "scip_bundled"))]
    #[test]
    fn scip_enforces_sets() {
        assert_enforces_sets(rooc::Scip::new());
    }

    #[cfg(feature = "lp-solvers")]
    #[test]
    fn lp_solvers_enforce_sets() {
        assert_enforces_sets(rooc::LpSolvers);
    }

    #[cfg(feature = "cplex-rs")]
    #[test]
    fn cplex_enforces_sets() {
        assert_enforces_sets(rooc::Cplex::new());
    }
}
