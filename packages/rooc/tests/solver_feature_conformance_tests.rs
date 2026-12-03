use rooc::{
    Comparison, ConstraintValues, LinearModel, OptimizationType, Solution, SolutionStatus,
    SolveStatus, Solver, TerminationReason, VariableType,
};

fn conformance_model() -> LinearModel {
    let mut model = LinearModel::new();
    model.add_variable("x", VariableType::non_negative_real());
    model.add_named_constraint(vec![1.0], Comparison::GreaterOrEqual, 2.0, "minimum");
    model.set_objective(vec![1.0], OptimizationType::Min);
    model
}

fn assert_conforms<S>(solver: S)
where
    S: Solver,
    S::Solution: Solution + SolveStatus + ConstraintValues,
{
    // No limit is configured, so every conforming backend must run to proven
    // optimality and hand back a solution rather than an interruption.
    let solution = solver
        .solve(&conformance_model())
        .unwrap()
        .into_solution()
        .expect("an unlimited solve must produce a solution");
    assert_eq!(SolveStatus::status(&solution), SolutionStatus::Optimal);
    assert_eq!(
        SolveStatus::termination_reason(&solution),
        TerminationReason::ProvenOptimal
    );
    assert!((solution.objective_value() - 2.0).abs() < 1e-7);
    let x: f64 = solution.var_value("x").unwrap().into();
    assert!((x - 2.0).abs() < 1e-7);
    assert!((solution.constraint_value("minimum").unwrap() - 2.0).abs() < 1e-7);
}

#[cfg(feature = "microlp")]
#[test]
fn microlp_conforms() {
    assert_conforms(rooc::Microlp::new());
}

#[cfg(feature = "clarabel")]
#[test]
fn clarabel_conforms() {
    assert_conforms(rooc::Clarabel);
}

#[cfg(feature = "coin_cbc")]
#[test]
fn coin_cbc_conforms() {
    assert_conforms(rooc::CoinCbc::new());
}

#[cfg(feature = "highs")]
#[test]
fn highs_conforms() {
    assert_conforms(rooc::Highs::new());
}

#[cfg(feature = "lpsolve")]
#[test]
fn lp_solve_conforms() {
    assert_conforms(rooc::LpSolve::new());
}

#[cfg(any(feature = "scip", feature = "scip_bundled"))]
#[test]
fn scip_conforms() {
    assert_conforms(rooc::Scip::new());
}

#[cfg(feature = "lp-solvers")]
#[test]
fn lp_solvers_conforms() {
    assert_conforms(rooc::LpSolvers);
}

#[cfg(feature = "feasible")]
#[test]
fn feasible_conforms() {
    assert_conforms(rooc::Feasible::new());
}
