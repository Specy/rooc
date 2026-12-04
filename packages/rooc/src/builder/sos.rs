//! Special ordered sets for the builder.

use super::expr::Var;
use crate::math::SosKind;
use crate::parser::model_transformer::SosConstraint;

/// A special ordered set declared on a [`ModelBuilder`](crate::ModelBuilder)
/// with [`with_sos`](crate::ModelBuilder::with_sos).
///
/// In a type 1 set at most one member is nonzero. In a type 2 set at most two
/// members are nonzero, and they are adjacent in the order of their weights.
/// Build one with [`sos1`] or [`sos2`].
///
/// A malformed set, with a repeated member or two members of a type 2 set
/// with the same weight, is reported when the model is linearized or solved.
#[derive(Debug, Clone, PartialEq)]
pub struct BuilderSos {
    /// Name of the set, empty for an unnamed one
    pub name: String,
    /// Whether this is a type 1 or a type 2 set
    pub kind: SosKind,
    /// The members with their weights, in the order they were given
    pub members: Vec<(Var, f64)>,
}

impl BuilderSos {
    /// Creates a set of the given kind, see [`sos1`] and [`sos2`] for how the
    /// members are weighted.
    pub fn new<M: IntoSosMember>(kind: SosKind, members: impl IntoIterator<Item = M>) -> Self {
        let members = members
            .into_iter()
            .enumerate()
            .map(|(i, member)| {
                let (var, weight) = member.into_sos_member();
                (var, weight.unwrap_or((i + 1) as f64))
            })
            .collect();
        Self {
            name: String::new(),
            kind,
            members,
        }
    }

    /// Names the set, returning it for chaining.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub(crate) fn to_sos_constraint(&self, names: &[String]) -> SosConstraint {
        let members = self
            .members
            .iter()
            .map(|(var, weight)| (names[var.index].clone(), *weight))
            .collect();
        SosConstraint::new(self.name.clone(), self.kind, members)
    }
}

/// A member of a special ordered set: a bare variable, weighted by its
/// position, or a `(variable, weight)` pair.
///
/// All the members passed to [`sos1`] or [`sos2`] have the same type, so a
/// set is either all bare or all weighted, as in the language.
pub trait IntoSosMember {
    /// The variable and its weight, `None` when it is weighted by position.
    fn into_sos_member(self) -> (Var, Option<f64>);
}

impl IntoSosMember for Var {
    fn into_sos_member(self) -> (Var, Option<f64>) {
        (self, None)
    }
}

impl IntoSosMember for &Var {
    fn into_sos_member(self) -> (Var, Option<f64>) {
        (*self, None)
    }
}

impl IntoSosMember for (Var, f64) {
    fn into_sos_member(self) -> (Var, Option<f64>) {
        (self.0, Some(self.1))
    }
}

impl IntoSosMember for &(Var, f64) {
    fn into_sos_member(self) -> (Var, Option<f64>) {
        (self.0, Some(self.1))
    }
}

impl IntoSosMember for (Var, i32) {
    fn into_sos_member(self) -> (Var, Option<f64>) {
        (self.0, Some(self.1 as f64))
    }
}

/// A type 1 special ordered set: at most one of its members is nonzero.
///
/// The members are bare variables, weighted 1, 2, ... in the order they are
/// given, or `(variable, weight)` pairs.
///
/// # Example
/// ```
/// use rooc::{Auto, ModelBuilder, sos1, vars};
///
/// let mut model = ModelBuilder::new();
/// vars! { model =>
///     x: real(0.0, 3.0);
///     y: real(0.0, 2.0);
///     z: real(0.0, 1.0);
/// };
/// let solution = model
///     .maximize(x + y + z)
///     .with_sos(sos1([x, y, z]).named("pick"))
///     .solve_with(Auto)
///     .unwrap()
///     .into_solution()
///     .unwrap();
/// assert_eq!(solution.value(), 3.0);
/// ```
pub fn sos1<M: IntoSosMember>(members: impl IntoIterator<Item = M>) -> BuilderSos {
    BuilderSos::new(SosKind::Sos1, members)
}

/// A type 2 special ordered set: at most two of its members are nonzero, and
/// they are adjacent in the order of their weights.
///
/// The members are bare variables, weighted 1, 2, ... in the order they are
/// given, or `(variable, weight)` pairs. The weights of a type 2 set must be
/// distinct.
///
/// # Example
/// The piecewise-linear function through the points `(0, 0)`, `(1, 2)` and
/// `(2, 1)`, evaluated at `x = 1.5`. Without the set, the weights `l0` and
/// `l2` could mix the first and last point and give 0.75 instead of 1.5.
/// ```
/// use rooc::{Auto, ModelBuilder, constraint, sos2, vars};
///
/// let mut model = ModelBuilder::new();
/// vars! { model =>
///     l0: nonneg(0.0, 1.0);
///     l1: nonneg(0.0, 1.0);
///     l2: nonneg(0.0, 1.0);
/// };
/// let solution = model
///     .minimize(2.0 * l1 + 1.0 * l2)
///     .with(constraint!(l0 + l1 + l2 == 1.0))
///     .with(constraint!(1.0 * l1 + 2.0 * l2 == 1.5))
///     .with_sos(sos2([(l0, 0.0), (l1, 1.0), (l2, 2.0)]).named("pw"))
///     .solve_with(Auto)
///     .unwrap()
///     .into_solution()
///     .unwrap();
/// assert!((solution.value() - 1.5).abs() < 1e-9);
/// ```
pub fn sos2<M: IntoSosMember>(members: impl IntoIterator<Item = M>) -> BuilderSos {
    BuilderSos::new(SosKind::Sos2, members)
}
