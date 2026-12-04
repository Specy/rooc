//! Checks on the special ordered sets of a [`LinearModel`].

use crate::math::SosKind;
use crate::solvers::SolverError;
use crate::transformers::linear_model::{LinearModel, LinearSosConstraint};
use std::collections::HashSet;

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
