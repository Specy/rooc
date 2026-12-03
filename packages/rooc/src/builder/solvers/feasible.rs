//! The pure-Rust `feasible` mixed-integer linear programming solver.

use std::time::Duration;

use super::traits::Solver;
use crate::solvers::feasible::{
    FeasibleOptions, solve_lp_problem_feasible, solve_lp_problem_feasible_with_options,
};
use crate::solvers::{LpSolution, SolveOutcome, SolverError};
use crate::transformers::linear_model::LinearModel;

/// The pure-Rust [`feasible`](https://docs.rs/feasible) LP and mixed-integer
/// solver, supporting dual values, parallel branch-and-bound, and WebAssembly.
#[derive(Debug, Clone, Copy, Default)]
pub struct Feasible;

/// Configurable options for [`Feasible`].
#[derive(Debug, Clone, Default)]
pub struct FeasibleConfig {
    options: FeasibleOptions,
}

impl Feasible {
    /// Creates a configured solver with backend defaults.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> FeasibleConfig {
        FeasibleConfig::default()
    }
}

impl FeasibleConfig {
    /// Sets a wall-clock limit for the solve.
    pub fn with_time_limit(mut self, limit: Duration) -> Self {
        self.options = self.options.with_time_limit(limit);
        self
    }

    /// Sets the relative MIP gap at which the backend may stop early.
    /// Invalid values are reported as `SolverError::Other` when solving.
    pub fn with_mip_gap(mut self, gap: f64) -> Self {
        self.options = self.options.with_mip_gap(gap);
        self
    }

    /// Sets the maximum number of branch-and-bound nodes to explore.
    pub fn with_node_limit(mut self, limit: u64) -> Self {
        self.options = self.options.with_node_limit(limit);
        self
    }

    /// Sets the maximum number of simplex / interior-point iterations.
    pub fn with_iteration_limit(mut self, limit: u64) -> Self {
        self.options = self.options.with_iteration_limit(limit);
        self
    }

    /// Sets the number of worker threads (`0` = auto, `1` = serial).
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.options = self.options.with_threads(threads);
        self
    }

    /// Supplies a partial initial solution keyed by ROOC variable name.
    pub fn with_initial_solution<I, N>(mut self, solution: I) -> Self
    where
        I: IntoIterator<Item = (N, f64)>,
        N: Into<String>,
    {
        self.options = self.options.with_initial_solution(solution);
        self
    }
}

impl Solver for Feasible {
    type Solution = LpSolution<f64>;

    fn solve(&self, model: &LinearModel) -> Result<SolveOutcome<Self::Solution>, SolverError> {
        solve_lp_problem_feasible(model)
    }
}

impl Solver for FeasibleConfig {
    type Solution = LpSolution<f64>;

    fn solve(&self, model: &LinearModel) -> Result<SolveOutcome<Self::Solution>, SolverError> {
        solve_lp_problem_feasible_with_options(model, &self.options)
    }
}
