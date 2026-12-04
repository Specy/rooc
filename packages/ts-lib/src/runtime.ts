import type {SerializedIterable, SerializedPrimitive, SerializedPrimitiveKind} from "./pkg/rooc.js";
import Fuse from 'fuse.js'

export const PrimitiveKind = {
    Number: {type: 'Number'},
    Integer: {type: 'Integer'},
    PositiveInteger: {type: 'PositiveInteger'},
    String: {type: 'String'},
    Iterable: <T extends SerializedPrimitiveKind>(value: T) => ({type: 'Iterable', value} as const),
    Graph: {type: 'Graph'},
    GraphEdge: {type: 'GraphEdge'},
    GraphNode: {type: 'GraphNode'},
    Tuple: <T extends SerializedPrimitiveKind>(value: T[]) => ({type: 'Tuple', value} as const),
    Boolean: {type: 'Boolean'},
    Undefined: {type: 'Undefined'},
    Any: {type: 'Any'},
} as const


export type ExtractReturnArgs<T extends [string, SerializedPrimitiveKind][]> = {
    [K in keyof T]: T[K] extends [string, infer Type extends SerializedPrimitiveKind]
        ? Type
        : never;
};


export type ExtractArgTypes<T extends [string, SerializedPrimitiveKind][]> = {
    [K in keyof T]: T[K] extends [string, infer Type extends SerializedPrimitiveKind]
        ? Type extends { type: 'Iterable' }
            ? { type: 'Iterable', value: (SerializedIterable & { type: `${Type['value']['type']}s` }) }
            : SerializedPrimitive & { type: Type['type'] }
        : never;
};

//TODO remember to put this back in whenever they are updated, the runtime is supposed to not import anything from the compiler
export enum PipeDataType {
    String = 0,
    Parser = 1,
    PreModel = 2,
    Model = 3,
    LinearModel = 4,
    StandardLinearModel = 5,
    Tableau = 6,
    OptimalTableau = 7,
    OptimalTableauWithSteps = 8,
    RealSolution = 9,
    MILPSolution = 10,
}

export enum Pipes {
    CompilerPipe = 0,
    PreModelPipe = 1,
    ModelPipe = 2,
    LinearModelPipe = 3,
    StandardLinearModelPipe = 4,
    TableauPipe = 5,
    RealPipe = 6,
    StepByStepSimplexPipe = 7,
    MILPSolverPipe = 8,
    AutoSolverPipe = 9,
    SosLoweringPipe = 10,
}

export type NamedParameter = {
    name: string;
    value: SerializedPrimitiveKind;
}
export type RuntimeFunction<T extends NamedParameter[], R extends SerializedPrimitiveKind> = {
    name: string;
    description?: string;
    type: "RuntimeFunction";
    parameters: T;
    returns: R;
}

export function makeRuntimeFunction<T extends NamedParameter[], R extends SerializedPrimitiveKind>(name: string, parameters: T, returns: R, description?: string): RuntimeFunction<T, R> {
    return {name, parameters, returns, type: "RuntimeFunction", description};
}


export const FN_lenOfIterable = makeRuntimeFunction("len", [
        {
            name: "of_iterable",
            value: {
                type: "Iterable",
                value: {
                    type: "Any"
                }
            }
        },
    ],
    {type: "PositiveInteger"},
    "Returns the length of the iterable"
)
export const FN_enumerateArray = makeRuntimeFunction("enumerate", [
        {
            name: "of_iterable",
            value: {
                type: "Iterable",
                value: {
                    type: "Any"
                }
            }
        },
    ],
    {
        type: "Iterable",
        value: {
            type: "Tuple",
            value: [{type: "Any"}, {type: "PositiveInteger"}]
        }
    },
    "Enumerates the iterable, returning a tuple of the element and its index"
)

export const FN_edges = makeRuntimeFunction("edges", [
        {name: "of_graph", value: {type: "Graph"}}
    ],
    {type: "Iterable", value: {type: "GraphEdge"}},
    "Returns the edges of a graph"
)

export const FN_nodes = makeRuntimeFunction("nodes", [
        {name: "of_graph", value: {type: "Graph"}}
    ],
    {type: "Iterable", value: {type: "GraphNode"}},
    "Returns the nodes of a graph"
)
export const FN_neigh_edges = makeRuntimeFunction("neigh_edges", [
        {name: "of_node", value: {type: "GraphNode"}},
    ],
    {type: "Iterable", value: {type: "GraphEdge"}},
    "Returns the neighbour edges of a node"
)

export const FN_neigh_edges_of = makeRuntimeFunction("neigh_edges_of", [
        {name: "of_node_name", value: {type: "String"}},
        {name: "in_graph", value: {type: "Graph"}},
    ],
    {type: "Iterable", value: {type: "GraphEdge"}},
    "Returns the neighbour edges of a node name in a graph"
)

export const FN_zip = makeRuntimeFunction("zip", [
        {name: "arg1", value: {type: "Iterable", value: {type: "Any"}}},
        {name: "arg2", value: {type: "Iterable", value: {type: "Any"}}},
    ],
    {type: "Iterable", value: {type: "Tuple", value: [{type: "Any"}, {type: "Any"}]}},
    "Zips two or more iterables together, returning a tuple of the elements, the length of the resulting iterable is the length of the shortest iterable"
)

export const FN_rangeArray = makeRuntimeFunction("range", [
        {
            name: "from",
            value: {
                type: "Integer"
            }
        },
        {
            name: "to",
            value: {
                type: "Integer"
            }
        },
        {
            name: "to_inclusive",
            value: {
                type: "Boolean"
            }
        },
    ],
    {
        type: "Iterable",
        value: {
            type: "Integer"
        }
    },
    "Returns an iterable of integers from `from` to `to` (inclusive or exclusive)"
);

export const FN_difference = makeRuntimeFunction("difference", [
        {name: "first", value: {type: "Iterable", value: {type: "Any"}}},
        {name: "second", value: {type: "Iterable", value: {type: "Any"}}},
    ],
    {type: "Iterable", value: {type: "Any"}},
    "Returns the difference of two iterables"
)

export const FN_union = makeRuntimeFunction("union", [
        {name: "first", value: {type: "Iterable", value: {type: "Any"}}},
        {name: "second", value: {type: "Iterable", value: {type: "Any"}}},
    ],
    {type: "Iterable", value: {type: "Any"}},
    "Returns the union of two iterables"
)

export const FN_intersection = makeRuntimeFunction("intersection", [
        {name: "first", value: {type: "Iterable", value: {type: "Any"}}},
        {name: "second", value: {type: "Iterable", value: {type: "Any"}}},
    ],
    {type: "Iterable", value: {type: "Any"}},
    "Returns the intersection of two iterables"
)

function variant(name: string, fun: RuntimeFunction<NamedParameter[], SerializedPrimitiveKind>){
    return {...fun, name}
}

export const ROOC_RUNTIME_FUNCTIONS = new Map<string, RuntimeFunction<NamedParameter[], SerializedPrimitiveKind>>([
    [FN_lenOfIterable.name, FN_lenOfIterable],
    [FN_enumerateArray.name, FN_enumerateArray],
    ["enum", variant("enum", FN_enumerateArray)],
    [FN_edges.name, FN_edges],
    ["E", variant("E", FN_edges)],
    [FN_nodes.name, FN_nodes],
    ["V", variant("V",FN_nodes)],
    [FN_neigh_edges.name, FN_neigh_edges],
    ["N", variant("N", FN_neigh_edges)],
    [FN_neigh_edges_of.name, FN_neigh_edges_of],
    ["N_of", variant("N_of", FN_neigh_edges_of)],
    [FN_rangeArray.name, FN_rangeArray],
    [FN_zip.name, FN_zip],
    [FN_difference.name, FN_difference],
    [FN_union.name, FN_union],
    [FN_intersection.name, FN_intersection],
])

export type RuntimeBlockScopedFunction = {
    type: "RuntimeBlockScopedFunction";
    name: string;
    description: string;
}

function makeRuntimeBlockScopedFunctionEntry(name: string, description: string): [string, RuntimeBlockScopedFunction] {
    return [name, {type: "RuntimeBlockScopedFunction", name, description}]
}

export const RUNTIME_BLOCK_SCOPED_FUNCTIONS = new Map([
    makeRuntimeBlockScopedFunctionEntry("sum", "Expands the inner expression into a sum of all elements"),
    makeRuntimeBlockScopedFunctionEntry("prod", "Expands the inner expression into a product of all elements"),
    makeRuntimeBlockScopedFunctionEntry("min", "Expands the inner expression into the minimum of all elements"),
    makeRuntimeBlockScopedFunctionEntry("max", "Expands the inner expression into the maximum of all elements"),
    makeRuntimeBlockScopedFunctionEntry("avg", "Expands the inner expression into the average of all elements"),
    makeRuntimeBlockScopedFunctionEntry("all", "Logic conjunction of all elements, true when every element is true"),
    makeRuntimeBlockScopedFunctionEntry("conjunction", "Logic conjunction of all elements, true when every element is true, alias of all"),
    makeRuntimeBlockScopedFunctionEntry("any", "Logic disjunction of all elements, true when at least one element is true"),
    makeRuntimeBlockScopedFunctionEntry("disjunction", "Logic disjunction of all elements, true when at least one element is true, alias of any"),
    makeRuntimeBlockScopedFunctionEntry("xor", "Logic exclusive disjunction of all elements, true when an odd number of elements is true"),
    makeRuntimeBlockScopedFunctionEntry("exclusive_disjunction", "Logic exclusive disjunction of all elements, true when an odd number of elements is true, alias of xor"),
])

export type RuntimeBlockFunction = {
    type: "RuntimeBlockFunction";
    name: string;
    description: string;
}

function makeRuntimeBlockFunctionEntry(name: string, description: string): [string, RuntimeBlockFunction] {
    return [name, {type: "RuntimeBlockFunction", name, description}]
}

export const RUNTIME_BLOCK_FUNCTIONS = new Map([
    makeRuntimeBlockFunctionEntry("min", "Computes the inner expression as the minimum of all elements"),
    makeRuntimeBlockFunctionEntry("max", "Computes the inner expression as the maximum of all elements"),
    makeRuntimeBlockFunctionEntry("avg", "Computes the inner expression as the average of all elements"),
    makeRuntimeBlockFunctionEntry("abs", "Computes the absolute value of the inner expression"),
    makeRuntimeBlockFunctionEntry("all", "Logic conjunction of the elements, true when every element is true"),
    makeRuntimeBlockFunctionEntry("conjunction", "Logic conjunction of the elements, true when every element is true, alias of all"),
    makeRuntimeBlockFunctionEntry("any", "Logic disjunction of the elements, true when at least one element is true"),
    makeRuntimeBlockFunctionEntry("disjunction", "Logic disjunction of the elements, true when at least one element is true, alias of any"),
    makeRuntimeBlockFunctionEntry("xor", "Logic exclusive disjunction of the elements, true when an odd number of elements is true"),
    makeRuntimeBlockFunctionEntry("exclusive_disjunction", "Logic exclusive disjunction of the elements, true when an odd number of elements is true, alias of xor"),
])

/**
 * A statement of the s.t. section that is not a comparison, such as a special
 * ordered set. Unlike the block functions, it is not an expression: it is a
 * whole constraint line. Its name stays a valid variable name.
 */
export type RuntimeConstraintForm = {
    type: "RuntimeConstraintForm";
    name: string;
    description: string;
    /** A short ROOC snippet that shows how the form is written */
    example: string;
}

function makeRuntimeConstraintFormEntry(name: string, description: string, example: string): [string, RuntimeConstraintForm] {
    return [name, {type: "RuntimeConstraintForm", name, description, example}]
}

export const RUNTIME_CONSTRAINT_FORMS = new Map([
    makeRuntimeConstraintFormEntry(
        "sos1",
        "Special ordered set of type 1: at most one of the listed variables is nonzero. Members are variables, or constant * variable where the constant is the weight that orders them; without weights the written order is used. Weights are all or nothing. A scoped form `sos1(i in 0..n) { x_i }` makes one set over the whole range, a trailing `for` makes one set per iteration",
        "sos1 { x, y, z }\npick_i: sos1 { a_i, b_i } for i in 0..n\nsos1(i in 0..n) { x_i }"
    ),
    makeRuntimeConstraintFormEntry(
        "sos2",
        "Special ordered set of type 2: at most two of the listed variables are nonzero, and they are adjacent in the order of their weights, as in a piecewise-linear function. Members are variables, or constant * variable where the constant is the weight; without weights the written order is used. Weights are all or nothing and must be distinct. A scoped form `sos2(i in 0..n) { t[i] * l_i }` makes one set over the whole range, a trailing `for` makes one set per iteration",
        "sos2 { 0 * l_0, 2.5 * l_1, 4 * l_2 }\npw: sos2(i in 0..len(t)) { t[i] * l_i }"
    ),
])

export const RUNTIME_FUNCTIONS = ROOC_RUNTIME_FUNCTIONS.values()
export const RUNTIME_BLOCK_SCOPED_FUNCTION_NAMES = RUNTIME_BLOCK_SCOPED_FUNCTIONS.values()
export const RUNTIME_SCOPED_FUNCTION_NAMES = RUNTIME_BLOCK_FUNCTIONS.values()
export const RUNTIME_CONSTRAINT_FORM_NAMES = RUNTIME_CONSTRAINT_FORMS.values()

export const ROOC_RUNTIME_TOKENS = [
    ...RUNTIME_FUNCTIONS,
    ...RUNTIME_BLOCK_SCOPED_FUNCTION_NAMES,
    ...RUNTIME_SCOPED_FUNCTION_NAMES,
    ...RUNTIME_CONSTRAINT_FORM_NAMES,
]

const fuzzer = new Fuse(ROOC_RUNTIME_TOKENS, {
    keys: ["name"],
    threshold: 0.3,
    includeMatches: true,
    isCaseSensitive: false,
    shouldSort: true,
})


export function findRoocCompletionTokens(text: string) {
    return fuzzer.search(text).map(r => r.item)
}

export type PossibleCompletionToken = typeof ROOC_RUNTIME_TOKENS[number]

export function findRoocExactToken(text: string): PossibleCompletionToken | undefined {
    return ROOC_RUNTIME_TOKENS.find(t => t.name === text)
}


export type BuiltinType = {
    type: SerializedPrimitiveKind;
    description: string;
}

function makeBuiltinTypeEntry(type: SerializedPrimitiveKind, description: string): [string, BuiltinType] {
    return [type.type, {type, description}]
}

export const BUILTIN_TYPES_MAP = new Map([
    makeBuiltinTypeEntry({type: "Boolean"}, "A boolean value. can be defiend by `true` or `false`"),
    makeBuiltinTypeEntry({type: "Integer"}, "A integer"),
    makeBuiltinTypeEntry({type: "PositiveInteger"}, "A positive integer"),
    makeBuiltinTypeEntry({type: "Number"}, "A floating point number"),
    makeBuiltinTypeEntry({type: "String"}, "A string, can be defined by `\"...\"`"),
    makeBuiltinTypeEntry({type: "Any"}, "Any value"),
    makeBuiltinTypeEntry({
        type: "Iterable",
        value: {type: "Any"}
    }, "An iterable of a value, usually an array, defined as a comma separated list of values in square brackets `[]`, e.g. `[1,2,3]`"),
    makeBuiltinTypeEntry({type: "Tuple", value: []}, "A tuple of values"),
    makeBuiltinTypeEntry({type: "Graph"}, "A graph, can be defined as `Graph { ... }` where inside the brackets there are a list of nodes and it's adjacent edges, e.g. \n```rust\nGraph {\n    A -> [B:10, C],\n    B -> [C:2],\n    C\n}\n```"),
    makeBuiltinTypeEntry({type: "GraphNode"}, "A node of a graph"),
    makeBuiltinTypeEntry({type: "GraphEdge"}, "An edge of a graph"),
])
export const BUILTIN_TYPE = BUILTIN_TYPES_MAP.values()
const ALL = [
    ...ROOC_RUNTIME_TOKENS,
    ...BUILTIN_TYPE,
]
export const documentationFuzzer = new Fuse(ALL, {
    keys: ["name", "type", "description"],
    threshold: 0.5,
    includeMatches: true,
    isCaseSensitive: false,
    shouldSort: true,
})

export function findRoocDocumentation(text: string) {
    return documentationFuzzer.search(text).map(r => r.item)
}

function makePipeDescriptionEntry(type: Pipes, name: string, description: string, input: PipeDataType, output: PipeDataType) {
    return {
        type,
        name,
        description,
        input,
        output
    } as PipeDescription
}

export type PipeDescription = {
    type: Pipes;
    name: string;
    description: string;
    input: PipeDataType;
    output: PipeDataType;
}
export const pipeDescriptions = {
    [Pipes.CompilerPipe]: makePipeDescriptionEntry(
        Pipes.CompilerPipe,
        "Compiler",
        "Compiles the code",
        PipeDataType.String,
        PipeDataType.Parser
    ),
    [Pipes.PreModelPipe]: makePipeDescriptionEntry(
        Pipes.PreModelPipe,
        "Pre Model",
        "Generates a model from the compiler output",
        PipeDataType.Parser,
        PipeDataType.PreModel
    ),
    [Pipes.ModelPipe]: makePipeDescriptionEntry(
        Pipes.ModelPipe,
        "Model",
        "Run the Pre Model to generate the static model",
        PipeDataType.PreModel,
        PipeDataType.Model
    ),
    [Pipes.LinearModelPipe]: makePipeDescriptionEntry(
        Pipes.LinearModelPipe,
        "Linear model",
        "Transforms the model into a linear model",
        PipeDataType.Model,
        PipeDataType.LinearModel
    ),
    [Pipes.StandardLinearModelPipe]: makePipeDescriptionEntry(
        Pipes.StandardLinearModelPipe,
        "Standard linear model",
        "Transforms the linear model into a model in standard form",
        PipeDataType.LinearModel,
        PipeDataType.StandardLinearModel
    ),
    [Pipes.TableauPipe]: makePipeDescriptionEntry(
        Pipes.TableauPipe,
        "Tableau for simplex",
        "Transforms the standard linear model into a tableau that can be used in the simplex algorithm, it creates artificial variables to find the initial basis",
        PipeDataType.StandardLinearModel,
        PipeDataType.Tableau
    ),
    [Pipes.RealPipe]: makePipeDescriptionEntry(
        Pipes.RealPipe,
        "Real solver",
        "Runs a real variable solver to find the optimal solution, the variables must be real or non negative real",
        PipeDataType.LinearModel,
        PipeDataType.RealSolution
    ),
    [Pipes.StepByStepSimplexPipe]: makePipeDescriptionEntry(
        Pipes.StepByStepSimplexPipe,
        "Simplex solver with steps",
        "Runs the simplex algorithm to find the optimal solution and returns the tableau at each step",
        PipeDataType.Tableau,
        PipeDataType.OptimalTableauWithSteps
    ),

    [Pipes.MILPSolverPipe]: makePipeDescriptionEntry(
        Pipes.MILPSolverPipe,
        "MILP solver",
        "Runs a solver that allows for real, integer and binary variables to find the optimal solution.",
        PipeDataType.LinearModel,
        PipeDataType.MILPSolution
    ),
    [Pipes.AutoSolverPipe]: makePipeDescriptionEntry(
        Pipes.AutoSolverPipe,
        "Auto solver",
        "Automatically picks the best solver to run for this model",
        PipeDataType.LinearModel,
        PipeDataType.MILPSolution
    ),
    [Pipes.SosLoweringPipe]: makePipeDescriptionEntry(
        Pipes.SosLoweringPipe,
        "SOS lowering",
        "Rewrites the special ordered sets (sos1, sos2) as binary variables and constraints, for solvers that do not support them. The added variables are named $sos_bin_0, $sos_bin_1, ...",
        PipeDataType.LinearModel,
        PipeDataType.LinearModel
    ),
} satisfies Record<Pipes, PipeDescription>

function makePipeDataEntry(type: PipeDataType, name: string, description: string) {
    return {
        type,
        name,
        description
    } as PipeDataDescription
}


export type PipeDataDescription = {
    type: PipeDataType;
    name: string;
    description: string;
}

export const pipeDataDescriptions = {
    [PipeDataType.String]: makePipeDataEntry(PipeDataType.String, "String", "A string"),
    [PipeDataType.Parser]: makePipeDataEntry(PipeDataType.Parser, "Parser", "The ROOC parser"),
    [PipeDataType.PreModel]: makePipeDataEntry(PipeDataType.PreModel, "Pre Model", "The parsed model"),
    [PipeDataType.Model]: makePipeDataEntry(PipeDataType.Model, "Model", "The compiled model"),
    [PipeDataType.LinearModel]: makePipeDataEntry(PipeDataType.LinearModel, "Linear Model", "The linear model"),
    [PipeDataType.StandardLinearModel]: makePipeDataEntry(PipeDataType.StandardLinearModel, "Standard Linear Model", "The linear model in standard form"),
    [PipeDataType.Tableau]: makePipeDataEntry(PipeDataType.Tableau, "Tableau", "The tableau for the simplex algorithm"),
    [PipeDataType.OptimalTableau]: makePipeDataEntry(PipeDataType.OptimalTableau, "Optimal Tableau", "The tableau after running the simplex algorithm"),
    [PipeDataType.OptimalTableauWithSteps]: makePipeDataEntry(PipeDataType.OptimalTableauWithSteps, "Optimal Tableau with Steps", "The tableau at each step of the simplex algorithm"),
    [PipeDataType.RealSolution]: makePipeDataEntry(PipeDataType.RealSolution, "Real Solution", "The optimal solution of a linear model where variables have real values"),
    [PipeDataType.MILPSolution]: makePipeDataEntry(PipeDataType.MILPSolution, "MILP Solution", "The optimal solution of a linear model where variables are either real, boolean or integer"),
} satisfies Record<PipeDataType, PipeDataDescription>
