//! Special ordered sets that a model writes out with binaries and rows,
//! recognized as hints.
use indexmap::IndexMap;
use rooc::{
    Comparison, LinearConstraint, LinearModel, Linearizer, OptimizationType, RoocParser, SosHint,
    SosKind, SosPattern, VariableType, detect_sos,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

fn linearize(source: &str) -> LinearModel {
    let model = RoocParser::new(source.to_string())
        .parse_and_transform(vec![], &IndexMap::new())
        .unwrap_or_else(|e| panic!("failed to compile:\n{source}\n{e}"));
    Linearizer::linearize(model).unwrap_or_else(|e| panic!("failed to linearize:\n{source}\n{e}"))
}

/// A model with the given variables, maximizing their sum.
fn model_with(variables: &[(&str, VariableType)]) -> LinearModel {
    let mut model = LinearModel::new();
    for (name, domain) in variables {
        model.add_variable(name, *domain);
    }
    model.set_objective(vec![1.0; variables.len()], OptimizationType::Max);
    model
}

/// A copy of the model, with the domain of each variable given by `domain`
/// from its name and its current domain, and each row given by `row`.
fn rebuilt(
    model: &LinearModel,
    domain: impl Fn(&str, VariableType) -> VariableType,
    row: impl Fn(&LinearConstraint) -> LinearConstraint,
) -> LinearModel {
    let mut copy = LinearModel::new();
    for name in model.variables() {
        copy.add_variable(name, domain(name, *model.domain()[name].get_type()));
    }
    copy.set_objective(model.objective().clone(), model.optimization_type().clone());
    let variables = model.variables().len();
    for original in model.constraints() {
        let changed = row(original);
        copy.add_named_constraint(
            changed.to_dense(variables),
            *changed.constraint_type(),
            changed.rhs(),
            &changed.name(),
        );
    }
    copy
}

/// A copy of the model with the domain of one variable changed.
fn with_domain(model: &LinearModel, variable: &str, changed: VariableType) -> LinearModel {
    rebuilt(
        model,
        |name, domain| match name == variable {
            true => changed,
            false => domain,
        },
        LinearConstraint::clone,
    )
}

/// A copy of the model with the row of the given name replaced.
fn with_row(
    model: &LinearModel,
    name: &str,
    replace: impl Fn(LinearConstraint) -> LinearConstraint,
) -> LinearModel {
    rebuilt(
        model,
        |_, domain| domain,
        |row| match row.name() == name {
            true => replace(row.clone()).with_name(name),
            false => row.clone(),
        },
    )
}

fn binaries(names: &[&str]) -> LinearModel {
    let variables = names
        .iter()
        .map(|name| (*name, VariableType::Boolean))
        .collect::<Vec<_>>();
    model_with(&variables)
}

/// The members of a hint, by name.
fn members<'a>(model: &'a LinearModel, hint: &SosHint) -> Vec<&'a str> {
    hint.variables()
        .iter()
        .map(|index| model.variables()[*index].as_str())
        .collect()
}

/// The hints of the given pattern, as (members, rows).
fn found(model: &LinearModel, pattern: SosPattern) -> Vec<(Vec<&str>, Vec<usize>)> {
    detect_sos(model)
        .iter()
        .filter(|hint| hint.pattern() == pattern)
        .map(|hint| (members(model, hint), hint.rows().to_vec()))
        .collect()
}

mod indicator_bounded {
    use super::*;

    /// x_i <= u_i * b_i, sum b_i <= 1, the binaries nowhere else.
    fn indicators() -> LinearModel {
        let mut model = model_with(&[
            ("x", VariableType::NonNegativeReal(0.0, f64::INFINITY)),
            ("y", VariableType::NonNegativeReal(0.0, f64::INFINITY)),
            ("z", VariableType::IntegerRange(0, 9)),
            ("b_x", VariableType::Boolean),
            ("b_y", VariableType::Boolean),
            ("b_z", VariableType::IntegerRange(0, 1)),
        ]);
        model.set_objective(vec![3.0, 2.0, 4.0], OptimizationType::Max);
        model.add_named_constraint(
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            Comparison::LessOrEqual,
            1.0,
            "pick",
        );
        // x <= 5 b_x
        model.add_named_constraint(
            vec![1.0, 0.0, 0.0, -5.0],
            Comparison::LessOrEqual,
            0.0,
            "link_x",
        );
        // flipped: 6 b_y - y >= 0
        model.add_named_constraint(
            vec![0.0, -1.0, 0.0, 0.0, 6.0],
            Comparison::GreaterOrEqual,
            0.0,
            "link_y",
        );
        // 2 z <= 4 b_z
        model.add_named_constraint(
            vec![0.0, 0.0, 2.0, 0.0, 0.0, -4.0],
            Comparison::LessOrEqual,
            0.0,
            "link_z",
        );
        // the bounded variables may appear anywhere else
        model.add_named_constraint(
            vec![1.0, 1.0, 1.0],
            Comparison::LessOrEqual,
            7.0,
            "capacity",
        );
        model
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn variables_switched_off_by_one_hot_binaries() {
        let model = indicators();
        assert_eq!(
            found(&model, SosPattern::IndicatorBounded),
            vec![(vec!["x", "y", "z"], vec![0, 1, 2, 3])]
        );
        let hints = detect_sos(&model);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].kind(), SosKind::Sos1);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn declared_sets_are_not_reported() {
        // same members in another order and with other weights
        let mut model = indicators();
        model.add_sos1([(2, 5.0), (0, 1.0), (1, 3.0)]);
        assert!(found(&model, SosPattern::IndicatorBounded).is_empty());
        // same members, but a different type
        let mut model = indicators();
        model.add_sos2([(0, 1.0), (1, 2.0), (2, 3.0)]);
        assert_eq!(found(&model, SosPattern::IndicatorBounded).len(), 1);
        // some of the members
        let mut model = indicators();
        model.add_sos1([(0, 1.0), (1, 2.0)]);
        assert_eq!(found(&model, SosPattern::IndicatorBounded).len(), 1);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn variables_switched_off_in_source() {
        let model = linearize(
            "max sum(i in 0..3) { v[i] * x_i }\ns.t.\n    link_i: x_i <= u[i] * b_i for i in 0..3\n    \
             pick: sum(i in 0..3) { b_i } = 1\n    sum(i in 0..3) { x_i } <= 7\nwhere\n    \
             let v = [3, 2, 4]\n    let u = [5, 6, 2]\ndefine\n    x_i as NonNegativeReal for i in 0..3\n    \
             b_i as Boolean for i in 0..3",
        );
        let hints = found(&model, SosPattern::IndicatorBounded);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].0, ["x_0", "x_1", "x_2"]);
        let rows = hints[0]
            .1
            .iter()
            .map(|row| model.constraints()[*row].name())
            .collect::<Vec<_>>();
        assert_eq!(rows, ["pick", "link_0", "link_1", "link_2"]);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn near_misses_are_not_reported() {
        let indicator_hints =
            |model: &LinearModel| found(model, SosPattern::IndicatorBounded).len();
        assert_eq!(indicator_hints(&indicators()), 1);

        // a binary with a cost
        let mut model = indicators();
        let mut objective = model.objective().clone();
        objective[4] = -1.0;
        model.set_objective(objective, OptimizationType::Max);
        assert_eq!(indicator_hints(&model), 0);

        // a binary used in another row
        let mut model = indicators();
        model.add_constraint(vec![0.0, 0.0, 0.0, 1.0], Comparison::LessOrEqual, 1.0);
        assert_eq!(indicator_hints(&model), 0);

        // a variable that can be negative is not zero when its binary is off
        let model = with_domain(&indicators(), "y", VariableType::Real(-1.0, 4.0));
        assert_eq!(indicator_hints(&model), 0);

        // the same link written as an equality fixes the variable
        let model = with_row(&indicators(), "link_x", |row| {
            let (indices, values, _, rhs) = row.into_parts();
            LinearConstraint::new_sparse(indices.into_iter().zip(values), Comparison::Equal, rhs)
        });
        assert_eq!(indicator_hints(&model), 0);

        // a binary of the row with no link
        let mut model = binaries(&["b_x", "b_y", "c"]);
        model.add_variable("x", VariableType::NonNegativeReal(0.0, 9.0));
        model.add_variable("y", VariableType::NonNegativeReal(0.0, 9.0));
        model.set_objective(vec![0.0, 0.0, 1.0, 1.0, 1.0], OptimizationType::Max);
        model.add_constraint(vec![1.0, 1.0, 1.0], Comparison::LessOrEqual, 1.0);
        model.add_constraint(vec![-5.0, 0.0, 0.0, 1.0], Comparison::LessOrEqual, 0.0);
        model.add_constraint(vec![0.0, -5.0, 0.0, 0.0, 1.0], Comparison::LessOrEqual, 0.0);
        assert_eq!(indicator_hints(&model), 0);

        // one variable bounded by two binaries of the row
        let mut model = binaries(&["b_x", "b_y"]);
        model.add_variable("x", VariableType::NonNegativeReal(0.0, 9.0));
        model.set_objective(vec![0.0, 0.0, 1.0], OptimizationType::Max);
        model.add_constraint(vec![1.0, 1.0], Comparison::LessOrEqual, 1.0);
        model.add_constraint(vec![-5.0, 0.0, 1.0], Comparison::LessOrEqual, 0.0);
        model.add_constraint(vec![0.0, -5.0, 1.0], Comparison::LessOrEqual, 0.0);
        assert_eq!(indicator_hints(&model), 0);

        // a row that never lets a binary be on
        let mut model = binaries(&["b_x", "b_y"]);
        model.add_variable("x", VariableType::NonNegativeReal(0.0, 9.0));
        model.add_variable("y", VariableType::NonNegativeReal(0.0, 9.0));
        model.set_objective(vec![0.0, 0.0, 1.0, 1.0], OptimizationType::Max);
        model.add_constraint(vec![2.0, 2.0], Comparison::LessOrEqual, 1.0);
        model.add_constraint(vec![-5.0, 0.0, 1.0], Comparison::LessOrEqual, 0.0);
        model.add_constraint(vec![0.0, -5.0, 0.0, 1.0], Comparison::LessOrEqual, 0.0);
        assert_eq!(indicator_hints(&model), 0);
    }
}

mod convex_combination {
    use super::*;

    const BREAKPOINTS: [f64; 4] = [0.0, 1.0, 2.0, 3.0];
    const VALUES: [f64; 4] = [0.0, 3.0, 1.0, 4.0];

    /// The piecewise-linear function of microlp's documentation, through
    /// lambdas and adjacency binaries, with the lambdas in the order
    /// `l_2, l_0, l_3, l_1` in the model so the chain has to be followed.
    fn piecewise_linear() -> LinearModel {
        let order = [2, 0, 3, 1];
        let mut model = LinearModel::new();
        model.add_variable("x", VariableType::Real(f64::NEG_INFINITY, f64::INFINITY));
        model.add_variable("f", VariableType::Real(f64::NEG_INFINITY, f64::INFINITY));
        for i in order {
            model.add_variable(&format!("l_{i}"), VariableType::NonNegativeReal(0.0, 1.0));
        }
        for i in 0..3 {
            model.add_variable(&format!("y_{i}"), VariableType::Boolean);
        }
        let lambda = |i: usize| 2 + order.iter().position(|j| *j == i).unwrap();
        let y = |i: usize| 6 + i;
        let row = |terms: &[(usize, f64)]| {
            let mut dense = vec![0.0; 9];
            for (index, value) in terms {
                dense[*index] = *value;
            }
            dense
        };
        model.set_objective(vec![0.0, 1.0], OptimizationType::Min);
        let lambdas = (0..4).map(|i| (lambda(i), 1.0)).collect::<Vec<_>>();
        model.add_named_constraint(row(&lambdas), Comparison::Equal, 1.0, "convexity");
        let mut x = (0..4)
            .map(|i| (lambda(i), BREAKPOINTS[i]))
            .collect::<Vec<_>>();
        x.push((0, -1.0));
        model.add_named_constraint(row(&x), Comparison::Equal, 0.0, "x_curve");
        let mut f = (0..4).map(|i| (lambda(i), VALUES[i])).collect::<Vec<_>>();
        f.push((1, -1.0));
        model.add_named_constraint(row(&f), Comparison::Equal, 0.0, "f_curve");
        model.add_named_constraint(row(&[(0, 1.0)]), Comparison::Equal, 1.5, "at");
        // scaled and flipped on purpose
        model.add_named_constraint(
            row(&[(y(0), -2.0), (y(1), -2.0), (y(2), -2.0)]),
            Comparison::Equal,
            -2.0,
            "segment",
        );
        model.add_named_constraint(
            row(&[(lambda(0), 1.0), (y(0), -1.0)]),
            Comparison::LessOrEqual,
            0.0,
            "first",
        );
        for i in 1..3 {
            model.add_named_constraint(
                row(&[(lambda(i), -3.0), (y(i - 1), 3.0), (y(i), 3.0)]),
                Comparison::GreaterOrEqual,
                0.0,
                &format!("middle_{i}"),
            );
        }
        model.add_named_constraint(
            row(&[(lambda(3), 1.0), (y(2), -1.0)]),
            Comparison::LessOrEqual,
            0.0,
            "last",
        );
        model
    }

    fn named_rows(model: &LinearModel, rows: &[usize]) -> Vec<String> {
        rows.iter()
            .map(|row| model.constraints()[*row].name())
            .collect()
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn lambdas_selected_by_adjacency_binaries() {
        let model = piecewise_linear();
        let hints = found(&model, SosPattern::ConvexCombination);
        assert_eq!(hints.len(), 1);
        // in the order of the chain, not of the model
        assert_eq!(hints[0].0, ["l_0", "l_1", "l_2", "l_3"]);
        assert_eq!(
            named_rows(&model, &hints[0].1),
            [
                "convexity",
                "segment",
                "first",
                "middle_1",
                "middle_2",
                "last"
            ]
        );
        let hints = detect_sos(&model);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].kind(), SosKind::Sos2);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn lambdas_selected_in_source() {
        let model = linearize(
            "min f\ns.t.\n    convexity: sum(i in 0..4) { l_i } = 1\n    \
             segment: sum(i in 0..3) { y_i } = 1\n    first: l_0 <= y_0\n    \
             middle_i: l_i <= y_{i - 1} + y_i for i in 1..3\n    last: l_3 <= y_2\n    \
             x = sum(i in 0..4) { t[i] * l_i }\n    f = sum(i in 0..4) { v[i] * l_i }\n    \
             x = 1.5\nwhere\n    let t = [0, 1, 2, 3]\n    let v = [0, 3, 1, 4]\ndefine\n    \
             l_i as NonNegativeReal for i in 0..4\n    y_i as Boolean for i in 0..3\n    \
             x, f as Real",
        );
        let hints = found(&model, SosPattern::ConvexCombination);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].0, ["l_0", "l_1", "l_2", "l_3"]);
        assert_eq!(
            named_rows(&model, &hints[0].1),
            [
                "convexity",
                "segment",
                "first",
                "middle_1",
                "middle_2",
                "last"
            ]
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn near_misses_are_not_reported() {
        let combination_hints =
            |model: &LinearModel| found(model, SosPattern::ConvexCombination).len();
        let base = piecewise_linear();

        // a binary with a cost
        let mut model = base.clone();
        let mut objective = model.objective().clone();
        objective[7] = 1.0;
        model.set_objective(objective, OptimizationType::Min);
        assert_eq!(combination_hints(&model), 0);

        // a binary used elsewhere
        let mut model = base.clone();
        model.add_constraint(
            vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            Comparison::LessOrEqual,
            1.0,
        );
        assert_eq!(combination_hints(&model), 0);

        // the lambdas sum to 2, which the binaries do not allow
        let model = with_row(&base, "convexity", |row| {
            let (indices, values, comparison, _) = row.into_parts();
            LinearConstraint::new_sparse(indices.into_iter().zip(values), comparison, 2.0)
        });
        assert_eq!(combination_hints(&model), 0);

        // l_1 <= y_0 only: the chain has three ends
        let l_1 = base.variables().iter().position(|v| v == "l_1").unwrap();
        let model = with_row(&base, "middle_1", |_| {
            LinearConstraint::new_sparse([(l_1, 1.0), (6, -1.0)], Comparison::LessOrEqual, 0.0)
        });
        assert_eq!(combination_hints(&model), 0);

        // l_1 <= y_0 + y_2: not neighbours
        let model = with_row(&base, "middle_1", |_| {
            LinearConstraint::new_sparse(
                [(l_1, 1.0), (6, -1.0), (8, -1.0)],
                Comparison::LessOrEqual,
                0.0,
            )
        });
        assert_eq!(combination_hints(&model), 0);

        // a link bounded by twice its binaries
        let model = with_row(&base, "middle_1", |_| {
            LinearConstraint::new_sparse(
                [(l_1, 1.0), (6, -2.0), (7, -2.0)],
                Comparison::LessOrEqual,
                0.0,
            )
        });
        assert_eq!(combination_hints(&model), 0);

        // integer lambdas are not a convex combination
        let model = rebuilt(
            &base,
            |name, domain| match name.starts_with("l_") {
                true => VariableType::IntegerRange(0, 1),
                false => domain,
            },
            LinearConstraint::clone,
        );
        assert_eq!(combination_hints(&model), 0);
    }
}

mod messages {
    use super::*;

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn messages_name_the_variables_and_the_rows() {
        let model = switched_off();
        let message = detect_sos(&model)[0].message(&model);
        for expected in ["\"pick\"", "#1, #2", "b, c", "`sos1 { x, y }`"] {
            assert!(message.contains(expected), "{expected} not in {message}");
        }
        assert!(!message.contains('\u{2014}'));
    }

    /// x <= 4b and y <= 4c, unnamed, and "pick": b + c <= 1.
    fn switched_off() -> LinearModel {
        let mut model = model_with(&[
            ("x", VariableType::NonNegativeReal(0.0, 4.0)),
            ("y", VariableType::NonNegativeReal(0.0, 4.0)),
            ("b", VariableType::Boolean),
            ("c", VariableType::Boolean),
        ]);
        model.set_objective(vec![1.0, 1.0], OptimizationType::Max);
        model.add_constraint(vec![1.0, 0.0, -4.0], Comparison::LessOrEqual, 0.0);
        model.add_constraint(vec![0.0, 1.0, 0.0, -4.0], Comparison::LessOrEqual, 0.0);
        model.add_named_constraint(
            vec![0.0, 0.0, 1.0, 1.0],
            Comparison::LessOrEqual,
            1.0,
            "pick",
        );
        model
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn rewrite_hints_suggest_the_set_and_name_what_it_replaces() {
        let model = linearize(
            "max sum(i in 0..2) { x_i }\ns.t.\n    link_i: x_i <= 4 * b_i for i in 0..2\n    \
             pick: b_0 + b_1 <= 1\ndefine\n    x_i as NonNegativeReal for i in 0..2\n    \
             b_i as Boolean for i in 0..2",
        );
        let hint = detect_sos(&model)
            .into_iter()
            .find(|hint| hint.pattern() == SosPattern::IndicatorBounded)
            .unwrap();
        let message = hint.message(&model);
        for expected in [
            "`sos1 { x_0, x_1 }`",
            "b_0, b_1",
            "\"pick\"",
            "\"link_0\", \"link_1\"",
        ] {
            assert!(message.contains(expected), "{expected} not in {message}");
        }

        let model = linearize(
            "min 0\ns.t.\n    sum(i in 0..3) { l_i } = 1\n    pair: y_0 + y_1 = 1\n    \
             l_0 <= y_0\n    l_1 <= y_0 + y_1\n    l_2 <= y_1\ndefine\n    \
             l_i as NonNegativeReal for i in 0..3\n    y_i as Boolean for i in 0..2",
        );
        let hint = detect_sos(&model)
            .into_iter()
            .find(|hint| hint.pattern() == SosPattern::ConvexCombination)
            .unwrap();
        let message = hint.message(&model);
        for expected in ["`sos2 { l_0, l_1, l_2 }`", "y_0, y_1", "\"pair\"", "#1"] {
            assert!(message.contains(expected), "{expected} not in {message}");
        }
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn hints_serialize_their_pattern_and_members() {
        let json = serde_json::to_value(&detect_sos(&switched_off())[0]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": { "type": "Sos1" },
                "pattern": { "type": "IndicatorBounded" },
                "variables": [0, 1],
                "rows": [2, 0, 1],
            })
        );
    }
}
