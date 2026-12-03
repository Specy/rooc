//! Direct integration with the pure-Rust [`feasible`](https://docs.rs/feasible)
//! LP and MILP solver.

use std::time::Duration;

use indexmap::IndexMap;

use crate::make_constraints_map_from_assignment;
use crate::math::{Comparison, OptimizationType, VariableType};
use crate::solvers::common::{
    Assignment, InterruptedSolve, LpSolution, SolutionStatus, SolveOutcome, SolverError,
    TerminationReason,
};
use crate::transformers::LinearModel;

/// Floor on the relative-gap denominator, matching the other ROOC backends so
/// relative gaps have the same definition across solvers.
const GAP_DENOM_GUARD: f64 = 1e-10;

/// Tunable parameters for the [`feasible`](https://docs.rs/feasible) solver.
#[derive(Debug, Clone, Default)]
pub struct FeasibleOptions {
    /// Wall-clock time limit for the solve.
    pub time_limit: Option<Duration>,
    /// Relative MIP optimality gap tolerance (must be finite and non-negative).
    pub mip_gap: Option<f64>,
    /// Maximum number of branch-and-bound nodes to explore (MIP only).
    pub node_limit: Option<u64>,
    /// Maximum number of simplex / interior-point iterations.
    pub iteration_limit: Option<u64>,
    /// Number of worker threads (`0` uses all available cores; `1` runs serially).
    pub threads: Option<usize>,
    /// Optional partial initial solution keyed by ROOC variable name.
    pub initial_solution: Vec<(String, f64)>,
}

impl FeasibleOptions {
    /// Sets a wall-clock limit for the solve.
    pub fn with_time_limit(mut self, time_limit: Duration) -> Self {
        self.time_limit = Some(time_limit);
        self
    }

    /// Sets the relative MIP gap at which the search may stop early.
    pub fn with_mip_gap(mut self, mip_gap: f64) -> Self {
        self.mip_gap = Some(mip_gap);
        self
    }

    /// Sets the maximum number of branch-and-bound nodes to explore.
    pub fn with_node_limit(mut self, node_limit: u64) -> Self {
        self.node_limit = Some(node_limit);
        self
    }

    /// Sets the maximum number of LP iterations.
    pub fn with_iteration_limit(mut self, iteration_limit: u64) -> Self {
        self.iteration_limit = Some(iteration_limit);
        self
    }

    /// Sets the number of solver threads (`0` = auto, `1` = single-threaded).
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = Some(threads);
        self
    }

    /// Supplies a partial initial solution keyed by ROOC variable name.
    pub fn with_initial_solution<I, N>(mut self, solution: I) -> Self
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

fn map_limit(limit: ::feasible::Limit) -> TerminationReason {
    match limit {
        ::feasible::Limit::Time => TerminationReason::TimeLimit,
        ::feasible::Limit::Nodes => TerminationReason::NodeLimit,
        ::feasible::Limit::Iterations => TerminationReason::IterationLimit,
        _ => TerminationReason::TimeLimit,
    }
}

/// Solves a ROOC linear or mixed-integer model with the pure-Rust `feasible`
/// solver using default options.
pub fn solve_lp_problem_feasible(
    lp: &LinearModel,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
    solve_lp_problem_feasible_with_options(lp, &FeasibleOptions::default())
}

/// Solves a ROOC linear or mixed-integer model with the pure-Rust `feasible`
/// solver and explicit [`FeasibleOptions`].
pub fn solve_lp_problem_feasible_with_options(
    lp: &LinearModel,
    options: &FeasibleOptions,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
    let variables = lp.variables();
    let objective = lp.objective();
    if objective.len() != variables.len() {
        return Err(SolverError::Other(format!(
            "objective length {} does not match variable count {}",
            objective.len(),
            variables.len()
        )));
    }

    if let Some(gap) = options.mip_gap
        && (!gap.is_finite() || gap.is_sign_negative())
    {
        return Err(SolverError::Other(format!(
            "MIP gap must be finite and non-negative, got {gap}"
        )));
    }

    let mut initial_by_index = Vec::with_capacity(options.initial_solution.len());
    for (name, value) in &options.initial_solution {
        if !value.is_finite() {
            return Err(SolverError::Other(format!(
                "initial solution value for variable {name} must be finite"
            )));
        }
        let idx = variables
            .iter()
            .position(|var_name| var_name == name)
            .ok_or_else(|| {
                SolverError::Other(format!(
                    "initial solution refers to unknown variable {name}"
                ))
            })?;
        initial_by_index.push((idx, *value));
    }

    let sense = match lp.optimization_type() {
        OptimizationType::Min | OptimizationType::Satisfy => ::feasible::Sense::Minimize,
        OptimizationType::Max => ::feasible::Sense::Maximize,
    };
    let mut model = ::feasible::Model::new(sense);
    if !matches!(lp.optimization_type(), OptimizationType::Satisfy) {
        model.set_obj_offset(lp.objective_offset());
    }

    let mut vars = Vec::with_capacity(variables.len());
    for (i, name) in variables.iter().enumerate() {
        let domain = lp.domain().get(name).ok_or_else(|| {
            SolverError::Other(format!("variable {name} is missing from the model domain"))
        })?;
        let obj = match lp.optimization_type() {
            OptimizationType::Satisfy => 0.0,
            OptimizationType::Min | OptimizationType::Max => objective[i],
        };
        let var = match domain.get_type() {
            VariableType::Boolean => model.add_bin_var(obj),
            VariableType::IntegerRange(min, max) => {
                if min > max {
                    return Err(SolverError::Infeasible);
                }
                model.add_int_var((*min as f64, *max as f64), obj)
            }
            VariableType::Real(min, max) | VariableType::NonNegativeReal(min, max) => {
                if min.is_nan()
                    || max.is_nan()
                    || *min == f64::INFINITY
                    || *max == f64::NEG_INFINITY
                    || min > max
                {
                    return Err(SolverError::Infeasible);
                }
                model.add_var((*min, *max), obj)
            }
        };
        model.set_var_name(var, name);
        vars.push(var);
    }

    let mut named_constrs = Vec::new();
    for constraint in lp.constraints() {
        if let Some(index) = constraint.indices().last()
            && *index >= vars.len()
        {
            return Err(SolverError::Other(format!(
                "constraint uses the variable at index {index} but variable count is {}",
                vars.len()
            )));
        }

        let mut expr = ::feasible::LinExpr::new();
        for (index, coefficient) in constraint.terms() {
            expr.add_term(vars[index], coefficient);
        }
        let rhs = constraint.rhs();
        let constr = match constraint.constraint_type() {
            Comparison::LessOrEqual => model.add_constr(expr, ..=rhs),
            Comparison::GreaterOrEqual => model.add_constr(expr, rhs..),
            Comparison::Equal => model.add_constr(expr, rhs),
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

        let cname = constraint.name();
        if !cname.is_empty() {
            model.set_constr_name(constr, &cname);
            named_constrs.push((cname, constr));
        }
    }

    let mut solver_opts = ::feasible::Options::default();
    if let Some(limit) = options.time_limit {
        solver_opts.time_limit = Some(limit);
    }
    if let Some(gap) = options.mip_gap {
        solver_opts.mip_gap = gap;
    }
    if let Some(limit) = options.node_limit {
        solver_opts.node_limit = Some(limit);
    }
    if let Some(limit) = options.iteration_limit {
        solver_opts.iteration_limit = Some(limit);
    }
    if let Some(threads) = options.threads {
        solver_opts.threads = threads;
    }
    if model.has_integers() && !initial_by_index.is_empty() {
        let mut start = Vec::with_capacity(vars.len());
        for &v in &vars {
            let (lb, ub) = model.bounds(v);
            start.push(0.0f64.clamp(lb, ub));
        }
        for (idx, val) in initial_by_index {
            start[idx] = val;
        }
        solver_opts.mip_start = Some(start);
    }

    let has_integers = model.has_integers();
    let outcome = model
        .solve(&solver_opts)
        .map_err(|err| SolverError::Other(err.to_string()))?;

    match outcome {
        ::feasible::Outcome::Optimal(sol) => {
            let values: Vec<f64> = vars.iter().map(|&v| sol.value(v)).collect();
            let value = lp.calc_objective(&values);
            let best_bound = if has_integers && sol.stats().best_bound.is_finite() {
                Some(sol.stats().best_bound)
            } else {
                None
            };
            let gap = best_bound.map(|bound| {
                let solver_objective = value - lp.objective_offset();
                (value - bound).abs() / solver_objective.abs().max(GAP_DENOM_GUARD)
            });
            let (status, reason) =
                if has_integers && options.mip_gap.is_some() && gap.is_some_and(|g| g > 1e-6) {
                    (SolutionStatus::Feasible, TerminationReason::MipGap)
                } else {
                    (SolutionStatus::Optimal, TerminationReason::ProvenOptimal)
                };
            Ok(SolveOutcome::Solution(build_lp_solution(
                lp,
                &values,
                &sol,
                &named_constrs,
                value,
                status,
                reason,
                best_bound,
                gap,
            )))
        }
        ::feasible::Outcome::Stopped {
            limit,
            best: Some(sol),
        } => {
            let values: Vec<f64> = vars.iter().map(|&v| sol.value(v)).collect();
            let value = lp.calc_objective(&values);
            let best_bound = if has_integers && sol.stats().best_bound.is_finite() {
                Some(sol.stats().best_bound)
            } else {
                None
            };
            let gap = best_bound.map(|bound| {
                let solver_objective = value - lp.objective_offset();
                (value - bound).abs() / solver_objective.abs().max(GAP_DENOM_GUARD)
            });
            Ok(SolveOutcome::Solution(build_lp_solution(
                lp,
                &values,
                &sol,
                &named_constrs,
                value,
                SolutionStatus::Feasible,
                map_limit(limit),
                best_bound,
                gap,
            )))
        }
        ::feasible::Outcome::Stopped { limit, best: None } => Ok(SolveOutcome::Interrupted(
            InterruptedSolve::new(map_limit(limit)),
        )),
        ::feasible::Outcome::Infeasible => Err(SolverError::Infeasible),
        ::feasible::Outcome::Unbounded => Err(SolverError::Unbounded),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_lp_solution(
    lp: &LinearModel,
    values: &[f64],
    sol: &::feasible::Solution,
    named_constrs: &[(String, ::feasible::Constr)],
    value: f64,
    status: SolutionStatus,
    reason: TerminationReason,
    best_bound: Option<f64>,
    gap: Option<f64>,
) -> LpSolution<f64> {
    let assignment = lp
        .variables()
        .iter()
        .zip(values.iter().copied())
        .map(|(name, value)| Assignment {
            name: name.clone(),
            value,
        })
        .collect();
    let constraints = make_constraints_map_from_assignment(lp, values);
    let shadow_prices: IndexMap<String, f64> = named_constrs
        .iter()
        .filter_map(|(name, constr)| sol.dual(*constr).map(|dual| (name.clone(), dual)))
        .collect();

    LpSolution::new(assignment, value, constraints)
        .with_status(status)
        .with_termination_reason(reason)
        .with_shadow_prices(shadow_prices)
        .with_best_bound(best_bound)
        .with_gap(gap)
}
