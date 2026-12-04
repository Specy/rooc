//! The Clarabel continuous-LP solver.

use super::traits::Solver;
use crate::solvers::{LpSolution, SolveOutcome, SolverError, solve_real_lp_problem_clarabel};
use crate::transformers::linear_model::LinearModel;

/// The Clarabel solver for continuous (real) linear programs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clarabel;

impl Solver for Clarabel {
    type Solution = LpSolution<f64>;

    fn solve(&self, model: &LinearModel) -> Result<SolveOutcome<Self::Solution>, SolverError> {
        solve_real_lp_problem_clarabel(model)
    }

    // Clarabel rejects the sets itself: lowering them would hand it binaries
    fn supports_sos(&self) -> bool {
        true
    }
}
