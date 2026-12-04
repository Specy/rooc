//! Recognizes special ordered sets that a [`LinearModel`] writes out with
//! binary variables and rows instead of declaring them.
//!
//! The detection only reads the rows, the domains and the objective of the
//! model: it never solves anything, never changes the model, and its cost is
//! linear in the number of nonzero coefficients. Each recognized set is
//! returned as a [`SosHint`], which names the variables and the rows involved
//! and explains, for a user, what was recognized and how it could be written.
//!
//! [`sos_warnings`] resolves the hints against their model into
//! [`SosWarning`] values, with the names of the variables and rows and the
//! source statements the rows were compiled from, for an editor to show.

use crate::math::{Comparison, SosKind, VariableType};
#[allow(unused_imports)]
use crate::prelude::*;
use crate::transformers::linear_model::{LinearConstraint, LinearModel};
use crate::utils::InputSpan;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Relative margin by which the two smallest coefficients of an at-most-one
/// row must exceed its right-hand side. It is measured against the largest
/// of 1, the right-hand side and that sum.
///
/// A solver accepts a row violated by up to its feasibility tolerance (1e-7
/// in microlp), and an integer variable within its integrality tolerance
/// (1e-6) of a whole number, so two members at `1 - 1e-6` could satisfy a
/// row whose bound sits just under the sum of their coefficients. The margin
/// keeps such rows out, so a row is only read as at-most-one when it is one
/// for the solver too.
const AT_MOST_ONE_MARGIN: f64 = 1e-5;

/// Relative tolerance for coefficients that must be equal, and for a
/// right-hand side that must be zero.
const COEFFICIENT_TOLERANCE: f64 = 1e-9;

/// The way a model writes out a special ordered set with binaries and rows.
///
/// Both patterns are built on a row that lets at most one of its binaries be
/// on, such as `b_1 + b_2 + b_3 <= 1` or `2a + 2b = 2`: every coefficient is
/// positive (after moving to `<=` form) and the two smallest add up to more
/// than the right-hand side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "type")]
pub enum SosPattern {
    /// Variables `x_i` that are each forced to zero by a binary `b_i`, through
    /// rows `x_i <= U_i * b_i`, where a row lets at most one of the `b_i` be
    /// on. The `x_i` form a type 1 set, which could replace the binaries.
    ///
    /// The binaries appear nowhere else, not even in the objective, so the
    /// rewrite keeps the meaning of the model. Its rows are the at-most-one
    /// row over the binaries, followed by the row that links each `x_i`, in
    /// the order of the members.
    IndicatorBounded,
    /// Continuous variables `l_1..l_n` with `l_1 + ... + l_n = 1`, and
    /// binaries `y_1..y_{n-1}` with `y_1 + ... + y_{n-1} = 1` that allow only
    /// two neighbouring `l` to be nonzero: `l_1 <= y_1`,
    /// `l_i <= y_{i-1} + y_i` and `l_n <= y_{n-1}`. This is the binary
    /// formulation of a piecewise-linear function, and the `l_i` form a type
    /// 2 set, in the order of the chain, which could replace the binaries.
    ///
    /// The binaries appear nowhere else, not even in the objective. Its rows
    /// are the row over the `l_i`, the row over the binaries, and the row
    /// that links each `l_i`, in the order of the members.
    ConvexCombination,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(typescript_custom_section))]
#[allow(non_upper_case_globals)]
#[cfg(target_arch = "wasm32")]
const ISosWarning: &'static str = r#"
export type SerializedSosPattern = {
    type: "IndicatorBounded" | "ConvexCombination"
}

/**
 * A row of a SerializedSosWarning: its position in the constraints of the
 * linear model, its name (empty when it has none) and the source statement it
 * was compiled from. The span is absent for a row of the objective, a row
 * added by a transformation, and every row of a model that did not come
 * straight out of the compiler (built in code, or read back from JSON).
 */
export type SerializedSosWarningRow = {
    index: number,
    name: string,
    span?: InputSpan
}

/**
 * A special ordered set that a linear model writes out with binaries and
 * rows, which could be declared as a sos1 / sos2 instead. variables are the
 * member names in the order of the set, rows follow the layout of the
 * pattern, spans are the distinct source statements of the rows in order of
 * first appearance (empty without source).
 */
export type SerializedSosWarning = {
    kind: SerializedSosKind,
    pattern: SerializedSosPattern,
    message: string,
    variables: string[],
    rows: SerializedSosWarningRow[],
    spans: InputSpan[]
}
"#;

/// A special ordered set that a model states through its rows, found by
/// [`detect_sos`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SosHint {
    kind: SosKind,
    pattern: SosPattern,
    variables: Vec<usize>,
    rows: Vec<usize>,
}

impl SosHint {
    /// Returns the type of the set.
    pub fn kind(&self) -> SosKind {
        self.kind
    }

    /// Returns the pattern the set was recognized from.
    pub fn pattern(&self) -> SosPattern {
        self.pattern
    }

    /// Returns the members of the set, as indexes in
    /// [`LinearModel::variables`], in the order of the set: the order of the
    /// one-hot row for [`SosPattern::IndicatorBounded`], the order of the
    /// chain for [`SosPattern::ConvexCombination`].
    pub fn variables(&self) -> &[usize] {
        &self.variables
    }

    /// Returns the rows that form the pattern, as indexes in
    /// [`LinearModel::constraints`]. [`SosPattern`] documents their order.
    pub fn rows(&self) -> &[usize] {
        &self.rows
    }

    /// Describes the hint for a user: what was recognized, in which rows,
    /// and how the set can be written in the source. `model` must be the
    /// model the hint was found in.
    pub fn message(&self, model: &LinearModel) -> String {
        let members = variable_list(model, &self.variables);
        let declaration = format!("{} {{ {} }}", self.kind, members);
        match self.pattern {
            SosPattern::IndicatorBounded => {
                let (at_most_one, links) = self.rows.split_at(1.min(self.rows.len()));
                let binaries = row_variables(model, at_most_one);
                format!(
                    "The binaries {} only force {} to zero (constraints {}), and constraint {} lets \
                     at most one of them be 1. The variables can be declared as `{}` instead, \
                     without these binaries and constraints, as long as each keeps a finite upper \
                     bound.",
                    binaries,
                    members,
                    row_list(model, links),
                    row_list(model, at_most_one),
                    declaration
                )
            }
            SosPattern::ConvexCombination => {
                let (sums, links) = self.rows.split_at(2.min(self.rows.len()));
                let (combination, selection) = sums.split_at(1.min(sums.len()));
                let binaries = row_variables(model, selection);
                format!(
                    "The binaries {} only let two neighbours among {} be nonzero (constraints {} \
                     and {}), and constraint {} makes them a convex combination. The variables \
                     can be declared as `{}` instead, without these binaries and constraints.",
                    binaries,
                    members,
                    row_list(model, links),
                    row_list(model, selection),
                    row_list(model, combination),
                    declaration
                )
            }
        }
    }
}

/// A [`SosHint`] resolved against the model it was found in, so it can be
/// read, or sent to JavaScript, without the model. See [`sos_warnings`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SosWarning {
    /// The type of the set
    pub kind: SosKind,
    /// The pattern the set was recognized from
    pub pattern: SosPattern,
    /// The explanation for the user, see [`SosHint::message`]
    pub message: String,
    /// The names of the members, in the order of the set
    pub variables: Vec<String>,
    /// The rows that form the pattern, in the order [`SosPattern`] documents
    pub rows: Vec<SosWarningRow>,
    /// The distinct source statements of the rows, in order of first
    /// appearance in [`Self::rows`]. Empty for a model that was not compiled
    /// from source.
    pub spans: Vec<InputSpan>,
}

/// A row of a [`SosWarning`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SosWarningRow {
    /// The position of the row in [`LinearModel::constraints`]
    pub index: usize,
    /// The name of the row, empty when it has none
    pub name: String,
    /// The source statement the row was compiled from, see
    /// [`LinearConstraint::source_span`]
    pub span: Option<InputSpan>,
}

impl SosHint {
    /// Resolves the hint against `model`, which must be the model the hint
    /// was found in.
    pub fn to_warning(&self, model: &LinearModel) -> SosWarning {
        let rows = self
            .rows
            .iter()
            .map(|index| {
                let row = model.constraints().get(*index);
                SosWarningRow {
                    index: *index,
                    name: row.map(|row| row.name()).unwrap_or_default(),
                    span: row.and_then(|row| row.source_span().cloned()),
                }
            })
            .collect::<Vec<_>>();
        let mut spans: Vec<InputSpan> = Vec::new();
        for span in rows.iter().filter_map(|row| row.span.as_ref()) {
            if !spans.contains(span) {
                spans.push(span.clone());
            }
        }
        SosWarning {
            kind: self.kind,
            pattern: self.pattern,
            message: self.message(model),
            variables: self
                .variables
                .iter()
                .map(|index| variable_name(model, *index))
                .collect(),
            rows,
            spans,
        }
    }
}

/// The sets that the model writes out with binaries and rows, and that could
/// be declared as `sos1` / `sos2` instead, as warnings for the user: the
/// hints of [`detect_sos`] resolved against the model.
///
/// The warnings are ordered by the position of their first span in the
/// source, those without spans last, then by their first row. Spans exist
/// only on a model that came straight out of the compiler: a model made by
/// the builder or read back from JSON yields warnings without spans, which
/// still name their rows by index and name.
///
/// # Example
/// ```rust
/// use indexmap::IndexMap;
/// use rooc::{Linearizer, RoocParser, SosPattern, sos_warnings};
///
/// let source = "max x + y
/// s.t.
///     link_x: x <= 4 * b
///     link_y: y <= 4 * c
///     pick: b + c <= 1
/// define
///     x, y as NonNegativeReal
///     b, c as Boolean";
/// let model = RoocParser::new(source.to_string())
///     .parse_and_transform(vec![], &IndexMap::new())
///     .unwrap();
/// let warnings = sos_warnings(&Linearizer::linearize(model).unwrap());
/// assert_eq!(warnings.len(), 1);
/// assert_eq!(warnings[0].pattern, SosPattern::IndicatorBounded);
/// assert_eq!(warnings[0].variables, ["x", "y"]);
/// assert_eq!(warnings[0].rows[0].name, "pick");
/// let lines = warnings[0].spans.iter().map(|span| span.start_line).collect::<Vec<_>>();
/// assert_eq!(lines, [5, 3, 4]);
/// assert!(warnings[0].message.contains("`sos1 { x, y }`"));
/// ```
pub fn sos_warnings(model: &LinearModel) -> Vec<SosWarning> {
    let mut warnings = detect_sos(model)
        .iter()
        .map(|hint| hint.to_warning(model))
        .collect::<Vec<_>>();
    warnings.sort_by_key(|warning| {
        let span = warning.spans.first();
        (
            span.is_none(),
            span.map(|span| (span.start, span.len)),
            warning.rows.first().map(|row| row.index),
        )
    });
    warnings
}

/// Finds the special ordered sets that the model writes out with binaries and
/// rows instead of declaring them, see [`SosPattern`] for the patterns
/// recognized.
///
/// A set that the model already declares, with the same type and the same
/// members, is not reported. Sets that share some members are all reported.
/// The hints come in the order of the patterns in [`SosPattern`], then of
/// their first row.
///
/// Rows with a strict comparison, a non-finite coefficient or a variable the
/// model does not have are ignored.
///
/// # Example
/// ```rust
/// use rooc::{Comparison, LinearModel, SosKind, SosPattern, VariableType, detect_sos};
///
/// let mut model = LinearModel::new();
/// model.add_variable("x", VariableType::NonNegativeReal(0.0, 4.0));
/// model.add_variable("y", VariableType::NonNegativeReal(0.0, 4.0));
/// model.add_variable("b", VariableType::Boolean);
/// model.add_variable("c", VariableType::Boolean);
/// // x <= 4b, y <= 4c, and at most one of b, c
/// model.add_named_constraint(vec![1.0, 0.0, -4.0], Comparison::LessOrEqual, 0.0, "link_x");
/// model.add_named_constraint(vec![0.0, 1.0, 0.0, -4.0], Comparison::LessOrEqual, 0.0, "link_y");
/// model.add_named_constraint(vec![0.0, 0.0, 1.0, 1.0], Comparison::LessOrEqual, 1.0, "pick");
///
/// let hints = detect_sos(&model);
/// assert_eq!(hints.len(), 1);
/// assert_eq!(hints[0].kind(), SosKind::Sos1);
/// assert_eq!(hints[0].pattern(), SosPattern::IndicatorBounded);
/// assert_eq!(hints[0].variables(), &[0, 1]);
/// assert_eq!(hints[0].rows(), &[2, 0, 1]);
/// assert!(hints[0].message(&model).contains("sos1 { x, y }"));
/// ```
pub fn detect_sos(model: &LinearModel) -> Vec<SosHint> {
    let context = Context::new(model);
    let at_most_one = context.at_most_one_rows();
    let declared = model
        .sos_constraints()
        .iter()
        .map(|set| set_key(set.kind(), set.indices()))
        .collect::<HashSet<_>>();
    context
        .indicator_bounded(&at_most_one)
        .into_iter()
        .chain(context.convex_combinations(&at_most_one))
        .filter(|hint| !declared.contains(&set_key(hint.kind, &hint.variables)))
        .collect()
}

/// The facts about the variables the patterns need, read once.
struct Context<'a> {
    model: &'a LinearModel,
    /// The type of each variable, `None` when the model has no domain for it
    types: Vec<Option<VariableType>>,
    /// The number of rows each variable appears in
    occurrences: Vec<usize>,
}

/// A row in `<=` form (or `=`) whose coefficients are all positive.
struct PositiveRow {
    row: usize,
    terms: Vec<(usize, f64)>,
    rhs: f64,
    equality: bool,
}

impl PositiveRow {
    /// Whether the row, over binaries, lets each of them be 1 alone, and
    /// forces one to be 1 when it is an equality.
    fn allows_each_alone(&self) -> bool {
        self.terms.iter().all(|(_, coefficient)| {
            if self.equality {
                approx_eq(*coefficient, self.rhs)
            } else {
                *coefficient <= self.rhs + tolerance(self.rhs)
            }
        })
    }
}

/// A row `x <= U * b`, `U > 0`, in any orientation.
struct Link {
    row: usize,
    variable: usize,
    indicators: Vec<usize>,
}

impl<'a> Context<'a> {
    fn new(model: &'a LinearModel) -> Self {
        let types = model
            .variables()
            .iter()
            .map(|name| model.domain().get(name).map(|domain| *domain.get_type()))
            .collect::<Vec<_>>();
        let mut occurrences = vec![0; types.len()];
        for row in model.constraints() {
            if is_well_formed(row, types.len()) {
                for index in row.indices() {
                    occurrences[*index] += 1;
                }
            }
        }
        Context {
            model,
            types,
            occurrences,
        }
    }

    fn rows(&self) -> impl Iterator<Item = (usize, &'a LinearConstraint)> + '_ {
        let variables = self.types.len();
        self.model
            .constraints()
            .iter()
            .enumerate()
            .filter(move |(_, row)| is_well_formed(row, variables))
    }

    fn is_non_negative_integer(&self, index: usize) -> bool {
        match self.types[index] {
            Some(VariableType::Boolean) => true,
            Some(VariableType::IntegerRange(lower, _)) => lower >= 0,
            Some(VariableType::Real(_, _)) | Some(VariableType::NonNegativeReal(_, _)) => false,
            None => false,
        }
    }

    fn is_binary(&self, index: usize) -> bool {
        match self.types[index] {
            Some(VariableType::Boolean) => true,
            Some(VariableType::IntegerRange(lower, upper)) => lower == 0 && upper == 1,
            Some(VariableType::Real(_, _)) | Some(VariableType::NonNegativeReal(_, _)) => false,
            None => false,
        }
    }

    fn is_non_negative(&self, index: usize) -> bool {
        match self.types[index] {
            Some(VariableType::Boolean) => true,
            Some(VariableType::IntegerRange(lower, _)) => lower >= 0,
            Some(VariableType::Real(lower, _)) | Some(VariableType::NonNegativeReal(lower, _)) => {
                lower >= 0.0
            }
            None => false,
        }
    }

    fn is_non_negative_continuous(&self, index: usize) -> bool {
        match self.types[index] {
            Some(VariableType::Real(lower, _)) | Some(VariableType::NonNegativeReal(lower, _)) => {
                lower >= 0.0
            }
            Some(VariableType::Boolean) | Some(VariableType::IntegerRange(_, _)) => false,
            None => false,
        }
    }

    /// Whether the binary only appears in the rows of the pattern, and not
    /// in the objective, so the pattern can replace it.
    fn is_private_binary(&self, index: usize, rows: usize) -> bool {
        self.is_binary(index)
            && self.occurrences[index] == rows
            && self.model.objective().get(index).copied().unwrap_or(0.0) == 0.0
    }

    /// The rows that let at most one of their variables be nonzero, in
    /// order, which both patterns start from: every variable is a
    /// non-negative integer or boolean, so a nonzero one is at least 1, and
    /// the two smallest coefficients add up to more than the right-hand side.
    /// Keyed on the type, never on bounds, so a convex combination of
    /// continuous variables is never one.
    fn at_most_one_rows(&self) -> Vec<PositiveRow> {
        self.rows()
            .filter_map(|(row_index, row)| self.at_most_one_row(row_index, row))
            .collect()
    }

    fn at_most_one_row(&self, row_index: usize, row: &LinearConstraint) -> Option<PositiveRow> {
        if row.indices().len() < 2 {
            return None;
        }
        let positive = positive_form(row_index, row)?;
        if !positive
            .terms
            .iter()
            .all(|(index, _)| self.is_non_negative_integer(*index))
        {
            return None;
        }
        // a nonzero member is at least 1, so no two members can be nonzero
        // together when the two smallest coefficients exceed the bound
        let (mut smallest, mut second) = (f64::INFINITY, f64::INFINITY);
        for (_, coefficient) in &positive.terms {
            if *coefficient < smallest {
                second = smallest;
                smallest = *coefficient;
            } else if *coefficient < second {
                second = *coefficient;
            }
        }
        let pair = smallest + second;
        let margin = AT_MOST_ONE_MARGIN * 1f64.max(positive.rhs.abs()).max(pair);
        (pair > positive.rhs + margin).then_some(positive)
    }

    /// The rows `x <= U * (b_1 + ... + b_k)` with `U > 0`, `x` non-negative
    /// and the `b` binaries, keyed by `x`. A variable linked by more than one
    /// such row maps to `None`.
    fn links(&self, max_indicators: usize) -> HashMap<usize, Option<Link>> {
        let mut links: HashMap<usize, Option<Link>> = HashMap::new();
        for (row_index, row) in self.rows() {
            let Some(link) = self.link(row_index, row, max_indicators) else {
                continue;
            };
            links
                .entry(link.variable)
                .and_modify(|existing| *existing = None)
                .or_insert(Some(link));
        }
        links
    }

    fn link(
        &self,
        row_index: usize,
        row: &LinearConstraint,
        max_indicators: usize,
    ) -> Option<Link> {
        let terms = row.indices().len();
        if terms < 2 || terms > max_indicators + 1 {
            return None;
        }
        let sign = match row.constraint_type() {
            Comparison::LessOrEqual => 1.0,
            Comparison::GreaterOrEqual => -1.0,
            Comparison::Equal | Comparison::Less | Comparison::Greater => return None,
        };
        if row.rhs().abs() > COEFFICIENT_TOLERANCE {
            return None;
        }
        let mut variable = None;
        let mut scale = 0.0;
        for (index, coefficient) in row.terms() {
            if coefficient * sign > 0.0 {
                if variable.is_some() {
                    return None;
                }
                variable = Some(index);
                scale = coefficient * sign;
            }
        }
        let variable = variable?;
        if !self.is_non_negative(variable) {
            return None;
        }
        let indicators = row
            .terms()
            .filter(|(index, _)| *index != variable)
            .map(|(index, coefficient)| (index, coefficient * sign))
            .collect::<Vec<_>>();
        if !indicators.iter().all(|(index, _)| self.is_binary(*index)) {
            return None;
        }
        // with several binaries the bound of each must be the same, as in
        // `l <= y_1 + y_2`; a single one may scale it, as in `x <= 8 b`
        if indicators.len() > 1
            && !indicators
                .iter()
                .all(|(_, coefficient)| approx_eq(-*coefficient, scale))
        {
            return None;
        }
        Some(Link {
            row: row_index,
            variable,
            indicators: indicators.into_iter().map(|(index, _)| index).collect(),
        })
    }

    /// The hints of [`SosPattern::IndicatorBounded`].
    fn indicator_bounded(&self, at_most_one: &[PositiveRow]) -> Vec<SosHint> {
        let links = self.links(1);
        let mut link_of_indicator: HashMap<usize, &Link> = HashMap::new();
        for link in links.values().flatten() {
            link_of_indicator.insert(link.indicators[0], link);
        }
        let mut hints = Vec::new();
        for row in at_most_one {
            if !row.allows_each_alone() {
                continue;
            }
            let mut variables = Vec::with_capacity(row.terms.len());
            let mut rows = vec![row.row];
            for (indicator, _) in &row.terms {
                // the binary is in this row and in its link, nowhere else
                if !self.is_private_binary(*indicator, 2) {
                    break;
                }
                let Some(link) = link_of_indicator.get(indicator) else {
                    break;
                };
                variables.push(link.variable);
                rows.push(link.row);
            }
            if variables.len() != row.terms.len() {
                continue;
            }
            let members = variables.iter().collect::<HashSet<_>>();
            if members.len() != variables.len()
                || row.terms.iter().any(|(index, _)| members.contains(index))
            {
                continue;
            }
            hints.push(SosHint {
                kind: SosKind::Sos1,
                pattern: SosPattern::IndicatorBounded,
                variables,
                rows,
            });
        }
        hints
    }

    /// The hints of [`SosPattern::ConvexCombination`].
    fn convex_combinations(&self, at_most_one: &[PositiveRow]) -> Vec<SosHint> {
        // the rows `y_1 + ... + y_k = 1` over binaries, keyed by each binary
        let mut selection_of: HashMap<usize, &PositiveRow> = HashMap::new();
        for row in at_most_one {
            if row.equality
                && row.allows_each_alone()
                && row.terms.iter().all(|(index, _)| self.is_binary(*index))
            {
                for (index, _) in &row.terms {
                    selection_of.insert(*index, row);
                }
            }
        }
        if selection_of.is_empty() {
            return Vec::new();
        }
        let links = self.links(2);
        let mut hints = Vec::new();
        for (row_index, row) in self.rows() {
            if let Some(hint) = self.convex_combination(row_index, row, &selection_of, &links) {
                hints.push(hint);
            }
        }
        hints
    }

    fn convex_combination(
        &self,
        row_index: usize,
        row: &LinearConstraint,
        selection_of: &HashMap<usize, &PositiveRow>,
        links: &HashMap<usize, Option<Link>>,
    ) -> Option<SosHint> {
        let n = row.indices().len();
        if n < SosKind::Sos2.min_members() || !matches!(row.constraint_type(), Comparison::Equal) {
            return None;
        }
        // l_1 + ... + l_n = 1, possibly scaled
        let combination = positive_form(row_index, row)?;
        let scale = combination.terms[0].1;
        if !combination.terms.iter().all(|(index, coefficient)| {
            approx_eq(*coefficient, scale) && self.is_non_negative_continuous(*index)
        }) || !approx_eq(combination.rhs, scale)
        {
            return None;
        }
        let members = combination
            .terms
            .iter()
            .map(|(index, _)| {
                let link = links.get(index)?.as_ref()?;
                // l_i <= y, the bound is 1 in the units of the combination
                let scale = self.model.constraints()[link.row].coefficient(*index).abs();
                let unit = self.model.constraints()[link.row]
                    .coefficient(link.indicators[0])
                    .abs();
                approx_eq(scale, unit).then_some(link)
            })
            .collect::<Option<Vec<&Link>>>()?;
        let selection = *selection_of.get(&members[0].indicators[0])?;
        if selection.terms.len() != n - 1 {
            return None;
        }
        // which members each binary lets be nonzero
        let mut members_of: HashMap<usize, Vec<usize>> = HashMap::with_capacity(n - 1);
        for (position, link) in members.iter().enumerate() {
            for indicator in &link.indicators {
                if !std::ptr::eq(*selection_of.get(indicator)?, selection) {
                    return None;
                }
                members_of.entry(*indicator).or_default().push(position);
            }
        }
        // each binary is in the selection row and in the links of two
        // neighbours, nowhere else
        if members_of.len() != n - 1
            || members_of
                .iter()
                .any(|(indicator, of)| of.len() != 2 || !self.is_private_binary(*indicator, 3))
        {
            return None;
        }
        // walk the chain from its first end: l_1 -> y_1 -> l_2 -> y_2 -> ...
        let start = members.iter().position(|link| link.indicators.len() == 1)?;
        let mut order = Vec::with_capacity(n);
        let mut visited = vec![false; n];
        let mut current = start;
        let mut previous_indicator = None;
        loop {
            if visited[current] {
                return None;
            }
            visited[current] = true;
            order.push(current);
            let next_indicator = members[current]
                .indicators
                .iter()
                .find(|indicator| Some(**indicator) != previous_indicator);
            let Some(next_indicator) = next_indicator else {
                break;
            };
            let of = &members_of[next_indicator];
            current = if of[0] == current { of[1] } else { of[0] };
            previous_indicator = Some(*next_indicator);
        }
        if order.len() != n {
            return None;
        }
        let mut rows = vec![row_index, selection.row];
        rows.extend(order.iter().map(|position| members[*position].row));
        Some(SosHint {
            kind: SosKind::Sos2,
            pattern: SosPattern::ConvexCombination,
            variables: order
                .iter()
                .map(|position| combination.terms[*position].0)
                .collect(),
            rows,
        })
    }
}

/// Identifies a set by its type and its members, in any order.
fn set_key(kind: SosKind, members: &[usize]) -> (SosKind, Vec<usize>) {
    let mut members = members.to_vec();
    members.sort_unstable();
    members.dedup();
    (kind, members)
}

/// Whether the row can be read safely: finite numbers, variables the model
/// has, each at most once.
fn is_well_formed(row: &LinearConstraint, variables: usize) -> bool {
    row.rhs().is_finite()
        && row.values().iter().all(|value| value.is_finite())
        && row.indices().iter().all(|index| *index < variables)
        && row.indices().windows(2).all(|pair| pair[0] < pair[1])
}

/// The row in `<=` form (an equality keeps its `=`), multiplied by -1 if
/// needed so that every coefficient is positive. `None` when the signs are
/// mixed, or for a strict comparison.
fn positive_form(row_index: usize, row: &LinearConstraint) -> Option<PositiveRow> {
    let (signs, equality): (&[f64], bool) = match row.constraint_type() {
        Comparison::LessOrEqual => (&[1.0], false),
        Comparison::GreaterOrEqual => (&[-1.0], false),
        Comparison::Equal => (&[1.0, -1.0], true),
        Comparison::Less | Comparison::Greater => (&[], false),
    };
    let sign = signs
        .iter()
        .copied()
        .find(|sign| row.values().iter().all(|value| value * sign > 0.0))?;
    Some(PositiveRow {
        row: row_index,
        terms: row
            .terms()
            .map(|(index, value)| (index, value * sign))
            .collect(),
        rhs: row.rhs() * sign,
        equality,
    })
}

fn tolerance(value: f64) -> f64 {
    COEFFICIENT_TOLERANCE * 1f64.max(value.abs())
}

fn approx_eq(a: f64, b: f64) -> bool {
    (a - b).abs() <= COEFFICIENT_TOLERANCE * 1f64.max(a.abs()).max(b.abs())
}

fn variable_name(model: &LinearModel, index: usize) -> String {
    model
        .variables()
        .get(index)
        .cloned()
        .unwrap_or_else(|| format!("#{index}"))
}

fn variable_list(model: &LinearModel, variables: &[usize]) -> String {
    variables
        .iter()
        .map(|index| variable_name(model, *index))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The variables of the given rows, in row order.
fn row_variables(model: &LinearModel, rows: &[usize]) -> String {
    let variables = rows
        .iter()
        .filter_map(|row| model.constraints().get(*row))
        .flat_map(|row| row.indices().iter().copied())
        .collect::<Vec<_>>();
    variable_list(model, &variables)
}

/// How a row is named in a message: its name in quotes, or `#n` for the n-th
/// row of the model when it has none or the name is an internal one. An
/// editor user does not see the rows of the linear model, so `#n` is followed
/// by the line of the source statement when the row has one.
fn row_label(model: &LinearModel, row: usize) -> String {
    match model
        .constraints()
        .get(row)
        .map(|row| (row.name(), row.source_span()))
    {
        Some((name, _)) if !name.is_empty() && !name.starts_with("__") => format!("\"{name}\""),
        Some((_, Some(span))) => format!("#{} (line {})", row + 1, span.start_line),
        Some((_, None)) | None => format!("#{}", row + 1),
    }
}

fn row_list(model: &LinearModel, rows: &[usize]) -> String {
    rows.iter()
        .map(|row| row_label(model, *row))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The at-most-one rows that both patterns are built on.
#[cfg(test)]
mod at_most_one_tests {
    use super::*;
    use crate::math::OptimizationType;
    use indexmap::IndexMap;

    /// A model with the given variables, maximizing their sum.
    fn model_with(variables: &[(&str, VariableType)]) -> LinearModel {
        let mut model = LinearModel::new();
        for (name, domain) in variables {
            model.add_variable(name, *domain);
        }
        model.set_objective(vec![1.0; variables.len()], OptimizationType::Max);
        model
    }

    fn binaries(names: &[&str]) -> LinearModel {
        let variables = names
            .iter()
            .map(|name| (*name, VariableType::Boolean))
            .collect::<Vec<_>>();
        model_with(&variables)
    }

    fn linearize(source: &str) -> LinearModel {
        let model = crate::RoocParser::new(source.to_string())
            .parse_and_transform(vec![], &IndexMap::new())
            .unwrap();
        crate::Linearizer::linearize(model).unwrap()
    }

    /// The at-most-one rows of the model, as (members by name, row).
    fn at_most_one(model: &LinearModel) -> Vec<(Vec<&str>, usize)> {
        Context::new(model)
            .at_most_one_rows()
            .iter()
            .map(|row| {
                let members = row
                    .terms
                    .iter()
                    .map(|(index, _)| model.variables()[*index].as_str())
                    .collect();
                (members, row.row)
            })
            .collect()
    }

    #[test]
    fn a_convex_combination_of_continuous_variables_is_not_one() {
        // the lambdas of a convex combination may all be nonzero at once
        let mut model = model_with(&[
            ("l_0", VariableType::NonNegativeReal(0.0, 1.0)),
            ("l_1", VariableType::NonNegativeReal(0.0, 1.0)),
            ("l_2", VariableType::Real(0.0, 1.0)),
        ]);
        model.add_constraint(vec![1.0, 1.0, 1.0], Comparison::Equal, 1.0);
        model.add_constraint(vec![1.0, 1.0, 1.0], Comparison::LessOrEqual, 1.0);
        assert!(at_most_one(&model).is_empty());

        let source = linearize(
            "min 0\ns.t.\n    sum(i in 0..3) { l_i } = 1\ndefine\n    l_i as NonNegativeReal for i in 0..3",
        );
        assert!(at_most_one(&source).is_empty());
    }

    #[test]
    fn rows_that_allow_one_integer_variable_are_found() {
        let mut model = binaries(&["a", "b", "c", "d"]);
        // plain
        model.add_constraint(vec![1.0, 1.0, 1.0], Comparison::LessOrEqual, 1.0);
        // scaled, with a bound between one and two coefficients
        model.add_constraint(vec![2.0, 0.0, 2.0, 2.0], Comparison::LessOrEqual, 3.0);
        // equality
        model.add_constraint(vec![0.0, 1.0, 1.0, 1.0], Comparison::Equal, 1.0);
        // flipped: -a - d >= -1
        model.add_constraint(vec![-1.0, 0.0, 0.0, -1.0], Comparison::GreaterOrEqual, -1.0);
        // an equality written negated: -b - d = -1
        model.add_constraint(vec![0.0, -1.0, 0.0, -1.0], Comparison::Equal, -1.0);
        assert_eq!(
            at_most_one(&model),
            vec![
                (vec!["a", "b", "c"], 0),
                (vec!["a", "c", "d"], 1),
                (vec!["b", "c", "d"], 2),
                (vec!["a", "d"], 3),
                (vec!["b", "d"], 4),
            ]
        );
    }

    #[test]
    fn general_non_negative_integers_are_members() {
        let mut model = model_with(&[
            ("a", VariableType::IntegerRange(0, 5)),
            ("b", VariableType::IntegerRange(0, 5)),
            ("c", VariableType::IntegerRange(2, 5)),
        ]);
        // a = b = 1 needs 5 > 4, so only one of them can be nonzero
        model.add_constraint(vec![2.0, 3.0], Comparison::LessOrEqual, 4.0);
        // a = b = 1 fits in 4
        model.add_constraint(vec![2.0, 2.0], Comparison::LessOrEqual, 4.0);
        // a lower bound above zero is still non-negative
        model.add_constraint(vec![1.0, 0.0, 1.0], Comparison::LessOrEqual, 1.5);
        assert_eq!(
            at_most_one(&model),
            vec![(vec!["a", "b"], 0), (vec!["a", "c"], 2)]
        );
    }

    #[test]
    fn rows_that_allow_two_members_or_mix_types_are_not_found() {
        let mut model = model_with(&[
            ("a", VariableType::Boolean),
            ("b", VariableType::Boolean),
            ("n", VariableType::IntegerRange(-1, 3)),
            ("x", VariableType::NonNegativeReal(0.0, 1.0)),
        ]);
        // a negative integer can be nonzero together with another member
        model.add_constraint(vec![1.0, 0.0, 1.0], Comparison::LessOrEqual, 1.0);
        // a continuous member can be a fraction
        model.add_constraint(vec![1.0, 0.0, 0.0, 1.0], Comparison::LessOrEqual, 1.0);
        // both fit
        model.add_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 2.0);
        // strict comparisons are not matched
        model.add_constraint(vec![1.0, 1.0], Comparison::Less, 1.0);
        model.add_constraint(vec![-1.0, -1.0], Comparison::Greater, -1.0);
        // mixed signs
        model.add_constraint(vec![1.0, -1.0], Comparison::LessOrEqual, 0.0);
        // a single member constrains nothing
        model.add_constraint(vec![1.0], Comparison::LessOrEqual, 1.0);
        // a row bounded below is not an upper bound on its members
        model.add_constraint(vec![1.0, 1.0], Comparison::GreaterOrEqual, 1.0);
        assert!(at_most_one(&model).is_empty());
    }

    #[test]
    fn the_margin_keeps_rows_whose_bound_is_almost_the_pair() {
        let mut model = binaries(&["a", "b"]);
        // two binaries at 1 - 1e-6 violate this row by less than microlp's
        // tolerances, so it is not at most one
        model.add_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 1.999_999);
        model.add_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 1.999);
        assert_eq!(at_most_one(&model), vec![(vec!["a", "b"], 1)]);
    }

    #[test]
    fn rows_written_in_source_are_found() {
        let model = linearize(
            "max sum(i in 0..3) { x_i }\ns.t.\n    pick: 1 >= x_0 + x_1 + x_2\n    \
             both_i: x_i + y_i <= 1 for i in 0..2\n    2 * y_0 + 2 * y_1 + 2 * y_2 = 2\n    \
             y_0 + x_2 <= 2\ndefine\n    x_i, y_i as Boolean for i in 0..3",
        );
        let found = at_most_one(&model);
        let names = found
            .iter()
            .map(|(_, row)| model.constraints()[*row].name())
            .collect::<Vec<_>>();
        assert_eq!(names, ["pick", "both_0", "both_1", ""]);
        assert_eq!(found[0].0, ["x_0", "x_1", "x_2"]);
        assert_eq!(found[3].0, ["y_0", "y_1", "y_2"]);
    }

    #[test]
    fn rows_with_unknown_variables_are_ignored() {
        let mut model = binaries(&["a", "b"]);
        model.push_constraint(LinearConstraint::new_sparse(
            [(0, 1.0), (5, 1.0)],
            Comparison::LessOrEqual,
            1.0,
        ));
        assert!(at_most_one(&model).is_empty());
        assert!(detect_sos(&model).is_empty());
    }
}
