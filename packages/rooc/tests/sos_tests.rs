use rooc::{
    Comparison, LinearModel, LinearSosConstraint, OptimizationType, SolverError, SosKind,
    VariableType, to_standard_form, validate_sos,
};

/// max x + y + z with x + y + z <= 5 and every variable in [0, 4]: the optimum
/// is 5 without sets.
fn continuous_model() -> LinearModel {
    let mut model = LinearModel::new();
    model.add_variable("x", VariableType::NonNegativeReal(0.0, 4.0));
    model.add_variable("y", VariableType::NonNegativeReal(0.0, 4.0));
    model.add_variable("z", VariableType::NonNegativeReal(0.0, 4.0));
    model.set_objective(vec![1.0, 1.0, 1.0], OptimizationType::Max);
    model.add_constraint(vec![1.0, 1.0, 1.0], Comparison::LessOrEqual, 5.0);
    model
}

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

#[cfg(feature = "microlp")]
mod microlp {
    use super::*;
    use rooc::{
        Auto, Microlp, MilpOptions, Solver, auto_solver, solve_milp_lp_problem,
        solve_milp_lp_problem_with,
    };

    #[test]
    fn the_milp_solver_rejects_sets() {
        let solution = solve_milp_lp_problem(&continuous_model())
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((solution.value() - 5.0).abs() < 1e-9);
        assert_unsupported(solve_milp_lp_problem(&with_set(continuous_model())));
        assert_invalid(solve_milp_lp_problem(&with_malformed_set(
            continuous_model(),
        )));

        // the options can still be built outside the crate
        let mut options = MilpOptions::default();
        options.node_limit = Some(1000);
        assert!(solve_milp_lp_problem_with(&continuous_model(), &options).is_ok());
        assert_unsupported(solve_milp_lp_problem_with(
            &with_set(continuous_model()),
            &options,
        ));

        assert_unsupported(Microlp::new().solve(&with_set(continuous_model())));
    }

    #[test]
    fn the_auto_solver_rejects_sets() {
        let solution = auto_solver(&continuous_model())
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((solution.value() - 5.0).abs() < 1e-9);
        assert_unsupported(auto_solver(&with_set(continuous_model())));
        assert_invalid(auto_solver(&with_malformed_set(continuous_model())));
        assert_unsupported(Auto.solve(&with_set(continuous_model())));
    }

    #[test]
    fn the_auto_solver_rejects_sets_of_a_model_without_variables() {
        // a model without variables is answered without calling microlp, and
        // its sets must not be skipped on the way
        let mut model = LinearModel::new();
        model.add_sos1([]);
        assert_unsupported(auto_solver(&model));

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
