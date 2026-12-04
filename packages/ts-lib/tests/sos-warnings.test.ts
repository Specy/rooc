import { describe, expect, it } from "vitest";

import { LinearModel, RoocRunnablePipe, type SerializedSosWarning } from "../src/index";
import { PipeDataType, Pipes } from "../src/pkg/rooc";

const indicators = `max x_0 + x_1
s.t.
    link_i: x_i <= 4 * b_i for i in 0..2
    sum(i in 0..2) { x_i } <= 6
    pick: b_0 + b_1 <= 1
define
    x_i as NonNegativeReal(0, 10) for i in 0..2
    b_i as Boolean for i in 0..2`;

const piecewise = `min f
s.t.
    convexity: l_0 + l_1 + l_2 = 1
    segment: y_0 + y_1 = 1
    l_0 <= y_0
    l_1 <= y_0 + y_1
    l_2 <= y_1
    f = 3 * l_1 + l_2
define
    l_i as NonNegativeReal for i in 0..3
    y_i as Boolean for i in 0..2
    f as Real`;

const compilerSteps = [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe];

function linearize(source: string): LinearModel {
    const pipe = new RoocRunnablePipe();
    for (const step of compilerSteps) {
        pipe.addPipeByName(step);
    }
    const linear = pipe.run(source).unwrap().at(-1);
    if (linear?.type !== PipeDataType.LinearModel) {
        throw new Error("expected a linear model");
    }
    return linear.data;
}

function lines(warning: SerializedSosWarning): number[] {
    return warning.spans.map((span) => span.start_line);
}

describe("Special ordered set warnings", () => {
    it("point at the source lines of a compiled model", () => {
        const warnings = linearize(indicators).getSosWarnings();

        expect(warnings).toHaveLength(1);
        const [warning] = warnings;
        expect(warning.kind).toEqual({ type: "Sos1" });
        expect(warning.pattern).toEqual({ type: "IndicatorBounded" });
        expect(warning.variables).toEqual(["x_0", "x_1"]);
        expect(warning.rows.map((row) => row.name)).toEqual(["pick", "link_0", "link_1"]);
        expect(warning.rows.map((row) => row.span?.start_line)).toEqual([5, 3, 3]);
        // the statement with a trailing `for` is listed once
        expect(lines(warning)).toEqual([5, 3]);
        expect(warning.spans[0].start_column).toBe(5);
        const pick = warning.spans[0];
        expect(indicators.slice(pick.start, pick.start + pick.len)).toBe("pick: b_0 + b_1 <= 1");
        expect(warning.message).toContain("`sos1 { x_0, x_1 }`");
        expect(warning.message).toContain("\"pick\"");
        expect(Object.keys(warning).sort()).toEqual(["kind", "message", "pattern", "rows", "spans", "variables"]);
    });

    it("name unnamed rows by their line", () => {
        const [warning] = linearize(piecewise).getSosWarnings();

        expect(warning.kind).toEqual({ type: "Sos2" });
        expect(warning.pattern).toEqual({ type: "ConvexCombination" });
        expect(warning.variables).toEqual(["l_0", "l_1", "l_2"]);
        expect(warning.rows.map((row) => row.name)).toEqual(["convexity", "segment", "", "", ""]);
        expect(lines(warning)).toEqual([3, 4, 5, 6, 7]);
        expect(warning.message).toContain("`sos2 { l_0, l_1, l_2 }`");
        expect(warning.message).toContain("(line 5)");
    });

    it("lose their spans when the model went through a JavaScript pipe", () => {
        const pipe = new RoocRunnablePipe();
        for (const step of compilerSteps) {
            pipe.addPipeByName(step);
        }
        pipe.addPipe((data) => data);
        const linear = pipe.run(indicators).unwrap().at(-1);
        if (linear?.type !== PipeDataType.LinearModel) {
            throw new Error("expected a linear model");
        }

        const [warning] = linear.data.getSosWarnings();
        expect(warning.variables).toEqual(["x_0", "x_1"]);
        expect(warning.rows.map((row) => row.name)).toEqual(["pick", "link_0", "link_1"]);
        expect(warning.rows.map((row) => row.index)).toEqual(
            linearize(indicators).getSosWarnings()[0].rows.map((row) => row.index),
        );
        expect(warning.spans).toEqual([]);
        // serde_wasm_bindgen turns None into undefined
        expect(warning.rows.every((row) => row.span === undefined)).toBe(true);
    });

    it("are empty for a model with nothing to rewrite", () => {
        expect(linearize("max x + y\ns.t.\n    x + y <= 1\ndefine\n    x, y as Boolean").getSosWarnings()).toEqual([]);
    });
});
