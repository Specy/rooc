import type {JsPipableData, LpAssignment, MILPValue, Pipes} from "@specy/rooc";
import type {Highs} from 'highs'
import type {DomainVariable, SerializedLinearModel} from "@specy/rooc/pkg";

export enum InternalPipe {
    HiGHS = 1000,
    HiGHSCplexLP = 1001,
    ToCplexLP = 1002,
}

export type AppPipe = Pipes | InternalPipe


export type ProjectPipe = {
    pipe: Pipes
    open: boolean
}

let highsPromise: Promise<Highs> | null = null

/**
 * Lazily loads HiGHS (JS glue + ~3.4MB wasm), memoized so concurrent callers share one fetch.
 * Every pipe that calls into `highs` must await this in its `loader` before `fn` runs.
 * Kept out of the root layout so marketing/docs pages never download the wasm.
 */
export function loadHighs(): Promise<Highs> {
    highsPromise ??= import('highs')
        .then(({default: highsLoader}) => highsLoader({
            locateFile(file: string): string {
                return '/wasm/' + file
            }
        }))
        .then(h => (highs = h))
        .catch(e => {
            // allow a later retry (e.g. after a transient network error)
            highsPromise = null
            throw e
        })
    return highsPromise
}

export const AppPipesMap = {
    [InternalPipe.HiGHS]: {
        loader: async () => {
            await loadHighs()
        },
        fn: highsSolver
    },
    [InternalPipe.ToCplexLP]: {
        loader: async () => {
        },
        fn: toCplexLp
    },
    [InternalPipe.HiGHSCplexLP]: {
        loader: async () => {
            await loadHighs()
        },
        fn: (data) => {
            if (data.type !== 'String') throw new Error('Invalid data type, expected String')
            return solveWithHIGHSUsingCplexLp(data.value, {})
        }
    }
}  satisfies Record<InternalPipe, { loader: () => Promise<void>, fn: (data: JsPipableData) => JsPipableData }>

/**
 * Wraps an internal pipe for RoocRunnablePipe. The runner reads only thrown strings,
 * an Error object reaches the user as "Error thrown in function", so the message is
 * rethrown as a string.
 */
export function runnableInternalPipe(fn: (data: JsPipableData) => JsPipableData) {
    return (data: JsPipableData): JsPipableData => {
        try {
            return fn(data)
        } catch (e) {
            throw e instanceof Error ? e.message : String(e)
        }
    }
}


let highs: Highs | null = null

/**
 * Formats a linear combination, values[k] is the coefficient of the variable names[indices[k]]
 */
function stringifyCoeffs(indices: number[], values: number[], names: string[]): string {
    let constraint = values.map((c, k) => {
        if (c === 0) return undefined
        return `${c >= 0 ? '+' : ''} ${c} ${names[indices[k]]}`
    }).filter(Boolean).join(' ')
    if (constraint.startsWith('+')) return constraint.slice(1).trim()
    return constraint.trim()
}


const comparisonMap = {
    "LessOrEqual": '<=',
    "GreaterOrEqual": '>=',
    "Equal": '=',
    "Less": '<',
    "Greater": '>'

} satisfies Record<string, string>

function stringifyCoeff(c: number | null | undefined, isLower: boolean): string {
    if (c === null || c === undefined) return isLower ? '-infinity' : 'infinity'
    if (c === -Infinity) return '-infinity'
    if (c === Infinity) return 'infinity'
    return c.toString()
}

export function highsSolver(data: JsPipableData): JsPipableData {
    if (data.type !== 'LinearModel') throw new Error('Invalid data type, expected LinearModel')
    if (!highs) throw new Error('HiGHS not loaded')
    // HiGHS has no special ordered sets: without this check it would solve the model
    // as if the sets were not there and return an assignment that breaks them
    if ((data.value.sos_constraints?.length ?? 0) > 0) {
        throw new Error('HiGHS does not support special ordered sets (sos1, sos2), add the "SOS lowering" pipe before the HiGHS solver')
    }
    const domain = data.value.domain
    const cplexLp = linearModelToLp(data.value)
    return solveWithHIGHSUsingCplexLp(cplexLp, domain)
}

function solveWithHIGHSUsingCplexLp(lp: string, domain: Record<string, DomainVariable>): JsPipableData {
    if (!highs) throw new Error('HiGHS not loaded')
    try {
        const solution = highs.solve(lp)
        const value = solution.ObjectiveValue
        const vars = Object.entries(solution.Columns).map(([name, value]) => {
            if (domain[name]?.as_type.type === "Boolean") return {
                name,
                value: {type: "Bool", value: castToBool(value.Primal)}
            }
            if (domain[name]?.as_type.type === "IntegerRange") return {
                name,
                value: {type: "Int", value: castToInt(value.Primal)}
            }
            return {name, value: {type: "Real", value: value.Primal}}
        }) as LpAssignment<MILPValue>[]
        const constraints = Object.fromEntries(solution.Rows.map(value => {
            return [value.Name, value.Primal]
        }))
        // the wasm side requires assignment_by_name, which the LpSolution type does not list yet
        const milpSolution = {
            assignment: vars,
            assignment_by_name: Object.fromEntries(vars.map(v => [v.name, v.value])),
            constraints,
            value: value
        }
        return {
            type: "MILPSolution",
            value: milpSolution
        }
    } catch (e) {
        console.error(e)
        throw e instanceof Error ? e : new Error(String(e))
    }

}


function toCplexLp(data: JsPipableData): JsPipableData {
    if (data.type !== 'LinearModel') throw new Error('Invalid data type, expected LinearModel')
    return {
        type: "String",
        value: linearModelToLp(data.value)
    }
}


function linearModelToLp(model: SerializedLinearModel): string {
    let names = {} as Record<string, number>
    const constraints = model.constraints.map((c, index) => {
        // unnamed rows still need a label in the LP file so solver output can reference them
        const base = c.name === "" ? `_c${index + 1}` : c.name
        const exists = names[base] !== undefined
        names[base] = (names[base] ?? 0) + 1
        const name = exists ? `${base}_${names[base]}` : base
        // a constraint lists only its nonzero coefficients
        return `${name}: ${stringifyCoeffs(c.indices, c.values, model.variables)} ${comparisonMap[c.constraint_type.type]} ${c.rhs}`
    })
    const bounds = model.variables.map(v => {
        const domain = model.domain[v].as_type
        if (domain.type === "IntegerRange" || domain.type === "NonNegativeReal" || domain.type === "Real") {
            return `${stringifyCoeff(domain.value[0], true)} <= ${v} <= ${stringifyCoeff(domain.value[1], false)}`
        }
        return undefined
    }).filter(Boolean)
    const binaryVars = model.variables.filter(v => model.domain[v].as_type.type === "Boolean")
    const integerVars = model.variables.filter(v => model.domain[v].as_type.type === "IntegerRange")
    //the objective is a single row, so it keeps a coefficient for every variable
    let objectiveStr = stringifyCoeffs(model.objective.map((_, i) => i), model.objective, model.variables)
    if (model.objective_offset !== 0) {
        const offset = model.objective_offset
        objectiveStr += ` ${offset >= 0 ? '+' : '-'} ${Math.abs(offset)}`
    }
    const sos = (model.sos_constraints ?? []).map((s, index) => {
        const base = s.name === "" ? `_sos${index + 1}` : s.name
        const exists = names[base] !== undefined
        names[base] = (names[base] ?? 0) + 1
        const name = exists ? `${base}_${names[base]}` : base
        const members = s.indices.map((v, k) => `${model.variables[v]}:${s.weights[k]}`)
        return `${name}: ${s.kind.type === "Sos1" ? 'S1' : 'S2'}:: ${members.join(' ')}`
    })
    const lpModel = `${model.optimization_type.type === "Max" ? 'Maximize' : 'Minimize'}
    obj: ${objectiveStr}
Subject To
    ${constraints.join('\n    ')}
${bounds.length > 0 ? 'Bounds\n    ' : ''}${bounds.join('\n    ')}
${integerVars.length > 0 ? 'General\n    ' : ''}${integerVars.join(' ')}
${binaryVars.length > 0 ? 'Binary\n     ' : ''}${binaryVars.join(' ')}
${sos.length > 0 ? 'SOS\n    ' : ''}${sos.join('\n    ')}`
    return lpModel.trim() + '\nEnd'
}


function castToBool(value: number): boolean {
    const delta = 1e-6
    return value > 0 + delta
}

function castToInt(value: number): number {
    return Math.round(value)
}

/**
 * Warms the HiGHS cache when the browser is idle. Only call this from editor routes.
 */
export function preloadHighs() {
    const warm = () => loadHighs().catch(e => console.warn('Failed to preload HiGHS', e))
    if (typeof requestIdleCallback === 'function') {
        requestIdleCallback(warm, {timeout: 5000})
    } else {
        setTimeout(warm, 2000)
    }
}
