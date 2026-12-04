use crate::solvers::common::{
    DisplayValue, InterruptedSolve, LpSolution, SolutionStatus, SolveOutcome, SolverError,
    TerminationReason, format_float,
};
use crate::transformers::LinearModel;
use crate::transformers::sos::sos_member_bounds;
use crate::{
    Assignment, Comparison, OptimizationType, SosKind, VariableType,
    make_constraints_map_from_assignment,
};
use microlp::{
    ComparisonOp, Error, OptimizationDirection, Problem, SolutionStatus as MicrolpSolutionStatus,
    SolveOptions, SolveOutcome as MicrolpSolveOutcome, TerminationReason as MicrolpTermination,
};
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use std::time::Duration;

/// Represents a variable value that can be either boolean or integer.
#[derive(Debug, Clone, Serialize, Deserialize, Copy)]
#[serde(tag = "type", content = "value")]
pub enum MILPValue {
    /// A boolean value (true/false)
    Bool(bool),
    /// An integer value
    Int(i32),
    /// A real value
    Real(f64),
}
impl Display for MILPValue {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            MILPValue::Bool(b) => write!(f, "{}", if *b { "true" } else { "false" }),
            MILPValue::Int(i) => write!(f, "{}", i),
            MILPValue::Real(r) => write!(f, "{}", format_float(*r)),
        }
    }
}

impl DisplayValue for MILPValue {
    fn display_value(&self) -> String {
        self.to_string()
    }
}

impl From<MILPValue> for f64 {
    fn from(value: MILPValue) -> f64 {
        match value {
            MILPValue::Bool(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
            MILPValue::Int(i) => i as f64,
            MILPValue::Real(r) => r,
        }
    }
}

/// Tunable parameters for the MicroLP mixed-integer solver.
///
/// The default is an empty configuration, which reproduces the behaviour of
/// [`solve_milp_lp_problem`].
///
/// New options may be added, so outside this crate the options are built
/// from [`MilpOptions::default`] and then set through the public fields:
///
/// ```rust
/// use rooc::MilpOptions;
///
/// let mut options = MilpOptions::default();
/// options.node_limit = Some(1000);
/// ```
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct MilpOptions {
    /// Relative MIP gap at which the branch-and-bound search may stop early.
    /// Must be a non-negative, finite number when set.
    pub mip_gap: Option<f64>,
    /// Wall-clock limit for the search.
    pub time_limit: Option<Duration>,
    /// Maximum number of branch-and-bound nodes to explore. Only used in
    /// problems solved with branch and bound: those with integer or boolean
    /// variables, or with special ordered sets.
    pub node_limit: Option<u64>,
}

/// Translates a MicroLP termination reason into the crate's own.
///
/// MicroLP's variants map one-to-one; `IterationLimit` is never produced here
/// because MicroLP counts nodes rather than pivots.
fn map_termination(reason: MicrolpTermination) -> TerminationReason {
    match reason {
        MicrolpTermination::ProvenOptimal => TerminationReason::ProvenOptimal,
        MicrolpTermination::MipGap => TerminationReason::MipGap,
        MicrolpTermination::TimeLimit => TerminationReason::TimeLimit,
        MicrolpTermination::NodeLimit => TerminationReason::NodeLimit,
        // `TerminationReason` is `#[non_exhaustive]` upstream, so an unknown
        // future variant degrades to the closest safe meaning: the search
        // stopped without a completed proof.
        _ => TerminationReason::TimeLimit,
    }
}
/// Reads the value MicroLP computed for a variable as a value of its type.
///
/// MicroLP reports an integer or boolean variable's value as computed: within
/// its integrality tolerance of a whole number, but not always on it, so
/// `0.9999999` and `1e-9` are normal. The value is rounded to that whole
/// number; truncating it would turn `0.9999999` into `0`.
fn milp_value(value: f64, variable_type: &VariableType) -> MILPValue {
    match variable_type {
        VariableType::Real(_, _) | VariableType::NonNegativeReal(_, _) => MILPValue::Real(value),
        VariableType::IntegerRange(_, _) => MILPValue::Int(value.round() as i32),
        VariableType::Boolean => MILPValue::Bool(value.round() != 0.0),
    }
}

/// Solves a mixed-integer linear programming problem using the MicroLP solver.
///
/// Takes a linear model containing real, non-negative real, boolean, and integer variables and returns
/// an optimal solution or an error if the problem cannot be solved.
///
/// Special ordered sets are passed to MicroLP as they are. Their members
/// need finite bounds, either declared or implied by the rows: a member
/// whose declared bound is infinite is declared to MicroLP with the bound
/// found by [`sos_member_bounds`](crate::sos_member_bounds), never past zero,
/// while the rows keep enforcing the real one. A model with sets is solved
/// with branch and bound even without integer variables, so limits and the
/// `Feasible` status apply to it, and it has no duals.
///
/// # Arguments
/// * `lp` - The mixed-integer linear programming model to solve
///
/// # Returns
/// * `Ok(SolveOutcome::Solution)` - A usable assignment, optimal or feasible
/// * `Ok(SolveOutcome::Interrupted)` - A limit stopped the search before any
///   assignment was found. The model may still be solvable given a larger
///   budget
/// * `Err(SolverError)` - Conditions that prevent a solution existing at all,
///   such as an infeasible or unbounded model
///
/// # Example
/// ```rust
/// use rooc::{VariableType, Comparison, OptimizationType, solve_milp_lp_problem, LinearModel};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x", VariableType::non_negative_real());
/// model.add_variable("y", VariableType::non_negative_real());
/// model.add_variable("z", VariableType::IntegerRange(0, 10));
///
/// // Machine time constraint: 3x + 2y + z <= 20
/// model.add_constraint(vec![3.0, 2.0, 1.0], Comparison::LessOrEqual, 20.0);
///
/// // Labor time constraint: 2x + y + 3z <= 15
/// model.add_constraint(vec![2.0, 1.0, 3.0], Comparison::LessOrEqual, 15.0);
///
/// // Minimum production constraint for x: x >= 2
/// model.add_constraint(vec![1.0, 0.0, 0.0], Comparison::GreaterOrEqual, 2.0);
///
/// // Maximum production constraint for y: y <= 7
/// model.add_constraint(vec![0.0, 1.0, 0.0], Comparison::LessOrEqual, 7.0);
///
/// // Set objective: maximize 50x + 40y + 45z
/// model.set_objective(vec![50.0, 40.0, 45.0], OptimizationType::Max);
///
/// // With no limits configured the search always runs to proven optimality,
/// // so the outcome is guaranteed to hold a solution.
/// let solution = solve_milp_lp_problem(&model).unwrap().into_solution().unwrap();
/// ```
pub fn solve_milp_lp_problem(
    lp: &LinearModel,
) -> Result<SolveOutcome<LpSolution<MILPValue>>, SolverError> {
    solve_milp_lp_problem_with(lp, &MilpOptions::default())
}

/// Like [`solve_milp_lp_problem`], but with explicit control over the solver
/// through [`MilpOptions`] (MIP gap, time limit, node limit).
pub fn solve_milp_lp_problem_with(
    lp: &LinearModel,
    options: &MilpOptions,
) -> Result<SolveOutcome<LpSolution<MILPValue>>, SolverError> {
    // every set is checked here, so MicroLP never panics or refuses a set,
    // and a member with an infinite declared bound gets a finite one
    let member_bounds = sos_member_bounds(lp)?;
    let variables = lp.variables();
    let domain = lp.domain();
    let objective = lp.objective();
    if objective.len() != variables.len() {
        return Err(SolverError::Other(format!(
            "objective length {} does not match variable count {}",
            objective.len(),
            variables.len()
        )));
    }
    let mut microlp_vars = Vec::with_capacity(variables.len());
    let opt_type = match lp.optimization_type() {
        OptimizationType::Max => OptimizationDirection::Maximize,
        OptimizationType::Min => OptimizationDirection::Minimize,
        OptimizationType::Satisfy => OptimizationDirection::Minimize,
    };
    let mut problem = Problem::new(opt_type);
    for (i, var) in variables.iter().enumerate() {
        let var_domain = domain.get(var).unwrap();
        let coeff = objective[i];
        // only the infinite sides of real members change, the bounds of
        // booleans and integers are always finite
        let real_bounds = |min: f64, max: f64| match member_bounds.get(&i) {
            Some(bounds) => (bounds.declaration.lower, bounds.declaration.upper),
            None => (min, max),
        };
        let added_var = match var_domain.get_type() {
            VariableType::Real(min, max) => problem.add_var(coeff, real_bounds(*min, *max)),
            VariableType::Boolean => problem.add_binary_var(coeff),
            VariableType::IntegerRange(min, max) => {
                problem.add_integer_var(coeff, (f64::from(*min), f64::from(*max)))
            }
            VariableType::NonNegativeReal(min, max) => {
                problem.add_var(coeff, real_bounds(*min, *max))
            }
        };
        microlp_vars.push(added_var);
    }

    for constraint in lp.constraints() {
        if let Some(index) = constraint.indices().last()
            && *index >= microlp_vars.len()
        {
            return Err(SolverError::Other(format!(
                "constraint uses the variable at index {index} but variable count is {}",
                microlp_vars.len()
            )));
        }
        let rhs = constraint.rhs();
        let comparison_type = constraint.constraint_type();
        let microlp_comparison_type = match comparison_type {
            Comparison::LessOrEqual => ComparisonOp::Le,
            Comparison::GreaterOrEqual => ComparisonOp::Ge,
            Comparison::Equal => ComparisonOp::Eq,
            c => {
                return Err(SolverError::UnavailableComparison {
                    got: *c,
                    expected: vec![
                        Comparison::LessOrEqual,
                        Comparison::GreaterOrEqual,
                        Comparison::Equal,
                    ],
                });
            }
        };
        let microlp_coeffs = constraint
            .terms()
            .map(|(i, c)| (microlp_vars[i], c))
            .collect::<Vec<_>>();
        problem.add_constraint(microlp_coeffs, microlp_comparison_type, rhs);
    }
    for set in lp
        .sos_constraints()
        .iter()
        .filter(|set| set.constrains_anything())
    {
        let members = set
            .members()
            .map(|(index, weight)| (microlp_vars[index], weight))
            .collect::<Vec<_>>();
        match set.kind() {
            SosKind::Sos1 => problem.add_sos1_constraint(members),
            SosKind::Sos2 => problem.add_sos2_constraint(members),
        }
    }

    let mut solve_options = SolveOptions::default();
    if let Some(gap) = options.mip_gap {
        // MicroLP validates the gap (finite and non-negative) and returns a
        // clear error, so it is forwarded directly rather than re-checked here.
        solve_options.mip_gap = gap;
    }
    if let Some(limit) = options.time_limit {
        solve_options.time_limit = Some(limit);
    }
    if let Some(limit) = options.node_limit {
        solve_options.node_limit = Some(limit);
    }

    match problem.solve_with(solve_options) {
        Ok(MicrolpSolveOutcome::Solution(solution)) => {
            let status = match solution.status() {
                MicrolpSolutionStatus::Optimal => SolutionStatus::Optimal,
                MicrolpSolutionStatus::Feasible => SolutionStatus::Feasible,
            };
            let reason = map_termination(solution.termination_reason());
            let stats = solution.stats();
            // MicroLP reports the bound on its own objective, so the model's
            // constant offset is added to keep it comparable with `value()`.
            // The gap is relative and measured on that same un-offset
            // objective, so it is passed through untouched.
            let best_bound = stats.best_bound.map(|bound| bound + lp.objective_offset());
            let gap = stats.gap;
            let assignment = microlp_vars
                .iter()
                .zip(variables)
                .map(|(v, name)| {
                    let value = solution.var_value(*v);
                    let var_domain = domain.get(name).unwrap();
                    let value = milp_value(value, var_domain.get_type());
                    Assignment {
                        name: name.clone(),
                        value,
                    }
                })
                .collect();
            let coeffs = microlp_vars
                .iter()
                .map(|v| solution.var_value(*v))
                .collect::<Vec<f64>>();
            let constraints = make_constraints_map_from_assignment(lp, &coeffs);
            Ok(SolveOutcome::Solution(
                LpSolution::new(
                    assignment,
                    solution.objective() + lp.objective_offset(),
                    constraints,
                )
                .with_status(status)
                .with_termination_reason(reason)
                .with_best_bound(best_bound)
                .with_gap(gap),
            ))
        }
        Ok(MicrolpSolveOutcome::Interrupted(interrupted)) => {
            // A limit fired before any assignment was found. The
            // model may still be solvable with a larger budget.
            let stats = interrupted.stats();
            Ok(SolveOutcome::Interrupted(
                InterruptedSolve::new(map_termination(interrupted.termination_reason()))
                    .with_best_bound(stats.best_bound.map(|bound| bound + lp.objective_offset()))
                    .with_gap(stats.gap),
            ))
        }
        Err(e) => Err(match e {
            Error::InternalError(s) => SolverError::Other(s),
            Error::Unbounded => SolverError::Unbounded,
            Error::InvalidOptions(s) => SolverError::Other(s),
            Error::InvalidOperation(s) => SolverError::Other(s),
            Error::Infeasible => SolverError::Infeasible,
            // `Error` is `#[non_exhaustive]` upstream: keep the message of
            // any variant added later.
            other => SolverError::Other(other.to_string()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MicroLP reports integer and boolean values within its integrality
    /// tolerance of a whole number, on either side of it.
    #[test]
    fn integer_and_boolean_values_are_rounded_not_truncated() {
        let integer = VariableType::IntegerRange(0, 10);
        assert!(matches!(milp_value(0.9999999, &integer), MILPValue::Int(1)));
        assert!(matches!(milp_value(3.0000001, &integer), MILPValue::Int(3)));
        assert!(matches!(
            milp_value(-1.9999999, &integer),
            MILPValue::Int(-2)
        ));
        assert!(matches!(milp_value(-1e-9, &integer), MILPValue::Int(0)));

        let boolean = VariableType::Boolean;
        assert!(matches!(
            milp_value(0.9999999, &boolean),
            MILPValue::Bool(true)
        ));
        assert!(matches!(milp_value(1e-9, &boolean), MILPValue::Bool(false)));
        assert!(matches!(
            milp_value(-1e-9, &boolean),
            MILPValue::Bool(false)
        ));

        let real = VariableType::Real(0.0, 1.0);
        assert!(matches!(milp_value(0.9999999, &real), MILPValue::Real(v) if v == 0.9999999));
    }
}
