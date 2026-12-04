//! Special ordered sets written out with binaries and rows, reported as
//! warnings with the source statements of the rows that state them.
use indexmap::IndexMap;
use rooc::{
    InputSpan, LinearModel, Linearizer, ModelBuilder, RoocParser, SosKind, SosPattern, SosWarning,
    constraint, lower_sos, sos_warnings, vars,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

fn linearize(source: &str) -> LinearModel {
    let model = RoocParser::new(source.to_string())
        .parse_and_transform(vec![], &IndexMap::new())
        .unwrap_or_else(|e| panic!("failed to compile:\n{source}\n{e}"));
    Linearizer::linearize(model).unwrap_or_else(|e| panic!("failed to linearize:\n{source}\n{e}"))
}

fn lines(spans: &[InputSpan]) -> Vec<u32> {
    spans.iter().map(|span| span.start_line).collect()
}

/// The line of each row of the warning, `None` for a row without a span.
fn row_lines(warning: &SosWarning) -> Vec<Option<u32>> {
    warning
        .rows
        .iter()
        .map(|row| row.span.as_ref().map(|span| span.start_line))
        .collect()
}

fn row_names(warning: &SosWarning) -> Vec<&str> {
    warning.rows.iter().map(|row| row.name.as_str()).collect()
}

/// The line of the source statement of every row of the model.
fn model_row_lines(model: &LinearModel) -> Vec<Option<u32>> {
    model
        .constraints()
        .iter()
        .map(|row| row.source_span().map(|span| span.start_line))
        .collect()
}

const INDICATORS: &str = "max sum(i in 0..3) { v[i] * x_i }
s.t.
    link_i: x_i <= u[i] * b_i for i in 0..3
    sum(i in 0..3) { x_i } <= 7
    pick: sum(i in 0..3) { b_i } = 1
where
    let v = [3, 2, 4]
    let u = [5, 6, 2]
define
    x_i as NonNegativeReal(0, 10) for i in 0..3
    b_i as Boolean for i in 0..3";

const PIECEWISE: &str = "min f
s.t.
    convexity: sum(i in 0..4) { l_i } = 1
    segment: sum(i in 0..3) { y_i } = 1
    first: l_0 <= y_0
    middle_i: l_i <= y_{i - 1} + y_i for i in 1..3
    last: l_3 <= y_2
    x = sum(i in 0..4) { t[i] * l_i }
    f = sum(i in 0..4) { v[i] * l_i }
    x = 1.5
where
    let t = [0, 1, 2, 3]
    let v = [0, 3, 1, 4]
define
    l_i as NonNegativeReal for i in 0..4
    y_i as Boolean for i in 0..3
    x, f as Real";

mod from_source {
    use super::*;

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn indicator_links_from_one_statement_share_its_span() {
        let model = linearize(INDICATORS);
        let warnings = sos_warnings(&model);
        assert_eq!(warnings.len(), 1);
        let warning = &warnings[0];
        assert_eq!(warning.kind, SosKind::Sos1);
        assert_eq!(warning.pattern, SosPattern::IndicatorBounded);
        assert_eq!(warning.variables, ["x_0", "x_1", "x_2"]);
        assert_eq!(row_names(warning), ["pick", "link_0", "link_1", "link_2"]);
        assert_eq!(row_lines(warning), [Some(5), Some(3), Some(3), Some(3)]);
        // the statement with a trailing `for` is listed once
        assert_eq!(lines(&warning.spans), [5, 3]);
        assert_eq!(warning.rows[1].span, warning.rows[3].span);
        assert_eq!(
            warning.spans[0].span_text(INDICATORS).unwrap(),
            "pick: sum(i in 0..3) { b_i } = 1"
        );
        assert_eq!(warning.spans[0].start_column, 5);
        assert!(warning.message.contains("`sos1 { x_0, x_1, x_2 }`"));
        assert!(warning.message.contains("b_0, b_1, b_2"));
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn a_piecewise_linear_function_points_at_every_statement() {
        let model = linearize(PIECEWISE);
        let warnings = sos_warnings(&model);
        assert_eq!(warnings.len(), 1);
        let warning = &warnings[0];
        assert_eq!(warning.kind, SosKind::Sos2);
        assert_eq!(warning.pattern, SosPattern::ConvexCombination);
        assert_eq!(warning.variables, ["l_0", "l_1", "l_2", "l_3"]);
        assert_eq!(
            row_names(warning),
            [
                "convexity",
                "segment",
                "first",
                "middle_1",
                "middle_2",
                "last"
            ]
        );
        assert_eq!(
            row_lines(warning),
            [Some(3), Some(4), Some(5), Some(6), Some(6), Some(7)]
        );
        assert_eq!(lines(&warning.spans), [3, 4, 5, 6, 7]);
        assert!(warning.message.contains("`sos2 { l_0, l_1, l_2, l_3 }`"));
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn warnings_come_in_source_order() {
        // the indicators are found first, but the piecewise-linear function
        // is written first
        let model = linearize(
            "min f - x_0 - x_1
s.t.
    convexity: l_0 + l_1 + l_2 = 1
    segment: y_0 + y_1 = 1
    first: l_0 <= y_0
    middle: l_1 <= y_0 + y_1
    last: l_2 <= y_1
    f = l_1 + 2 * l_2
    link_i: x_i <= 3 * b_i for i in 0..2
    pick: b_0 + b_1 <= 1
define
    l_i as NonNegativeReal for i in 0..3
    y_i as Boolean for i in 0..2
    b_i as Boolean for i in 0..2
    x_i as NonNegativeReal(0, 5) for i in 0..2
    f as Real",
        );
        let warnings = sos_warnings(&model);
        let found = warnings
            .iter()
            .map(|warning| (warning.pattern, lines(&warning.spans)))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                (SosPattern::ConvexCombination, vec![3, 4, 5, 6, 7]),
                (SosPattern::IndicatorBounded, vec![10, 9]),
            ]
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn unnamed_rows_are_named_by_their_line() {
        let model = linearize(
            "min 0
s.t.

    sum(i in 0..3) { l_i } = 1
    pair: y_0 + y_1 = 1
    l_0 <= y_0
    l_1 <= y_0 + y_1
    l_2 <= y_1
define
    l_i as NonNegativeReal for i in 0..3
    y_i as Boolean for i in 0..2",
        );
        let warnings = sos_warnings(&model);
        assert_eq!(warnings.len(), 1);
        assert_eq!(row_names(&warnings[0]), ["", "pair", "", "", ""]);
        let message = &warnings[0].message;
        for expected in ["#1 (line 4)", "\"pair\"", "#3 (line 6)", "#5 (line 8)"] {
            assert!(message.contains(expected), "{expected} not in {message}");
        }
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn a_model_without_a_rewrite_has_no_warnings() {
        for source in [
            "max x + y\ns.t.\n    x + y <= 2\ndefine\n    x, y as Boolean",
            // a one-hot row on its own is not something to rewrite
            "max x + y\ns.t.\n    pick: x + y <= 1\ndefine\n    x, y as Boolean",
        ] {
            assert!(sos_warnings(&linearize(source)).is_empty(), "{source}");
        }
    }
}

mod row_spans {
    use super::*;

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn rows_generated_for_a_statement_carry_its_span() {
        let model = linearize(
            "min t + m
s.t.
    p or q or r
    abs { x } >= 2
    m >= max { a, b }
    t >= x
define
    p, q, r as Boolean
    x as Real(-3, 3)
    a, b as Real(-5, 5)
    t, m as Real",
        );
        let lines = model_row_lines(&model);
        assert!(lines.iter().all(Option::is_some), "{lines:?}");
        for line in [3, 4, 5] {
            let rows = lines.iter().filter(|row| **row == Some(line)).count();
            assert!(rows >= 1, "no row for line {line}: {lines:?}");
        }
        // abs { x } >= 2 needs a binary and several rows, all on its line
        assert!(
            lines.iter().filter(|row| **row == Some(4)).count() >= 2,
            "{lines:?}"
        );
        assert_eq!(lines.iter().filter(|row| **row == Some(6)).count(), 1);
        assert!(
            model
                .constraints()
                .iter()
                .any(|row| row.name().is_empty() && row.source_span().is_some())
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn every_row_of_a_logic_assertion_carries_its_span() {
        let model = linearize(
            "solve
s.t.

    (p and q) or (r and s)
define
    p, q, r, s as Boolean",
        );
        assert!(model.constraints().len() > 1);
        assert!(
            model_row_lines(&model).iter().all(|line| *line == Some(4)),
            "{:?}",
            model_row_lines(&model)
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn rows_of_the_objective_have_no_span() {
        let model = linearize(
            "max abs { x - y } + min { x, y }
s.t.
    cap: x + y <= 10
define
    x, y as NonNegativeReal(0, 8)",
        );
        let mut from_objective = 0;
        for row in model.constraints() {
            match row.name().as_str() {
                "cap" => assert_eq!(row.source_span().map(|span| span.start_line), Some(3)),
                _ => {
                    assert_eq!(row.source_span(), None, "{}", row.name());
                    from_objective += 1;
                }
            }
        }
        assert!(from_objective > 0);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn lowered_rows_have_no_span() {
        let model = linearize(
            "max x + y
s.t.
    cap: x + y <= 5
    sos1 { x, y }
define
    x, y as NonNegativeReal(0, 4)",
        );
        let lowered = lower_sos(&model).unwrap().into_owned();
        let lines = model_row_lines(&lowered);
        assert!(lines.len() > 1);
        assert_eq!(lines[0], Some(3));
        assert!(lines[1..].iter().all(Option::is_none), "{lines:?}");
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn removing_columns_keeps_the_span_of_a_row() {
        let model = linearize(INDICATORS);
        let pick = model.constraints().len() - 1;
        let mut row = model.constraints()[pick].clone();
        assert_eq!(row.name(), "pick");
        row.remove_coefficients_by_index(&[0]);
        assert_eq!(row.source_span(), model.constraints()[pick].source_span());
        // b_0, b_1, b_2 are the first columns, b_0 is removed
        assert_eq!(row.indices(), &[0, 1]);
    }
}

mod without_source {
    use super::*;

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn a_built_model_has_warnings_without_spans() {
        let mut builder = ModelBuilder::new();
        vars! { builder =>
            x: nonneg;
            y: nonneg;
            b: bool;
            c: bool;
        };
        let model = builder
            .maximize(x + y)
            .with(constraint!(link_x: x <= 4.0 * b))
            .with(constraint!(link_y: y <= 4.0 * c))
            .with(constraint!(pick: b + c <= 1.0))
            .linearize()
            .unwrap();
        assert!(model_row_lines(&model).iter().all(Option::is_none));
        let warnings = sos_warnings(&model);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].pattern, SosPattern::IndicatorBounded);
        assert!(warnings[0].spans.is_empty());
        assert_eq!(row_names(&warnings[0]), ["pick", "link_x", "link_y"]);
        let indexes = warnings[0]
            .rows
            .iter()
            .map(|row| row.index)
            .collect::<Vec<_>>();
        assert_eq!(indexes, [2, 0, 1]);
        assert_eq!(row_lines(&warnings[0]), [None, None, None]);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn spans_are_not_serialized_with_the_model() {
        // finite bounds everywhere, as serde_json writes an infinite one as null
        let model = linearize(INDICATORS);
        assert!(
            model
                .constraints()
                .iter()
                .all(|row| row.source_span().is_some())
        );
        let json = serde_json::to_string(&model).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        for row in value["constraints"].as_array().unwrap() {
            let mut keys = row.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
            keys.sort();
            assert_eq!(
                keys,
                ["constraint_type", "indices", "name", "rhs", "values"]
            );
        }

        let read_back: LinearModel = serde_json::from_str(&json).unwrap();
        assert!(model_row_lines(&read_back).iter().all(Option::is_none));
        assert_eq!(serde_json::to_string(&read_back).unwrap(), json);
        let warnings = sos_warnings(&read_back);
        let originals = sos_warnings(&model);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings.len(), originals.len());
        assert!(warnings[0].spans.is_empty());
        assert_eq!(warnings[0].variables, originals[0].variables);
        assert_eq!(row_names(&warnings[0]), row_names(&originals[0]));
        assert_eq!(warnings[0].message, originals[0].message);
    }
}

#[test]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn warnings_serialize_to_the_typescript_shape() {
    let source = "max x + y\ns.t.\n    link_x: x <= 4 * b\n    link_y: y <= 4 * c\n    \
                  pick: b + c <= 1\ndefine\n    x, y as NonNegativeReal\n    b, c as Boolean";
    let model = linearize(source);
    let warning = &sos_warnings(&model)[0];
    let json = serde_json::to_value(warning).unwrap();
    let span = |start_line: u32, start: u32, len: u32| {
        serde_json::json!({
            "start_line": start_line,
            "start_column": 5,
            "start": start,
            "len": len,
            "tempered": false,
        })
    };
    let pick = span(5, 65, 16);
    let link_x = span(3, 19, 18);
    let link_y = span(4, 42, 18);
    assert_eq!(
        json,
        serde_json::json!({
            "kind": { "type": "Sos1" },
            "pattern": { "type": "IndicatorBounded" },
            "message": warning.message,
            "variables": ["x", "y"],
            "rows": [
                { "index": 2, "name": "pick", "span": pick },
                { "index": 0, "name": "link_x", "span": link_x },
                { "index": 1, "name": "link_y", "span": link_y },
            ],
            "spans": [pick, link_x, link_y],
        })
    );

    // the same rows, without source
    let mut copy = LinearModel::new();
    for name in model.variables() {
        copy.add_variable(name, *model.domain()[name].get_type());
    }
    for row in model.constraints() {
        copy.add_named_constraint(
            row.to_dense(model.variables().len()),
            *row.constraint_type(),
            row.rhs(),
            &row.name(),
        );
    }
    let json = serde_json::to_value(&sos_warnings(&copy)[0]).unwrap();
    assert_eq!(
        json["rows"][0],
        serde_json::json!({ "index": 2, "name": "pick", "span": null })
    );
    assert_eq!(json["spans"], serde_json::json!([]));
}
