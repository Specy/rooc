//! HiGHS backend provided by `good_lp`.

use super::good_lp::{
    GoodLpOptions, apply_mip_options, collect_good_lp_duals, has_integer_variables,
    solve_with_good_lp,
};
use super::{LpSolution, SolveOutcome, SolverError};
use crate::transformers::LinearModel;
use ::good_lp::SolutionWithDual;
use indexmap::IndexMap;

/// Solves a mixed-integer linear model with HiGHS.
///
/// Special ordered sets are lowered to binaries and rows, see
/// [`lower_sos`](crate::lower_sos). Shadow prices are only reported for a
/// continuous model: a model with integer variables, or with sets, which the
/// lowering turns into binaries, has no duals.
pub fn solve_lp_problem_highs(
    lp: &LinearModel,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
    solve_lp_problem_highs_with_options(lp, &GoodLpOptions::default())
}

pub(crate) fn solve_lp_problem_highs_with_options(
    lp: &LinearModel,
    options: &GoodLpOptions,
) -> Result<SolveOutcome<LpSolution<f64>>, SolverError> {
    solve_with_good_lp(
        lp,
        ::good_lp::highs,
        |model, variables| apply_mip_options(model, options, variables),
        |_| Ok(()),
        |solution, references, solved| {
            // a MIP has no duals, whatever HiGHS leaves in the dual vector
            if has_integer_variables(solved) {
                return IndexMap::new();
            }
            let dual = solution.compute_dual();
            collect_good_lp_duals(dual, references)
        },
        // HiGHS computes an achieved MIP gap, and `good_lp` reads it to tell
        // `Optimal` from `GapLimit`, but it then drops the solved model and keeps
        // only the primal solution, so neither the gap nor a bound survives.
        |_, _| None,
    )
}
