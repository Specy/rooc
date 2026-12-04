use crate::make_constraints_map_from_assignment;
use crate::math::{Comparison, OptimizationType, VariableType};
use crate::solvers::{
    Assignment, InterruptedSolve, LpSolution, SimplexError, SolutionStatus, SolveOutcome,
    SolverError, TerminationReason, find_invalid_variables,
};
use crate::transformers::LinearModel;
use crate::transformers::sos::reject_sos;
use microlp::{
    OptimizationDirection, Problem, SolutionStatus as MicrolpSolutionStatus,
    SolveOutcome as MicrolpSolveOutcome, TerminationReason as MicrolpTermination,
};

/// Solves a linear programming problem with real variables using a basic simplex algorithm.
///
/// This is a slower implementation that uses a custom tableau-based simplex method.
/// For better performance, prefer using `solve_real_lp_problem_micro_lp`.
///
/// # Arguments
/// * `lp` - The linear programming model to solve
/// * `limit` - Maximum number of iterations before giving up
///
/// # Returns
/// * `Ok(SolveOutcome<LpSolution<f64>>)` - The outcome; call `into_solution()`
///   for the assignment, which is present unless a limit stopped the search first
/// * `Err(SolverError)` - Various error conditions that prevented finding a solution
///
/// # Example
/// ```rust
/// use rooc::{VariableType, Comparison, OptimizationType, solve_real_lp_problem_slow_simplex, LinearModel};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x1", VariableType::non_negative_real());
/// model.add_variable("x2", VariableType::non_negative_real());
///
/// // Add constraint: x1 + x2 <= 5
/// model.add_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 5.0);
///
/// // Set objective: maximize x1 + 2*x2
/// model.set_objective(vec![1.0, 2.0], OptimizationType::Min);
///
/// let solution = solve_real_lp_problem_slow_simplex(&model, 1000).unwrap().into_solution().unwrap();
/// ```
#[allow(unused)]
pub fn solve_real_lp_problem_slow_simplex(
    lp: &LinearModel,
    limit: i64,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
    reject_sos(lp, "The simplex solver")?;
    let standard = lp.clone().into_standard_form()?;
    let mut canonical_form = standard
        .into_tableau()
        .map_err(|e| SolverError::Other(e.to_string()))?;

    let solution = canonical_form.solve(limit);
    match solution {
        Ok(optimal_tableau) => Ok(SolveOutcome::Solution(optimal_tableau.as_lp_solution())),
        Err(e) => match e {
            // The tableau keeps no incumbent, so exhausting the pivot budget
            // leaves nothing to return. That is an interruption, not a failure.
            SimplexError::IterationLimitReached => Ok(SolveOutcome::Interrupted(
                InterruptedSolve::new(TerminationReason::IterationLimit),
            )),
            SimplexError::Unbounded => Err(SolverError::Unbounded),
            SimplexError::Other => Err(SolverError::Other("An error occoured".to_string())),
        },
    }
}

/// Solves a linear programming problem with real variables using the microlp solver.
///
/// This is the recommended solver for linear programming problems with real variables
/// as it provides better performance than the basic simplex implementation.
///
/// # Arguments
/// * `lp` - The linear programming model to solve, must contain only real or non-negative real variables
///
/// # Returns
/// * `Ok(SolveOutcome<LpSolution<f64>>)` - The outcome; call `into_solution()`
///   for the assignment, which is present unless a limit stopped the search first
/// * `Err(SolverError)` - Various error conditions that prevented finding a solution
///
/// # Example
/// ```rust
/// use rooc::{VariableType, Comparison, OptimizationType, solve_real_lp_problem_micro_lp, LinearModel};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x1", VariableType::non_negative_real());
/// model.add_variable("x2", VariableType::real());
///
/// // Add constraint: x1 + x2 <= 5
/// model.add_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 5.0);
///
/// // Set objective: maximize x1 + 2*x2
/// model.set_objective(vec![1.0, 2.0], OptimizationType::Max);
///
/// // No time limit is configured, so a continuous model always solves to
/// // proven optimality and the outcome holds a solution.
/// let solution = solve_real_lp_problem_micro_lp(&model).unwrap().into_solution().unwrap();
/// ```
pub fn solve_real_lp_problem_micro_lp(
    lp: &LinearModel,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
    reject_sos(lp, "The real LP solver (microlp)")?;
    let domain = lp.domain();
    let invalid_variables = find_invalid_variables(domain, |var| {
        matches!(
            var,
            VariableType::Real(_, _) | VariableType::NonNegativeReal(_, _)
        )
    });
    if !invalid_variables.is_empty() {
        return Err(SolverError::InvalidDomain {
            expected: vec![
                VariableType::Real(f64::NEG_INFINITY, f64::INFINITY),
                VariableType::NonNegativeReal(0.0, f64::INFINITY),
            ],
            got: invalid_variables,
        });
    }
    let opt_type = match lp.optimization_type() {
        OptimizationType::Min => OptimizationDirection::Minimize,
        OptimizationType::Max => OptimizationDirection::Maximize,
        OptimizationType::Satisfy => {
            return Err(SolverError::UnimplementedOptimizationType {
                expected: vec![OptimizationType::Min, OptimizationType::Max],
                got: OptimizationType::Satisfy,
            });
        }
    };
    let mut problem = Problem::new(opt_type);
    let variables = lp.variables();

    let obj = lp.objective();
    let mut vars_microlp = Vec::with_capacity(obj.len());
    for (i, name) in variables.iter().enumerate() {
        let domain = if let Some(domain) = domain.get(name) {
            domain
        } else {
            return Err(SolverError::Other(format!(
                "Variable {} not found in domain",
                name
            )));
        };
        let var = match domain.get_type() {
            VariableType::NonNegativeReal(min, max) => problem.add_var(obj[i], (*min, *max)),
            VariableType::Real(min, max) => problem.add_var(obj[i], (*min, *max)),
            _ => {
                return Err(SolverError::InvalidDomain {
                    expected: vec![
                        VariableType::Real(f64::NEG_INFINITY, f64::INFINITY),
                        VariableType::NonNegativeReal(0.0, f64::INFINITY),
                    ],
                    got: vec![(name.clone(), domain.clone())],
                });
            }
        };
        vars_microlp.push(var);
    }

    for cons in lp.constraints() {
        if let Some(index) = cons.indices().last()
            && *index >= vars_microlp.len()
        {
            return Err(SolverError::Other(format!(
                "constraint uses the variable at index {index} but variable count is {}",
                vars_microlp.len()
            )));
        }
        let coeffs = cons
            .terms()
            .map(|(i, c)| (vars_microlp[i], c))
            .collect::<Vec<_>>();
        let rhs = cons.rhs();
        let comparison = match cons.constraint_type() {
            Comparison::LessOrEqual => microlp::ComparisonOp::Le,
            Comparison::Equal => microlp::ComparisonOp::Eq,
            Comparison::GreaterOrEqual => microlp::ComparisonOp::Ge,
            Comparison::Less | Comparison::Greater => {
                return Err(SolverError::UnavailableComparison {
                    expected: vec![
                        Comparison::LessOrEqual,
                        Comparison::Equal,
                        Comparison::GreaterOrEqual,
                    ],
                    got: *cons.constraint_type(),
                });
            }
        };
        problem.add_constraint(&coeffs, comparison, rhs);
    }
    let solution = problem.solve();
    match solution {
        Ok(MicrolpSolveOutcome::Solution(optimal_solution)) => {
            match optimal_solution.objective() {
                f if f.is_infinite() => return Err(SolverError::Unbounded),
                f if f.is_nan() => return Err(SolverError::Infeasible),
                _ => {}
            }
            let obj = optimal_solution.objective() + lp.objective_offset();
            let assignment = variables
                .iter()
                .zip(vars_microlp.iter())
                .map(|(name, c)| Assignment {
                    name: name.clone(),
                    value: optimal_solution[*c],
                })
                .collect::<Vec<_>>();
            let coeffs = assignment.iter().map(|v| v.value).collect::<Vec<f64>>();
            let constraints = make_constraints_map_from_assignment(lp, &coeffs);
            // This model is continuous, so MicroLP solves it without branching
            // and can only report `Optimal`. The `Feasible` arm is kept so the
            // mapping stays total if that ever changes.
            let status = match optimal_solution.status() {
                MicrolpSolutionStatus::Optimal => SolutionStatus::Optimal,
                MicrolpSolutionStatus::Feasible => SolutionStatus::Feasible,
            };
            let reason = match optimal_solution.termination_reason() {
                MicrolpTermination::ProvenOptimal => TerminationReason::ProvenOptimal,
                MicrolpTermination::MipGap => TerminationReason::MipGap,
                MicrolpTermination::NodeLimit => TerminationReason::NodeLimit,
                _ => TerminationReason::TimeLimit,
            };
            Ok(SolveOutcome::Solution(
                LpSolution::new(assignment, obj, constraints)
                    .with_status(status)
                    .with_termination_reason(reason),
            ))
        }
        Ok(MicrolpSolveOutcome::Interrupted(interrupted)) => Ok(SolveOutcome::Interrupted(
            // Reachable only through `Problem::set_time_limit`, which this
            // entry point does not set, so in practice this does not fire.
            InterruptedSolve::new(match interrupted.termination_reason() {
                MicrolpTermination::NodeLimit => TerminationReason::NodeLimit,
                _ => TerminationReason::TimeLimit,
            }),
        )),
        Err(e) => match e {
            microlp::Error::Unbounded => Err(SolverError::Unbounded),
            microlp::Error::Infeasible => Err(SolverError::Infeasible),
            microlp::Error::InvalidOptions(s) => Err(SolverError::Other(s)),
            microlp::Error::InvalidOperation(s) => Err(SolverError::Other(s)),
            microlp::Error::InternalError(s) => Err(SolverError::Other(s)),
            // `Error` is `#[non_exhaustive]` upstream: keep the message of
            // any variant added later.
            other => Err(SolverError::Other(other.to_string())),
        },
    }
}
