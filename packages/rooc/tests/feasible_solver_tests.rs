#![cfg(feature = "feasible")]

use std::time::Duration;

use indexmap::IndexMap;
use rooc::model_transformer::DomainVariable;
use rooc::{
    Comparison, DualValues, Feasible, InputSpan, LinearConstraint, LinearModel, LpSolution,
    ModelBuilder, OptimizationType, SolutionStatus, Solver, SolverError, VariableType, constraint,
    solve_lp_problem_feasible, vars,
};

fn lower_bound_model() -> LinearModel {
    let mut model = LinearModel::new();
    model.add_variable("x", VariableType::non_negative_real());
    model.add_named_constraint(vec![1.0], Comparison::GreaterOrEqual, 2.0, "lower");
    model.set_objective(vec![1.0], OptimizationType::Min);
    model
}

fn mixed_domain_model() -> LinearModel {
    let mut model = LinearModel::new();
    model.add_variable("continuous", VariableType::non_negative_real());
    model.add_variable("integer", VariableType::IntegerRange(0, 4));
    model.add_variable("flag", VariableType::Boolean);
    model.add_named_constraint(
        vec![1.0, 2.0, 1.0],
        Comparison::GreaterOrEqual,
        4.0,
        "requirement",
    );
    model.add_named_constraint(
        vec![1.0, 1.0, 1.0],
        Comparison::LessOrEqual,
        5.0,
        "capacity",
    );
    model.add_named_constraint(
        vec![1.0, 0.0, 0.0],
        Comparison::LessOrEqual,
        1.0,
        "continuous_cap",
    );
    model.set_objective(vec![1.0, 2.0, 3.0], OptimizationType::Min);
    model
}

fn assert_mixed_domain_solution(solution: &LpSolution<f64>) {
    assert_eq!(solution.status(), SolutionStatus::Optimal);
    assert!((solution.value() - 4.0).abs() < 1e-7);
    assert!((solution.value_of("continuous").unwrap() - 0.0).abs() < 1e-7);
    assert!((solution.value_of("integer").unwrap() - 2.0).abs() < 1e-7);
    assert!((solution.value_of("flag").unwrap() - 0.0).abs() < 1e-7);
    assert!((solution.constraints()["requirement"] - 4.0).abs() < 1e-7);
    assert!((solution.constraints()["capacity"] - 2.0).abs() < 1e-7);
}

#[test]
fn feasible_solves_mixed_domain_model() {
    let model = mixed_domain_model();
    let solution = solve_lp_problem_feasible(&model)
        .expect("feasible should solve the model")
        .into_solution()
        .expect("an unlimited solve must produce a solution");
    assert_mixed_domain_solution(&solution);

    let builder_solution = Feasible
        .solve(&model)
        .expect("builder solver should solve the model")
        .into_solution()
        .expect("an unlimited solve must produce a solution");
    assert_mixed_domain_solution(&builder_solution);
}

#[test]
fn feasible_maps_named_constraint_duals() {
    let solution = solve_lp_problem_feasible(&lower_bound_model())
        .unwrap()
        .into_solution()
        .expect("an unlimited solve must produce a solution");
    assert!((solution.shadow_price("lower").unwrap() - 1.0).abs() < 1e-7);
}

#[test]
fn feasible_builder_named_caps_have_complete_shadow_prices() {
    let mut model = ModelBuilder::new();
    vars! { model =>
        x: nonneg;
        y: nonneg;
    };

    let linear = model
        .maximize(3.0 * x + 2.0 * y)
        .with(constraint!(capacity: x + y <= 4.0))
        .with(constraint!(x_cap: x <= 2.0))
        .with(constraint!(y_cap: y <= 3.0))
        .linearize()
        .unwrap();

    let solution = solve_lp_problem_feasible(&linear)
        .unwrap()
        .into_solution()
        .expect("an unlimited solve must produce a solution");
    assert!((solution.shadow_price("capacity").unwrap().abs() - 2.0).abs() < 1e-6);
    assert!((solution.shadow_price("x_cap").unwrap().abs() - 1.0).abs() < 1e-6);
    assert!(solution.shadow_price("y_cap").unwrap().abs() < 1e-6);
}

#[test]
fn feasible_reports_best_bound_with_offset_on_mip_and_none_on_lp() {
    let mut domain = IndexMap::new();
    domain.insert(
        "x".to_string(),
        DomainVariable::new(VariableType::IntegerRange(0, 4), InputSpan::default()),
    );
    let mip = LinearModel::new_from_parts(
        vec![1.0],
        OptimizationType::Min,
        7.0,
        vec![LinearConstraint::new_with_name(
            vec![1.0],
            Comparison::GreaterOrEqual,
            2.0,
            "lower".to_string(),
        )],
        vec!["x".to_string()],
        domain,
    );

    let mip_sol = solve_lp_problem_feasible(&mip)
        .unwrap()
        .into_solution()
        .unwrap();
    assert_eq!(mip_sol.status(), SolutionStatus::Optimal);
    assert!((mip_sol.value() - 9.0).abs() < 1e-7);
    assert!((mip_sol.best_bound().unwrap() - 9.0).abs() < 1e-6);
    assert!(mip_sol.gap().unwrap().abs() < 1e-6);

    let lp_sol = solve_lp_problem_feasible(&lower_bound_model())
        .unwrap()
        .into_solution()
        .unwrap();
    assert!(lp_sol.best_bound().is_none());
    assert!(lp_sol.gap().is_none());
}

#[test]
fn feasible_reports_infeasible_and_unbounded_models() {
    let mut infeasible = LinearModel::new();
    infeasible.add_variable("x", VariableType::non_negative_real());
    infeasible.add_constraint(vec![1.0], Comparison::LessOrEqual, 1.0);
    infeasible.add_constraint(vec![1.0], Comparison::GreaterOrEqual, 2.0);
    infeasible.set_objective(vec![1.0], OptimizationType::Min);
    assert!(matches!(
        solve_lp_problem_feasible(&infeasible),
        Err(SolverError::Infeasible)
    ));

    let mut unbounded = LinearModel::new();
    unbounded.add_variable("x", VariableType::real());
    unbounded.set_objective(vec![1.0], OptimizationType::Max);
    assert!(matches!(
        solve_lp_problem_feasible(&unbounded),
        Err(SolverError::Unbounded)
    ));
}

#[test]
fn feasible_validates_and_applies_options() {
    let unknown = Feasible::new()
        .with_initial_solution([("missing", 1.0)])
        .solve(&lower_bound_model());
    assert!(matches!(
        unknown,
        Err(SolverError::Other(msg)) if msg.contains("missing")
    ));

    let neg_gap = Feasible::new()
        .with_mip_gap(-0.1)
        .solve(&lower_bound_model());
    assert!(matches!(
        neg_gap,
        Err(SolverError::Other(msg)) if msg.contains("MIP gap")
    ));

    let sol = Feasible::new()
        .with_time_limit(Duration::from_secs(5))
        .with_mip_gap(0.0)
        .with_node_limit(10_000)
        .with_iteration_limit(10_000)
        .with_threads(1)
        .with_initial_solution([("x", 2.0)])
        .solve(&lower_bound_model())
        .unwrap()
        .into_solution()
        .unwrap();
    assert!((sol.value() - 2.0).abs() < 1e-7);
}
