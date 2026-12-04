//! Shared scaffolding for solver backends provided by `good_lp`.

#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "lpsolve",
    feature = "scip",
    feature = "scip_bundled",
    feature = "cplex-rs"
))]
use std::time::Duration;

use crate::make_constraints_map_from_assignment;
use crate::math::{Comparison, OptimizationType, VariableType};
use crate::solvers::{
    Assignment, LpSolution, SolutionStatus, SolveOutcome, SolverError, TerminationReason,
};
use crate::transformers::LinearModel;
use crate::transformers::sos::lower_sos;
#[cfg(any(feature = "clarabel", feature = "highs"))]
use ::good_lp::DualValues as GoodLpDualValues;
#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "lpsolve",
    feature = "scip",
    feature = "scip_bundled",
    feature = "cplex-rs"
))]
use ::good_lp::WithTimeLimit as GoodLpWithTimeLimit;
use ::good_lp::constraint::ConstraintReference;
use ::good_lp::{
    Expression, ProblemVariables, ResolutionError, Solution as GoodLpSolution,
    SolutionStatus as GoodLpSolutionStatus, Solver as GoodLpSolver,
    SolverModel as GoodLpSolverModel, Variable, VariableDefinition,
};
#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "scip",
    feature = "scip_bundled"
))]
use ::good_lp::{WithInitialSolution as GoodLpWithInitialSolution, WithMipGap as GoodLpWithMipGap};
use indexmap::IndexMap;

#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "lpsolve",
    feature = "scip",
    feature = "scip_bundled",
    feature = "cplex-rs"
))]
#[derive(Debug, Clone, Default)]
pub(crate) struct GoodLpOptions {
    pub(crate) time_limit: Option<Duration>,
    pub(crate) mip_gap: Option<f64>,
    pub(crate) initial_solution: Vec<(String, f64)>,
}

#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "lpsolve",
    feature = "scip",
    feature = "scip_bundled",
    feature = "cplex-rs"
))]
impl GoodLpOptions {
    pub(crate) fn with_time_limit(mut self, time_limit: Duration) -> Self {
        self.time_limit = Some(time_limit);
        self
    }

    pub(crate) fn with_mip_gap(mut self, mip_gap: f64) -> Self {
        self.mip_gap = Some(mip_gap);
        self
    }

    pub(crate) fn with_initial_solution<I, N>(mut self, solution: I) -> Self
    where
        I: IntoIterator<Item = (N, f64)>,
        N: Into<String>,
    {
        self.initial_solution = solution
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect();
        self
    }
}

/// Solves a ROOC linear model through any compatible `good_lp` backend.
///
/// Special ordered sets are lowered to binaries and rows with [`lower_sos`]
/// first, and the lowered model is what the backend solves. Only what
/// belongs to `lp` is reported: the values of its variables and the activity
/// and duals of its rows. good_lp wraps native sets for CBC and lp_solve
/// only, and neither wrapper can be relied on (CBC ignores continuous
/// members, and the lp_solve call is compiled out of release builds), so no
/// backend gets them natively.
///
/// The closures that read the solution also get the model that was solved,
/// which is `lp` itself when it has no sets.
///
/// `extract_best_bound` reports the best objective bound the backend proved, in
/// the same space as the returned objective value. Every backend but CBC hides
/// that bound behind a private field and so returns `None`.
pub(crate) fn solve_with_good_lp<S, M, R, C, V, D, B>(
    lp: &LinearModel,
    solver: S,
    configure_model: C,
    validate_solution: V,
    extract_duals: D,
    extract_best_bound: B,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError>
where
    S: GoodLpSolver<Model = M>,
    M: GoodLpSolverModel<Solution = R, Error = ResolutionError>,
    R: GoodLpSolution,
    C: FnOnce(M, &[(String, Variable)]) -> Result<M, SolverError>,
    V: FnOnce(&R) -> Result<(), SolverError>,
    D: FnOnce(&mut R, &[(String, ConstraintReference)], &LinearModel) -> IndexMap<String, f64>,
    B: FnOnce(&R, &LinearModel) -> Option<f64>,
{
    let lowered = lower_sos(lp)?;
    let solved: &LinearModel = &lowered;
    // lowering appends its variables and rows, so the ones of `lp` come first
    let original_variables = lp.variables().len();
    let original_rows = lp.constraints().len();
    let variables = solved.variables();
    if solved.objective().len() != variables.len() {
        return Err(SolverError::Other(format!(
            "objective length {} does not match variable count {}",
            solved.objective().len(),
            variables.len()
        )));
    }

    let mut problem_variables = ProblemVariables::new();
    let mut created_variables = Vec::with_capacity(variables.len());
    for name in variables {
        let domain = solved.domain().get(name).ok_or_else(|| {
            SolverError::Other(format!("variable {name} is missing from the model domain"))
        })?;
        let definition = variable_definition(name, domain.get_type());
        let variable = problem_variables.add(definition);
        created_variables.push((name.clone(), variable));
    }

    let objective_direction = match solved.optimization_type() {
        OptimizationType::Min | OptimizationType::Satisfy => {
            ::good_lp::solvers::ObjectiveDirection::Minimisation
        }
        OptimizationType::Max => ::good_lp::solvers::ObjectiveDirection::Maximisation,
    };
    let objective = match solved.optimization_type() {
        OptimizationType::Satisfy => Expression::from(0.0),
        OptimizationType::Min | OptimizationType::Max => {
            created_variables.iter().zip(solved.objective()).fold(
                Expression::from(solved.objective_offset()),
                |expression, ((_, variable), coefficient)| expression + *coefficient * *variable,
            )
        }
    };

    let mut model = problem_variables
        .optimise(objective_direction, objective)
        .using(solver);
    let mut constraint_references = Vec::with_capacity(solved.constraints().len());
    for constraint in solved.constraints() {
        if let Some(index) = constraint.indices().last()
            && *index >= variables.len()
        {
            return Err(SolverError::Other(format!(
                "constraint uses the variable at index {index} but variable count is {}",
                variables.len()
            )));
        }
        let expression = constraint.terms().fold(
            Expression::with_capacity(constraint.indices().len()),
            |expression, (index, coefficient)| {
                expression + coefficient * created_variables[index].1
            },
        );
        let constraint_name = constraint.name();
        let constraint = match constraint.constraint_type() {
            Comparison::LessOrEqual => expression.leq(constraint.rhs()),
            Comparison::GreaterOrEqual => expression.geq(constraint.rhs()),
            Comparison::Equal => expression.eq(constraint.rhs()),
            comparison => {
                return Err(SolverError::UnavailableComparison {
                    got: *comparison,
                    expected: vec![
                        Comparison::LessOrEqual,
                        Comparison::GreaterOrEqual,
                        Comparison::Equal,
                    ],
                });
            }
        };
        let reference = model.add_constraint(constraint);
        constraint_references.push((constraint_name, reference));
    }

    // an initial solution names variables of `lp`, never the added binaries
    let model = configure_model(model, &created_variables[..original_variables])?;
    let mut solution = model.solve().map_err(map_resolution_error)?;
    validate_solution(&solution)?;
    let best_bound = extract_best_bound(&solution, solved);
    let shadow_prices = extract_duals(
        &mut solution,
        &constraint_references[..original_rows],
        solved,
    );

    let assignment = created_variables[..original_variables]
        .iter()
        .map(|(name, variable)| Assignment {
            name: name.clone(),
            value: solution.value(*variable),
        })
        .collect::<Vec<_>>();
    let values = assignment
        .iter()
        .map(|assignment| assignment.value)
        .collect();
    // good_lp folds the stopping condition into its status, so status and
    // reason are derived from the same value. A `good_lp` backend only returns
    // at all once it holds an assignment, so there is no interrupted case here:
    // an infeasible or unbounded model arrives as a `ResolutionError` instead.
    let (status, reason) = match solution.status() {
        GoodLpSolutionStatus::Optimal => {
            (SolutionStatus::Optimal, TerminationReason::ProvenOptimal)
        }
        GoodLpSolutionStatus::TimeLimit => (SolutionStatus::Feasible, TerminationReason::TimeLimit),
        GoodLpSolutionStatus::GapLimit => (SolutionStatus::Feasible, TerminationReason::MipGap),
    };
    let value = lp.calc_objective(&values);
    let constraints = make_constraints_map_from_assignment(lp, &values);

    // The gap is relative to the solver's own objective, which excludes the
    // model's constant offset. The offset cancels in the difference, so only the
    // denominator drops it. A backend that proves no bound leaves both `None`.
    let gap = best_bound.map(|bound| {
        let solver_objective = value - lp.objective_offset();
        (value - bound).abs() / solver_objective.abs().max(GAP_DENOM_GUARD)
    });

    Ok(SolveOutcome::Solution(
        LpSolution::new(assignment, value, constraints)
            .with_status(status)
            .with_termination_reason(reason)
            .with_shadow_prices(shadow_prices)
            .with_best_bound(best_bound)
            .with_gap(gap),
    ))
}

/// Floor on the relative-gap denominator, mirroring MicroLP's `GAP_DENOM_GUARD`
/// so a gap means the same thing whichever backend produced it.
const GAP_DENOM_GUARD: f64 = 1e-10;

#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "lpsolve",
    feature = "scip",
    feature = "scip_bundled",
    feature = "cplex-rs"
))]
pub(crate) fn apply_time_limit<M: GoodLpWithTimeLimit>(mut model: M, options: &GoodLpOptions) -> M {
    if let Some(time_limit) = options.time_limit {
        model = model.with_time_limit(time_limit.as_secs_f64());
    }
    model
}

#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "scip",
    feature = "scip_bundled"
))]
pub(crate) fn apply_mip_options<M>(
    mut model: M,
    options: &GoodLpOptions,
    variables: &[(String, Variable)],
) -> Result<M, SolverError>
where
    M: GoodLpWithInitialSolution + GoodLpWithTimeLimit + GoodLpWithMipGap,
{
    if !options.initial_solution.is_empty() {
        let initial_solution = options
            .initial_solution
            .iter()
            .map(|(name, value)| {
                if !value.is_finite() {
                    return Err(SolverError::Other(format!(
                        "initial solution value for variable {name} must be finite"
                    )));
                }
                let variable = variables
                    .iter()
                    .find(|(variable_name, _)| variable_name == name)
                    .map(|(_, variable)| *variable)
                    .ok_or_else(|| {
                        SolverError::Other(format!(
                            "initial solution refers to unknown variable {name}"
                        ))
                    })?;
                Ok((variable, *value))
            })
            .collect::<Result<Vec<_>, _>>()?;
        model = model.with_initial_solution(initial_solution);
    }

    model = apply_time_limit(model, options);

    if let Some(mip_gap) = options.mip_gap {
        let mip_gap = mip_gap_as_f32(mip_gap)?;
        model = model
            .with_mip_gap(mip_gap)
            .map_err(|error| SolverError::Other(error.to_string()))?;
    }

    Ok(model)
}

#[cfg(any(feature = "clarabel", feature = "highs"))]
pub(crate) fn collect_good_lp_duals<D>(
    dual: D,
    constraint_references: &[(String, ConstraintReference)],
) -> IndexMap<String, f64>
where
    D: GoodLpDualValues,
{
    constraint_references
        .iter()
        .filter_map(|(name, reference)| {
            if name.is_empty() {
                None
            } else {
                Some((name.clone(), dual.dual(reference.clone())))
            }
        })
        .collect()
}

#[cfg(any(
    feature = "coin_cbc",
    feature = "highs",
    feature = "scip",
    feature = "scip_bundled"
))]
fn mip_gap_as_f32(mip_gap: f64) -> Result<f32, SolverError> {
    if !mip_gap.is_finite() || mip_gap < 0.0 {
        return Err(SolverError::Other(format!(
            "MIP gap must be finite and non-negative, got {mip_gap}"
        )));
    }
    let mip_gap = mip_gap as f32;
    if !mip_gap.is_finite() {
        return Err(SolverError::Other(
            "MIP gap is too large for good_lp's f32 interface".to_string(),
        ));
    }
    Ok(mip_gap)
}

fn variable_definition(name: &str, variable_type: &VariableType) -> VariableDefinition {
    match variable_type {
        VariableType::Boolean => VariableDefinition::new().name(name).binary(),
        VariableType::IntegerRange(min, max) => VariableDefinition::new()
            .name(name)
            .integer()
            .min(*min as f64)
            .max(*max as f64),
        VariableType::Real(min, max) | VariableType::NonNegativeReal(min, max) => {
            VariableDefinition::new().name(name).min(*min).max(*max)
        }
    }
}

fn map_resolution_error(error: ResolutionError) -> SolverError {
    match error {
        ResolutionError::Unbounded => SolverError::Unbounded,
        ResolutionError::Infeasible => SolverError::Infeasible,
        ResolutionError::Other(message) => SolverError::Other(message.to_string()),
        ResolutionError::Str(message) => SolverError::Other(message),
    }
}

/// Whether the model has boolean or integer variables, so that a backend
/// solves it with branch and bound.
#[cfg(any(feature = "coin_cbc", feature = "highs"))]
pub(crate) fn has_integer_variables(model: &LinearModel) -> bool {
    model
        .domain()
        .values()
        .any(|variable| match variable.get_type() {
            VariableType::Boolean | VariableType::IntegerRange(_, _) => true,
            VariableType::Real(_, _) | VariableType::NonNegativeReal(_, _) => false,
        })
}

#[cfg(all(test, feature = "clarabel"))]
mod tests {
    use super::*;
    use crate::math::SosKind;
    use std::cell::Cell;

    fn model() -> LinearModel {
        let mut model = LinearModel::new();
        model.add_variable("x", VariableType::NonNegativeReal(0.0, 1.0));
        model.add_variable("y", VariableType::NonNegativeReal(0.0, 1.0));
        model.add_variable("z", VariableType::NonNegativeReal(0.0, 0.0));
        model.set_objective(vec![1.0, 1.0, 1.0], OptimizationType::Max);
        model.add_named_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 5.0, "cap");
        model
    }

    /// Solves through the shared scaffolding with Clarabel, which panics on
    /// integer variables: only sets that lower to no binaries can be solved
    /// here, the backends with integer variables are tested in
    /// `tests/sos_tests.rs`.
    fn solve(lp: &LinearModel) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
        solve_with_good_lp(
            lp,
            ::good_lp::clarabel,
            |model, _| Ok(model),
            |_| Ok(()),
            |_, _, _| IndexMap::new(),
            |_, _| None,
        )
    }

    #[test]
    fn sets_are_validated_and_bounded_before_solving() {
        let mut malformed = model();
        malformed.add_named_sos(SosKind::Sos1, [(0, 1.0), (1, 2.0)], "pick");
        malformed.add_sos1([(0, 1.0), (0, 2.0)]);
        assert!(matches!(
            solve(&malformed),
            Err(SolverError::InvalidSpecialOrderedSet { set, .. }) if set == "#2"
        ));

        let mut unbounded = model();
        unbounded.add_variable("w", VariableType::non_negative_real());
        unbounded.add_named_sos(SosKind::Sos1, [(0, 1.0), (3, 2.0)], "pick");
        assert!(matches!(
            solve(&unbounded),
            Err(SolverError::UnboundedSosMember { set, variables })
                if set == "pick" && variables == ["w"]
        ));
    }

    /// Sets that lower to no binaries: a set too small to constrain
    /// anything, and one where a single member can be nonzero.
    #[test]
    fn the_solution_belongs_to_the_original_model() {
        let mut lp = model();
        lp.add_sos1([(0, 1.0)]);
        lp.add_sos2([(0, 1.0), (1, 2.0)]);
        lp.add_sos1([(0, 1.0), (2, 2.0)]);
        let seen_rows = Cell::new(usize::MAX);
        let seen_variables = Cell::new(usize::MAX);
        let solution = solve_with_good_lp(
            &lp,
            ::good_lp::clarabel,
            |model, variables| {
                seen_variables.set(variables.len());
                Ok(model)
            },
            |_| Ok(()),
            |_, references, solved| {
                assert!(!solved.has_sos());
                seen_rows.set(references.len());
                IndexMap::new()
            },
            |_, solved| {
                assert_eq!(solved.variables(), lp.variables());
                None
            },
        )
        .unwrap()
        .into_solution()
        .unwrap();
        assert_eq!(seen_variables.get(), 3);
        assert_eq!(seen_rows.get(), 1);
        assert!((solution.value() - 2.0).abs() < 1e-6);
        let names = solution
            .assignment()
            .iter()
            .map(|assignment| assignment.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["x", "y", "z"]);
        assert_eq!(solution.constraints().keys().collect::<Vec<_>>(), ["cap"]);
    }
}
