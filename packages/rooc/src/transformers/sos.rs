//! Checks on the special ordered sets of a [`LinearModel`], the finite bounds
//! their members need, and their lowering to binaries and linear rows for the
//! solvers that have no sets of their own.

use crate::math::{Comparison, SosKind, VariableType};
use crate::solvers::SolverError;
use crate::transformers::bounds::{Bounds, BoundsAnalyzer};
use crate::transformers::linear_model::{LinearConstraint, LinearModel, LinearSosConstraint};
use indexmap::IndexMap;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// microlp treats a bound of this magnitude or more as infinite, so the same
/// limit is used for every solver.
const INFINITE_BOUND: f64 = 4_503_599_627_370_496.0; // 2^52

/// Relative amount by which a bound found by propagation is widened outward.
/// Propagation does not round outward, so the bound it finds can sit slightly
/// inside the true one.
const PROPAGATION_WIDENING: f64 = 1e-7;

/// Checks that every special ordered set of the model is well formed.
///
/// The sets are checked in order, and for each one, in this order:
/// - every member refers to a variable of the model,
/// - no variable appears twice in the same set,
/// - every weight is finite,
/// - in a type 2 set, no two members have the same weight, since the weights
///   define which members are adjacent.
///
/// Sets too small to constrain anything are checked as well. Repeated
/// weights are allowed in a type 1 set, where the order does not matter.
///
/// # Errors
/// [`SolverError::InvalidSpecialOrderedSet`] for the first problem found,
/// naming the set (or its 1-based position when it has no name) and the
/// variables involved.
///
/// # Example
/// ```rust
/// use rooc::{LinearModel, SolverError, VariableType, validate_sos};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x", VariableType::NonNegativeReal(0.0, 1.0));
/// model.add_variable("y", VariableType::NonNegativeReal(0.0, 1.0));
/// model.add_sos1([(0, 1.0), (1, 1.0)]);
/// assert!(validate_sos(&model).is_ok());
///
/// model.add_sos2([(0, 1.0), (1, 1.0), (0, 2.0)]);
/// assert!(matches!(
///     validate_sos(&model),
///     Err(SolverError::InvalidSpecialOrderedSet { .. })
/// ));
/// ```
pub fn validate_sos(model: &LinearModel) -> Result<(), SolverError> {
    let variables = model.variables();
    for (position, set) in model.sos_constraints().iter().enumerate() {
        let invalid = |reason: String| SolverError::InvalidSpecialOrderedSet {
            set: sos_label(position, set),
            reason,
        };
        if let Some(index) = set.indices().iter().find(|i| **i >= variables.len()) {
            return Err(invalid(format!(
                "it refers to the variable at index {}, but the model has {} variables",
                index,
                variables.len()
            )));
        }
        let mut seen = HashSet::with_capacity(set.len());
        for index in set.indices() {
            if !seen.insert(*index) {
                return Err(invalid(format!(
                    "the variable {} appears more than once",
                    variables[*index]
                )));
            }
        }
        if let Some((index, weight)) = set.members().find(|(_, weight)| !weight.is_finite()) {
            return Err(invalid(format!(
                "the weight of {} is {}, weights must be finite",
                variables[index], weight
            )));
        }
        match set.kind() {
            SosKind::Sos1 => {}
            SosKind::Sos2 => {
                let ordered = set.ordered_members();
                if let Some(pair) = ordered.windows(2).find(|pair| pair[0].1 == pair[1].1) {
                    return Err(invalid(format!(
                        "the variables {} and {} have the same weight {}, the weights of a sos2 set must be distinct",
                        variables[pair[0].0], variables[pair[1].0], pair[0].1
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Rejects a model with special ordered sets, for the solvers and
/// transformations that cannot handle them. A malformed set is reported as
/// such, before the set is rejected for being unsupported.
pub(crate) fn reject_sos(model: &LinearModel, solver: &str) -> Result<(), SolverError> {
    validate_sos(model)?;
    if model.has_sos() {
        return Err(SolverError::UnsupportedSpecialOrderedSets {
            solver: solver.to_string(),
        });
    }
    Ok(())
}

/// How a set is named in error messages: its name, or `#n` for the n-th set
/// of the model when it has none.
pub(crate) fn sos_label(position: usize, set: &LinearSosConstraint) -> String {
    if set.name().is_empty() {
        format!("#{}", position + 1)
    } else {
        set.name().to_string()
    }
}

/// A finite interval of values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SosBounds {
    /// The smallest value
    pub lower: f64,
    /// The largest value
    pub upper: f64,
}

/// The finite bounds of a member of a special ordered set, in the two forms
/// needed to enforce the set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SosMemberBounds {
    /// The bounds to declare the member with, for a solver that needs finite
    /// bounds on set members. A finite declared side is kept as it is. An
    /// infinite side is filled from the bounds implied by the rows, but never
    /// past zero: a lower bound is at most 0 and an upper bound at least 0,
    /// so the member can always be set to zero. The rows still enforce the
    /// real bounds.
    pub declaration: SosBounds,
    /// The tightest bounds known for the member: the declared bounds,
    /// tightened by the ones implied by the rows. They only hold together
    /// with the rows of the model, and are meant to size big-M coefficients.
    pub big_m: SosBounds,
}

/// Whether a bound is finite for a solver: below `2^52` in magnitude.
fn is_finite_bound(value: f64) -> bool {
    value.is_finite() && value.abs() < INFINITE_BOUND
}

fn widen_lower(value: f64) -> f64 {
    value - value.abs() * PROPAGATION_WIDENING
}

fn widen_upper(value: f64) -> f64 {
    value + value.abs() * PROPAGATION_WIDENING
}

/// Finds finite bounds for every member of the special ordered sets of the
/// model that constrain anything (see
/// [`LinearSosConstraint::constrains_anything`]). Smaller sets are ignored,
/// so their members need no bounds.
///
/// A set can only be enforced when its members are bounded, either by their
/// declared domain or by the rows of the model. A side counts as finite when
/// its magnitude is below `2^52`. When every member is bounded by its domain,
/// the rows are not looked at; otherwise the bounds implied by the rows are
/// propagated once, and an infinite side is filled from them. See
/// [`SosMemberBounds`] for the two forms the bounds are returned in.
///
/// The sets are validated first, with [`validate_sos`].
///
/// # Returns
/// The bounds of every member, keyed by the index of the variable in
/// [`LinearModel::variables`], in the order the members first appear in the
/// sets. The map is empty when no set of the model constrains anything.
///
/// # Errors
/// - [`SolverError::InvalidSpecialOrderedSet`] when a set is malformed
/// - [`SolverError::UnboundedSosMember`] when a member has no finite bound
///   on some side, naming the first set with such a member and every
///   unbounded member of that set
/// - [`SolverError::Infeasible`] when a member has no finite bound and
///   propagation proved that the rows contradict each other: the model has
///   no solution, so its bounds do not matter
///
/// # Example
/// ```rust
/// use rooc::{Comparison, LinearModel, VariableType, sos_member_bounds};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x", VariableType::Real(f64::NEG_INFINITY, f64::INFINITY));
/// model.add_variable("y", VariableType::NonNegativeReal(0.0, 4.0));
/// // 1 <= x <= 3
/// model.add_constraint(vec![1.0], Comparison::LessOrEqual, 3.0);
/// model.add_constraint(vec![1.0], Comparison::GreaterOrEqual, 1.0);
/// model.add_sos1([(0, 1.0), (1, 2.0)]);
///
/// let bounds = sos_member_bounds(&model).unwrap();
/// let x = bounds[&0];
/// // the declaration keeps zero inside the bounds
/// assert_eq!(x.declaration.lower, 0.0);
/// assert!(x.declaration.upper >= 3.0);
/// // the big-M bounds are the tightest known, slightly widened
/// assert!(x.big_m.lower > 0.99 && x.big_m.lower <= 1.0);
/// assert_eq!(bounds[&1].declaration.upper, 4.0);
/// ```
pub fn sos_member_bounds(
    model: &LinearModel,
) -> Result<IndexMap<usize, SosMemberBounds>, SolverError> {
    validate_sos(model)?;
    member_bounds(model)
}

/// [`sos_member_bounds`] on a model whose sets are already validated.
fn member_bounds(model: &LinearModel) -> Result<IndexMap<usize, SosMemberBounds>, SolverError> {
    let variables = model.variables();
    let mut declared: IndexMap<usize, Bounds> = IndexMap::new();
    for set in model
        .sos_constraints()
        .iter()
        .filter(|set| set.constrains_anything())
    {
        for index in set.indices() {
            if declared.contains_key(index) {
                continue;
            }
            let name = &variables[*index];
            let variable = model.domain().get(name).ok_or_else(|| {
                SolverError::Other(format!("variable {name} is missing from the model domain"))
            })?;
            declared.insert(*index, Bounds::from_variable_type(variable.get_type()));
        }
    }

    let bounded = |bounds: &Bounds| is_finite_bound(bounds.lower) && is_finite_bound(bounds.upper);
    if declared.values().all(bounded) {
        return Ok(declared
            .into_iter()
            .map(|(index, bounds)| {
                let bounds = SosBounds {
                    lower: bounds.lower,
                    upper: bounds.upper,
                };
                let member = SosMemberBounds {
                    declaration: bounds,
                    big_m: bounds,
                };
                (index, member)
            })
            .collect());
    }

    let analyzer = BoundsAnalyzer::analyze_linear_model(model);
    let mut members = IndexMap::with_capacity(declared.len());
    let mut unbounded = HashSet::new();
    for (index, declared) in declared {
        let inferred = analyzer.variable_bounds(&variables[index]);
        let lower = fill_side(declared.lower, inferred.lower, Side::Lower);
        let upper = fill_side(declared.upper, inferred.upper, Side::Upper);
        match (lower, upper) {
            (Some((declaration_lower, big_m_lower)), Some((declaration_upper, big_m_upper))) => {
                let member = SosMemberBounds {
                    declaration: SosBounds {
                        lower: declaration_lower,
                        upper: declaration_upper,
                    },
                    big_m: SosBounds {
                        lower: big_m_lower,
                        upper: big_m_upper,
                    },
                };
                members.insert(index, member);
            }
            (None, _) | (_, None) => {
                unbounded.insert(index);
            }
        }
    }
    if unbounded.is_empty() {
        return Ok(members);
    }
    if analyzer.detected_infeasible() {
        return Err(SolverError::Infeasible);
    }
    let (position, set) = model
        .sos_constraints()
        .iter()
        .enumerate()
        .find(|(_, set)| {
            set.constrains_anything() && set.indices().iter().any(|i| unbounded.contains(i))
        })
        .expect("every unbounded member belongs to a set that constrains something");
    Err(SolverError::UnboundedSosMember {
        set: sos_label(position, set),
        variables: set
            .indices()
            .iter()
            .filter(|index| unbounded.contains(*index))
            .map(|index| variables[*index].clone())
            .collect(),
    })
}

#[derive(Debug, Clone, Copy)]
enum Side {
    Lower,
    Upper,
}

/// One side of the bounds of a member, as `(declaration, big-M)`, or `None`
/// when it is not finite.
fn fill_side(declared: f64, inferred: f64, side: Side) -> Option<(f64, f64)> {
    // the analyzer starts from the declared bounds, so the inferred bound is
    // never looser, and it is only used when it is strictly tighter
    let (tighter, widened) = match side {
        Side::Lower => (inferred > declared, widen_lower(inferred)),
        Side::Upper => (inferred < declared, widen_upper(inferred)),
    };
    if is_finite_bound(declared) {
        let big_m = match (tighter, side) {
            (false, Side::Lower | Side::Upper) => declared,
            // widening must not make the bound looser than the declared one
            (true, Side::Lower) => widened.max(declared),
            (true, Side::Upper) => widened.min(declared),
        };
        return Some((declared, big_m));
    }
    if !is_finite_bound(widened) {
        return None;
    }
    // a declaration never excludes zero: a positive lower bound found by
    // propagation, or float noise like 5e-17 in place of 0, would make the
    // member impossible to zero for the solver
    let declaration = match side {
        Side::Lower => widened.min(0.0),
        Side::Upper => widened.max(0.0),
    };
    Some((declaration, widened))
}

/// Rewrites the special ordered sets of a model as binaries and linear rows,
/// for the solvers that have no sets of their own.
///
/// The sets are validated with [`validate_sos`], and their members need
/// finite bounds, see [`sos_member_bounds`]. Sets that constrain nothing are
/// dropped. Then:
/// - every member of a type 1 set gets an indicator binary `b`, shared by
///   all the type 1 sets the member is in, with `x <= u * b` and
///   `x >= l * b` (each only when it can bind: `u > 0` and `l < 0`), and the
///   set becomes `sum b <= 1`. A boolean member, or an integer in `[0, 1]`,
///   is its own indicator, so a set of binaries becomes a single row. A
///   member that is always zero is left out.
/// - a type 2 set of `n` members, in the order of their weights, gets one
///   binary `y_k` per pair of adjacent members, with `sum y = 1`, and each
///   member is bounded by the pairs it belongs to: `x_1` within
///   `[l_1, u_1] * y_1`, `x_i` within `[l_i, u_i] * (y_(i-1) + y_i)` and
///   `x_n` within `[l_n, u_n] * y_(n-1)`.
///
/// Here `[l, u]` are the big-M bounds of [`SosMemberBounds`].
///
/// # Returns
/// The model itself when it has no sets, otherwise a model without sets with
/// the same feasible assignments of the original variables. The new binaries
/// are appended after the original variables, named `$sos_bin_0`, `$sos_bin_1`, ...
/// (skipping names already in the model), and the new rows are appended
/// after the original rows, without a name. So the first variables and rows
/// of the lowered model are the original ones, in the same order.
///
/// # Errors
/// The errors of [`sos_member_bounds`].
///
/// # Example
/// ```rust
/// use rooc::{LinearModel, VariableType, lower_sos};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x", VariableType::NonNegativeReal(0.0, 4.0));
/// model.add_variable("y", VariableType::NonNegativeReal(0.0, 4.0));
/// model.add_sos1([(0, 1.0), (1, 2.0)]);
///
/// let lowered = lower_sos(&model).unwrap();
/// assert!(!lowered.has_sos());
/// assert_eq!(lowered.variables(), &["x", "y", "$sos_bin_0", "$sos_bin_1"]);
/// // x <= 4 * $sos_bin_0, y <= 4 * $sos_bin_1, $sos_bin_0 + $sos_bin_1 <= 1
/// assert_eq!(lowered.constraints().len(), 3);
/// ```
pub fn lower_sos(model: &LinearModel) -> Result<Cow<'_, LinearModel>, SolverError> {
    if !model.has_sos() {
        return Ok(Cow::Borrowed(model));
    }
    validate_sos(model)?;
    let bounds = member_bounds(model)?;
    let mut lowered = model.clone();
    let sets = lowered.take_sos_constraints();
    let mut lowering = Lowering {
        model: &mut lowered,
        bounds: &bounds,
        names: FreshNames::new(model.variables()),
        indicators: HashMap::new(),
    };
    for set in sets.iter().filter(|set| set.constrains_anything()) {
        match set.kind() {
            SosKind::Sos1 => lowering.sos1(set),
            SosKind::Sos2 => lowering.sos2(set),
        }
    }
    Ok(Cow::Owned(lowered))
}

/// Names for the binaries added by the lowering that do not clash with the
/// variables of the model.
struct FreshNames {
    taken: HashSet<String>,
    next: usize,
}

impl FreshNames {
    fn new(variables: &[String]) -> Self {
        Self {
            taken: variables.iter().cloned().collect(),
            next: 0,
        }
    }

    fn next(&mut self) -> String {
        loop {
            // not `$sos_<n>`: a solver that takes the model as an LP file
            // keeps only the letters of a name and numbers the repeats, which
            // turned the second variable into `sos2`, a keyword of the format
            let name = format!("$sos_bin_{}", self.next);
            self.next += 1;
            if !self.taken.contains(&name) {
                return name;
            }
        }
    }
}

struct Lowering<'a> {
    model: &'a mut LinearModel,
    bounds: &'a IndexMap<usize, SosMemberBounds>,
    names: FreshNames,
    /// The indicator of each member of a type 1 set, shared between the sets
    indicators: HashMap<usize, usize>,
}

impl Lowering<'_> {
    fn big_m(&self, member: usize) -> SosBounds {
        self.bounds[&member].big_m
    }

    fn is_always_zero(&self, member: usize) -> bool {
        let bounds = self.big_m(member);
        bounds.lower == 0.0 && bounds.upper == 0.0
    }

    fn add_binary(&mut self) -> usize {
        let name = self.names.next();
        self.model.add_variable(&name, VariableType::Boolean);
        self.model.variables().len() - 1
    }

    /// Keeps `member` within its big-M bounds times the sum of `switches`,
    /// which is 0 or 1, so the member is zero unless a switch is on. A row is
    /// only added when it can bind: with `u <= 0` the bounds of the member
    /// already keep it at most `u * switch`, and likewise for `l >= 0`.
    fn link(&mut self, member: usize, switches: &[usize]) {
        let SosBounds { lower, upper } = self.big_m(member);
        let rows = [
            (upper > 0.0, upper, Comparison::LessOrEqual),
            (lower < 0.0, lower, Comparison::GreaterOrEqual),
        ];
        for (needed, bound, comparison) in rows {
            if !needed {
                continue;
            }
            let terms = std::iter::once((member, 1.0))
                .chain(switches.iter().map(|switch| (*switch, -bound)))
                .collect::<Vec<_>>();
            self.model
                .push_constraint(LinearConstraint::new_sparse(terms, comparison, 0.0));
        }
    }

    fn indicator(&mut self, member: usize) -> usize {
        if let Some(indicator) = self.indicators.get(&member) {
            return *indicator;
        }
        let name = &self.model.variables()[member];
        let is_binary = match self.model.domain()[name].get_type() {
            VariableType::Boolean => true,
            VariableType::IntegerRange(lower, upper) => *lower == 0 && *upper == 1,
            VariableType::Real(_, _) | VariableType::NonNegativeReal(_, _) => false,
        };
        let indicator = if is_binary {
            member
        } else {
            let indicator = self.add_binary();
            self.link(member, &[indicator]);
            indicator
        };
        self.indicators.insert(member, indicator);
        indicator
    }

    fn sos1(&mut self, set: &LinearSosConstraint) {
        let live = set
            .indices()
            .iter()
            .copied()
            .filter(|member| !self.is_always_zero(*member))
            .collect::<Vec<_>>();
        // a single member that can be nonzero is always allowed to be
        if live.len() < 2 {
            return;
        }
        let terms = live
            .into_iter()
            .map(|member| (self.indicator(member), 1.0))
            .collect::<Vec<_>>();
        self.model.push_constraint(LinearConstraint::new_sparse(
            terms,
            Comparison::LessOrEqual,
            1.0,
        ));
    }

    fn sos2(&mut self, set: &LinearSosConstraint) {
        let ordered = set
            .ordered_members()
            .into_iter()
            .map(|(member, _)| member)
            .collect::<Vec<_>>();
        let live = ordered
            .iter()
            .filter(|member| !self.is_always_zero(**member))
            .count();
        if live < 2 {
            return;
        }
        // segment k allows the members k and k + 1 to be nonzero. Members
        // that are always zero keep their segments, so they still separate
        // their neighbours.
        let segments = (1..ordered.len())
            .map(|_| self.add_binary())
            .collect::<Vec<_>>();
        self.model.push_constraint(LinearConstraint::new_sparse(
            segments.iter().map(|segment| (*segment, 1.0)),
            Comparison::Equal,
            1.0,
        ));
        for (position, member) in ordered.iter().enumerate() {
            if self.is_always_zero(*member) {
                continue;
            }
            let first = position.saturating_sub(1);
            let last = (position + 1).min(segments.len());
            self.link(*member, &segments[first..last]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::VariableType;

    fn model_with_variables(names: &[&str]) -> LinearModel {
        let mut model = LinearModel::new();
        for name in names {
            model.add_variable(name, VariableType::NonNegativeReal(0.0, 10.0));
        }
        model
    }

    fn invalid(model: &LinearModel) -> (String, String) {
        match validate_sos(model) {
            Err(SolverError::InvalidSpecialOrderedSet { set, reason }) => (set, reason),
            other => panic!("expected an invalid set, got {:?}", other),
        }
    }

    #[test]
    fn well_formed_sets_are_valid() {
        let mut model = model_with_variables(&["x", "y", "z"]);
        model.add_sos1([(0, 1.0), (1, 1.0), (2, 1.0)]);
        model.add_sos2([(2, 0.0), (0, -1.5), (1, 4.0)]);
        model.add_sos1([]);
        model.add_sos2([(0, 1.0), (1, 2.0)]);
        assert!(validate_sos(&model).is_ok());
    }

    #[test]
    fn a_model_without_sets_is_valid() {
        assert!(validate_sos(&model_with_variables(&["x"])).is_ok());
    }

    #[test]
    fn out_of_range_members_are_reported() {
        let mut model = model_with_variables(&["x", "y"]);
        model.add_named_sos(SosKind::Sos1, [(0, 1.0), (5, 2.0)], "pick");
        let (set, reason) = invalid(&model);
        assert_eq!(set, "pick");
        assert!(reason.contains("index 5"), "{reason}");
        assert!(reason.contains("2 variables"), "{reason}");
    }

    #[test]
    fn repeated_members_are_reported_even_in_small_sets() {
        let mut model = model_with_variables(&["x", "y"]);
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        // two members of a type 2 set constrain nothing, but are still checked
        model.add_sos2([(1, 1.0), (1, 2.0)]);
        let (set, reason) = invalid(&model);
        assert_eq!(set, "#2");
        assert!(
            reason.contains("the variable y appears more than once"),
            "{reason}"
        );
    }

    #[test]
    fn the_range_is_checked_before_repeats() {
        let mut model = model_with_variables(&["x"]);
        model.add_sos1([(0, 1.0), (0, 2.0), (3, 3.0)]);
        let (_, reason) = invalid(&model);
        assert!(reason.contains("index 3"), "{reason}");
    }

    #[test]
    fn non_finite_weights_are_reported() {
        let mut model = model_with_variables(&["x", "y"]);
        model.add_sos1([(0, 1.0), (1, f64::NAN)]);
        let (set, reason) = invalid(&model);
        assert_eq!(set, "#1");
        assert!(reason.contains("the weight of y is NaN"), "{reason}");

        let mut model = model_with_variables(&["x", "y"]);
        model.add_sos2([(0, f64::INFINITY), (1, 1.0)]);
        let (_, reason) = invalid(&model);
        assert!(reason.contains("the weight of x is inf"), "{reason}");
    }

    #[test]
    fn repeated_weights_are_reported_in_type_2_sets_only() {
        let mut model = model_with_variables(&["x", "y", "z"]);
        model.add_named_sos(SosKind::Sos2, [(0, 1.0), (1, 3.0), (2, 1.0)], "curve");
        let (set, reason) = invalid(&model);
        assert_eq!(set, "curve");
        assert!(
            reason.contains("the variables x and z have the same weight 1"),
            "{reason}"
        );

        let mut model = model_with_variables(&["x", "y", "z"]);
        model.add_sos1([(0, 1.0), (1, 3.0), (2, 1.0)]);
        assert!(validate_sos(&model).is_ok());
    }

    #[test]
    fn rejecting_reports_malformed_sets_first() {
        let mut model = model_with_variables(&["x", "y"]);
        assert!(reject_sos(&model, "test").is_ok());

        model.add_sos1([(0, 1.0), (1, 2.0)]);
        assert!(matches!(
            reject_sos(&model, "test"),
            Err(SolverError::UnsupportedSpecialOrderedSets { solver }) if solver == "test"
        ));

        model.add_sos1([(0, 1.0), (0, 2.0)]);
        assert!(matches!(
            reject_sos(&model, "test"),
            Err(SolverError::InvalidSpecialOrderedSet { .. })
        ));
    }
}
