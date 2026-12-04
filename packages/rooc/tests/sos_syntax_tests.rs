#[cfg(test)]
mod sos_syntax_tests {
    //! Special ordered sets from the source down to the compiled model.
    use indexmap::IndexMap;
    use rooc::model_transformer::{Model, SosConstraint};
    use rooc::{
        LinearModel, LinearSosConstraint, LinearizationError, Linearizer, RoocParser, SolverError,
        SosKind, solve_milp_lp_problem,
    };
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test;

    fn compile(source: &str) -> Model {
        RoocParser::new(source.to_string())
            .parse_and_transform(vec![], &IndexMap::new())
            .unwrap_or_else(|e| panic!("failed to compile:\n{source}\n{e}"))
    }

    fn linearize(source: &str) -> LinearModel {
        Linearizer::linearize(compile(source))
            .unwrap_or_else(|e| panic!("failed to linearize:\n{source}\n{e}"))
    }

    /// The members of a linear set as (name, weight) pairs.
    fn linear_members<'a>(
        model: &'a LinearModel,
        set: &LinearSosConstraint,
    ) -> Vec<(&'a str, f64)> {
        set.members()
            .map(|(index, weight)| (model.variables()[index].as_str(), weight))
            .collect()
    }

    /// The members of a set as (name, weight) pairs with borrowed names.
    fn members(set: &SosConstraint) -> Vec<(&str, f64)> {
        set.members()
            .iter()
            .map(|(name, weight)| (name.as_str(), *weight))
            .collect()
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn bare_members_are_weighted_by_position() {
        let model = compile("min x\ns.t.\n    sos1 { x, z, y }\ndefine\n    x, y, z as Real");
        let sets = model.sos_constraints();
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].name(), "");
        assert_eq!(sets[0].kind(), SosKind::Sos1);
        assert_eq!(members(&sets[0]), vec![("x", 1.0), ("z", 2.0), ("y", 3.0)]);
        assert!(model.constraints().is_empty());
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn coefficients_are_the_weights() {
        let model = compile(
            "min 0\ns.t.\n    sos2 { 0 * l_1, 2.5 * l_2, l_3 * 4, -1 * l_0, (2 * 3) l_4 }\ndefine\n    l_i as Real for i in 0..5",
        );
        let set = &model.sos_constraints()[0];
        assert_eq!(set.kind(), SosKind::Sos2);
        //a zero weight keeps its member
        assert_eq!(
            members(set),
            vec![
                ("l_1", 0.0),
                ("l_2", 2.5),
                ("l_3", 4.0),
                ("l_0", -1.0),
                ("l_4", 6.0)
            ]
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn scoped_sets_take_weights_from_constants() {
        let model = compile(
            "min 0\ns.t.\n    sos2(i in 0..len(t)) { t[i] * l_i }\nwhere\n    let t = [0, 1.5, 3]\ndefine\n    l_i as NonNegativeReal for i in 0..len(t)",
        );
        let sets = model.sos_constraints();
        assert_eq!(sets.len(), 1, "a scoped set is a single set");
        assert_eq!(
            members(&sets[0]),
            vec![("l_0", 0.0), ("l_1", 1.5), ("l_2", 3.0)]
        );
        //a scoped set without coefficients is weighted by iteration order
        let model = compile(
            "min 0\ns.t.\n    sos1(i in 0..3) { l_{2 - i} }\ndefine\n    l_i as Real for i in 0..3",
        );
        assert_eq!(
            members(&model.sos_constraints()[0]),
            vec![("l_2", 1.0), ("l_1", 2.0), ("l_0", 3.0)]
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn trailing_for_makes_one_set_per_iteration() {
        let model = compile(
            "min 0\ns.t.\n    pick_i: sos1 { x_i, y_i } for i in 0..3\ndefine\n    x_i, y_i as Boolean for i in 0..3",
        );
        let sets = model.sos_constraints();
        assert_eq!(sets.len(), 3);
        for (i, set) in sets.iter().enumerate() {
            assert_eq!(set.name(), format!("pick_{i}"));
            assert_eq!(
                set.members(),
                &[(format!("x_{i}"), 1.0), (format!("y_{i}"), 2.0)]
            );
        }
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn named_sets_keep_their_name() {
        let model = compile("min 0\ns.t.\n    choice: sos1 { a, b }\ndefine\n    a, b as Boolean");
        assert_eq!(model.sos_constraints()[0].name(), "choice");
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn scoped_sets_with_a_trailing_for() {
        let model = compile(
            "min 0\ns.t.\n    sos2(j in 0..3) { w[j] * z_k_j } for k in 0..2\nwhere\n    let w = [1, 2, 4]\ndefine\n    z_k_j as Real for k in 0..2, j in 0..3",
        );
        let sets = model.sos_constraints();
        assert_eq!(sets.len(), 2);
        for (k, set) in sets.iter().enumerate() {
            assert_eq!(
                set.members(),
                &[
                    (format!("z_{k}_0"), 1.0),
                    (format!("z_{k}_1"), 2.0),
                    (format!("z_{k}_2"), 4.0)
                ]
            );
        }
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn set_members_count_as_used_variables() {
        let model = compile("min x\ns.t.\n    sos1 { x, y }\ndefine\n    x, y, z as Real");
        let domain = model.domain();
        assert!(domain["y"].is_used(), "a member only used in a set is used");
        assert!(!domain["z"].is_used());
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn sets_keep_their_place_between_constraints() {
        let source = "min x\ns.t.\n    x >= 1\n    first: sos1 { x, y }\n    y <= 2\n    sos2(i in 0..3) { l_i } for k in 0..1\n    x + y <= 4\ndefine\n    x, y as Real\n    l_i as Real for i in 0..3";
        let formatted = RoocParser::new(source.to_string()).format().unwrap();
        let lines = formatted
            .lines()
            .skip(2)
            .take(5)
            .map(str::trim)
            .collect::<Vec<_>>();
        assert_eq!(
            lines,
            vec![
                "x >= 1",
                "first: sos1 { x, y }",
                "y <= 2",
                "sos2(i in 0..3) { l_i } for k in 0..1",
                "x + y <= 4"
            ]
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn compiled_sets_print_as_source() {
        let model = compile(
            "min 0\ns.t.\n    x + y >= 1\n    s: sos1 { x, y }\n    sos2 { 0 * x, 2.5 * y, -1 * z }\n    sos1(i in 0..0) { l_i }\ndefine\n    x, y, z as Real\n    l_i as Real for i in 0..1",
        );
        let shown = model.to_string();
        let lines = shown
            .lines()
            .skip(2)
            .take(4)
            .map(str::trim)
            .collect::<Vec<_>>();
        assert_eq!(
            lines,
            vec![
                "x + y >= 1",
                "s: sos1 { x, y }",
                "sos2 { 0 * x, 2.5 * y, -1 * z }",
                "sos1 {}"
            ]
        );
        assert_eq!(compile(&shown).sos_constraints(), model.sos_constraints());
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn hovers_reach_inside_sets() {
        let source = "min 0\ns.t.\n    sos2(i in 0..len(t)) { t[i] * l_i } for k in 0..1\nwhere\n    let t = [1, 2]\ndefine\n    l_i as Real for i in 0..2";
        let parsed = RoocParser::new(source.to_string()).parse().unwrap();
        let tokens = parsed.create_token_type_map(&vec![], &IndexMap::new());
        let member = source.find("l_i }").unwrap() as u32;
        let weight = source.find("t[i]").unwrap() as u32;
        assert!(tokens.contains_key(&member), "no type for the member");
        assert!(tokens.contains_key(&weight), "no type for the weight");
    }

    const PIECEWISE: &str = "min a + b\ns.t.\n    pw: sos2(i in 0..len(t)) { t[i] * l_i }\n    sum(i in 0..len(t)) { l_i } = 1\n    sos1 { b, a }\nwhere\n    let t = [0.0, 1.5, 4.0]\ndefine\n    l_i as NonNegativeReal(0, 1) for i in 0..len(t)\n    a, b as Boolean";

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn sets_reach_the_linear_model() {
        let linear = linearize(PIECEWISE);
        let sets = linear.sos_constraints();
        assert_eq!(sets.len(), 2);

        assert_eq!(sets[0].name(), "pw");
        assert_eq!(sets[0].kind(), SosKind::Sos2);
        assert_eq!(
            linear_members(&linear, &sets[0]),
            vec![("l_0", 0.0), ("l_1", 1.5), ("l_2", 4.0)]
        );

        //members keep the order they were written in, not the column order
        assert_eq!(sets[1].name(), "");
        assert_eq!(sets[1].kind(), SosKind::Sos1);
        assert_eq!(
            linear_members(&linear, &sets[1]),
            vec![("b", 1.0), ("a", 2.0)]
        );

        //the sets are no rows
        assert_eq!(linear.constraints().len(), 1);
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn a_variable_used_only_in_a_set_is_part_of_the_linear_model() {
        let linear = linearize("min x\ns.t.\n    sos1 { x, y }\ndefine\n    x, y as Real(0, 1)");
        assert_eq!(linear.variables(), &vec!["x".to_string(), "y".to_string()]);
        assert_eq!(
            linear_members(&linear, &linear.sos_constraints()[0]),
            vec![("x", 1.0), ("y", 2.0)]
        );
    }

    #[test]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    fn the_printed_linear_model_compiles_back_to_the_same_sets() {
        let first = linearize(PIECEWISE);
        let printed = first.to_string();
        assert!(printed.contains("pw: sos2 { 0 * l_0, 1.5 * l_1, 4 * l_2 }"));
        assert!(printed.contains("sos1 { b, a }"));
        let second = linearize(&printed);
        assert_eq!(first.variables(), second.variables());
        assert_eq!(first.sos_constraints(), second.sos_constraints());
    }

    #[test]
    fn a_piecewise_linear_function_is_minimized_on_one_segment() {
        //f through (0, 0), (1, 3), (2, 1), (3, 4) at x = 1.5: on the segment
        //from 1 to 2 it is 2, while the relaxation mixes the breakpoints 0
        //and 2 and gets 0.75
        let linear = linearize(
            "min sum(i in 0..len(t)) { f[i] * l_i }\ns.t.\n    sum(i in 0..len(t)) { l_i } = 1\n    sum(i in 0..len(t)) { t[i] * l_i } = 1.5\n    sos2(i in 0..len(t)) { t[i] * l_i }\nwhere\n    let t = [0.0, 1.0, 2.0, 3.0]\n    let f = [0.0, 3.0, 1.0, 4.0]\ndefine\n    l_i as NonNegativeReal(0, 1) for i in 0..len(t)",
        );
        let solution = solve_milp_lp_problem(&linear)
            .unwrap()
            .into_solution()
            .unwrap();
        assert!((solution.value() - 2.0).abs() < 1e-7);
    }

    #[test]
    fn members_without_finite_bounds_do_not_compile() {
        let error = Linearizer::linearize(compile(
            "min x\ns.t.\n    pick: sos1 { x, y, z }\n    z <= 4\ndefine\n    x as Real(0, 1)\n    y, z as NonNegativeReal",
        ))
        .unwrap_err();
        match error {
            LinearizationError::UnboundedSosMember { set, variables } => {
                assert_eq!(set, "pick");
                //x is declared bounded and z is bounded by its row
                assert_eq!(variables, vec!["y".to_string()]);
            }
            other => panic!("expected an unbounded member, got {other}"),
        }
    }

    #[test]
    fn bounds_implied_by_the_rows_are_enough_for_a_set() {
        let linear = linearize(
            "max x + y\ns.t.\n    sos1 { x, y }\n    x <= 5\n    x + y <= 8\ndefine\n    x, y as NonNegativeReal",
        );
        let solution = solve_milp_lp_problem(&linear)
            .unwrap()
            .into_solution()
            .unwrap();
        //y alone reaches 8, x alone only 5
        assert!((solution.value() - 8.0).abs() < 1e-7);
    }

    #[test]
    fn an_infeasible_model_with_a_set_still_compiles() {
        //the contradiction stops bound propagation, which leaves y without
        //an upper bound: that is the solver's outcome to report, not a
        //missing bound
        let linear = linearize(
            "min x\ns.t.\n    x >= 2\n    x <= 1\n    y <= 3\n    sos1 { x, y }\ndefine\n    x, y as NonNegativeReal",
        );
        assert!(matches!(
            solve_milp_lp_problem(&linear),
            Err(SolverError::Infeasible)
        ));
    }
}
