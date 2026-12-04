import { describe, expect, it } from "vitest";

import { LinearModel, RoocRunnablePipe, SosKind, type SerializedLinearSosConstraint } from "../src/index";
import { PipeDataType, Pipes, type SerializedLinearModel } from "../src/pkg/rooc";

const source = `
max 3x + 2y + 4z
s.t.
    x + z <= 4
    y + z <= 5
define
    x, y, z as NonNegativeReal
`;

describe("Linear models", () => {
    it("store only the nonzero coefficients of each constraint", () => {
        const pipe = new RoocRunnablePipe();
        for (const step of [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe]) {
            pipe.addPipeByName(step);
        }
        const linear = pipe.run(source).unwrap().at(-1);
        if (linear?.type !== PipeDataType.LinearModel) {
            throw new Error("expected a linear model");
        }

        expect(linear.data.getVariables()).toEqual(["x", "y", "z"]);
        const [first, second] = linear.data.getConstraints();
        expect(first.getIndices()).toEqual([0, 2]);
        expect(first.getValues()).toEqual([1, 1]);
        expect(first.getCoefficients()).toEqual([1, 0, 1]);
        expect(second.getIndices()).toEqual([1, 2]);
        expect(second.getCoefficients()).toEqual([0, 1, 1]);
    });

    it("cross into JavaScript pipes as sparse rows and come back", () => {
        const pipe = new RoocRunnablePipe();
        for (const step of [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe]) {
            pipe.addPipeByName(step);
        }
        let serialized: SerializedLinearModel | undefined;
        pipe.addPipe((data) => {
            if (data.type !== "LinearModel") {
                throw new Error("expected a linear model");
            }
            serialized = data.value;
            return data;
        });
        pipe.addPipeByName(Pipes.MILPSolverPipe);
        const solution = pipe.run(source).unwrap().at(-1);

        expect(serialized?.constraints.map((c) => [c.indices, c.values])).toEqual([
            [[0, 2], [1, 1]],
            [[1, 2], [1, 1]],
        ]);
        expect(serialized?.constraints[0]).not.toHaveProperty("coefficients");
        // the model handed back by the pipe is read again by the solver
        if (solution?.type !== PipeDataType.MILPSolution) {
            throw new Error("expected a solution");
        }
        expect(solution.data.value).toBeCloseTo(22);
    });

    it("accept a serialized model without special ordered sets from a JavaScript pipe", () => {
        const pipe = new RoocRunnablePipe();
        for (const step of [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe]) {
            pipe.addPipeByName(step);
        }
        pipe.addPipe((data) => {
            if (data.type !== "LinearModel") {
                throw new Error("expected a linear model");
            }
            expect(data.value.sos_constraints).toEqual([]);
            // the shape of models serialized before sets existed
            const { sos_constraints: _, ...old } = data.value;
            return { type: "LinearModel", value: old };
        });
        pipe.addPipeByName(Pipes.MILPSolverPipe);
        const solution = pipe.run(source).unwrap().at(-1);
        if (solution?.type !== PipeDataType.MILPSolution) {
            throw new Error("expected a solution");
        }
        expect(solution.data.value).toBeCloseTo(22);
    });
});

// the piecewise-linear function through (0, 0), (1, 2), (2, 1) at x = 1.5,
// mixing the first and last point would give 0.75 instead of 1.5
const piecewise = `
min 2 * l_1 + l_2
s.t.
    l_0 + l_1 + l_2 = 1
    at: l_1 + 2 * l_2 = 1.5
    pw: sos2 { 0 * l_0, 1 * l_1, 2 * l_2 }
    sos1 { l_0, l_2 }
define
    l_0, l_1, l_2 as NonNegativeReal(0, 1)
`;

function linearize(source: string): LinearModel {
    const pipe = new RoocRunnablePipe();
    for (const step of [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe]) {
        pipe.addPipeByName(step);
    }
    const linear = pipe.run(source).unwrap().at(-1);
    if (linear?.type !== PipeDataType.LinearModel) {
        throw new Error("expected a linear model");
    }
    return linear.data;
}

function solve(source: string, steps: Pipes[]): number {
    const pipe = new RoocRunnablePipe();
    for (const step of [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe, ...steps]) {
        pipe.addPipeByName(step);
    }
    const solution = pipe.run(source).unwrap().at(-1);
    if (solution?.type !== PipeDataType.MILPSolution) {
        throw new Error("expected a solution");
    }
    return solution.data.value;
}

describe("Special ordered sets of linear models", () => {
    it("are read through wrappers", () => {
        const linear = linearize(piecewise);
        const variables = linear.getVariables();
        const [pw, pick] = linear.getSosConstraints();

        expect(linear.getSosConstraints()).toHaveLength(2);
        expect(pw.getName()).toBe("pw");
        expect(pw.getKind()).toBe(SosKind.Sos2);
        expect(pw.getIndices().map((index) => variables[index])).toEqual(["l_0", "l_1", "l_2"]);
        expect(pw.getWeights()).toEqual([0, 1, 2]);
        expect(pick.getName()).toBe("");
        expect(pick.getKind()).toBe(SosKind.Sos1);
        expect(pick.getWeights()).toEqual([1, 2]);
        expect(linear.stringify()).toContain("pw: sos2 { 0 * l_0, 1 * l_1, 2 * l_2 }");
    });

    it("are lowered to binaries and rows that keep the optimum", () => {
        const linear = linearize(piecewise);
        const lowered = linear.lowerSos().unwrap();

        expect(lowered.getSosConstraints()).toEqual([]);
        expect(lowered.getVariables().slice(0, 3)).toEqual(["l_0", "l_1", "l_2"]);
        expect(lowered.getVariables().length).toBeGreaterThan(3);
        expect(lowered.getVariables().slice(3).every((name) => name.startsWith("$sos_"))).toBe(true);
        expect(lowered.getConstraints().length).toBeGreaterThan(linear.getConstraints().length);
        // the original model is not changed
        expect(linear.getSosConstraints()).toHaveLength(2);

        expect(solve(piecewise, [Pipes.MILPSolverPipe])).toBeCloseTo(1.5);
        expect(solve(piecewise, [Pipes.SosLoweringPipe, Pipes.MILPSolverPipe])).toBeCloseTo(1.5);
    });

    it("leave a model without sets unchanged when lowered", () => {
        const linear = linearize(source);
        const lowered = linear.lowerSos().unwrap();

        expect(lowered.getVariables()).toEqual(linear.getVariables());
        expect(lowered.stringify()).toBe(linear.stringify());
    });

    it("report malformed sets of a serialized model when lowered", () => {
        const pipe = new RoocRunnablePipe();
        for (const step of [Pipes.CompilerPipe, Pipes.PreModelPipe, Pipes.ModelPipe, Pipes.LinearModelPipe]) {
            pipe.addPipeByName(step);
        }
        pipe.addPipe((data) => {
            if (data.type !== "LinearModel") {
                throw new Error("expected a linear model");
            }
            const set: SerializedLinearSosConstraint = {
                name: "twice",
                kind: { type: "Sos1" },
                indices: [0, 0],
                weights: [1, 2],
            };
            return { type: "LinearModel", value: { ...data.value, sos_constraints: [set] } };
        });
        pipe.addPipeByName(Pipes.SosLoweringPipe);
        const result = pipe.run(source);

        expect(result.isErr()).toBe(true);
        if (result.isOk()) {
            throw new Error("expected an error");
        }
        expect(result.error.error).toContain("twice");
        const lastModel = result.error.context.at(-1);
        if (lastModel?.type !== PipeDataType.LinearModel) {
            throw new Error("expected the linear model in the context");
        }
        const lowered = lastModel.data.lowerSos();
        expect(lowered.isErr()).toBe(true);
        if (lowered.isOk()) {
            throw new Error("expected an error");
        }
        expect(lowered.error).toContain("twice");
    });
});
