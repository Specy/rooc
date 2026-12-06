<script lang="ts">
    import SyntaxHighlighter from '$cmp/SyntaxHighlighter.svelte';
    import Card from '$cmp/layout/Card.svelte';
    import Column from '$cmp/layout/Column.svelte';
    import {createRoocFunctionSignature, roocFunctionToRuntimeFunction} from '$src/lib/Rooc/RoocUtils';
    import {
        pipeDataDescriptions,
        pipeDescriptions,
        ROOC_RUNTIME_FUNCTIONS, RUNTIME_BLOCK_FUNCTIONS,
        RUNTIME_BLOCK_SCOPED_FUNCTIONS, RUNTIME_CONSTRAINT_FORMS,
    } from "@specy/rooc/runtime";
    import Separator from "$cmp/misc/Separator.svelte";
    import Row from "$cmp/layout/Row.svelte";
    import {roocJsStd} from "$lib/Rooc/roocJsStd";
    import {getDataOfPipe, getDescriptionOfPipe, PIPE_DESCRIPTIONS} from "$lib/appPipes/pipeDescriptions";
    let functions = [
        ...ROOC_RUNTIME_FUNCTIONS.values(),
        ...roocJsStd().map(roocFunctionToRuntimeFunction)
    ];
    let blockFunctions = RUNTIME_BLOCK_FUNCTIONS.values();
    let blockScopedFunctions = RUNTIME_BLOCK_SCOPED_FUNCTIONS.values();
    let constraintForms = RUNTIME_CONSTRAINT_FORMS.values();
</script>

<h2 id="functions">Functions</h2>
<Column gap="0.5rem">
    <Column style="margin-bottom: 1rem;" gap="0.4rem">
        They are functions that accept parameters and return a value, you can use them inside blocks,
        assignments or in expressions
        <br/>
        <Card padding="0.8rem" style="overflow-x: auto">
            <SyntaxHighlighter  language="rooc" source={'x * len(A) <= 2'}/>
        </Card>
    </Column>
    {#each functions as fun}
        <Card padding="0.8rem" gap='0.2rem'>
            <SyntaxHighlighter
                    style="overflow-x: auto; padding-bottom: 0.5rem"
                    language="typescript"
                    source={createRoocFunctionSignature(fun)}
            />
            {fun.description}
        </Card>
    {/each}
</Column>
<Separator/>
<h2 id="block_functions">Block functions</h2>
<Column gap="0.5rem">
    <Column gap="0.4rem" style="margin-bottom: 1rem;">
        They are blocks which have one or more expressions separated by a comma, they will use those
        expressions to perform a transformation, like the avg (average) block
        <br/>
        <Card padding="0.8rem">
            <SyntaxHighlighter language="rooc" source={`avg {x_1, x_2, x_3}`} />
        </Card>
    </Column>
    {#each blockFunctions as fun}
        <Card padding="0.8rem" gap='0.2rem'>
            <SyntaxHighlighter
                    style="overflow-x: auto; padding-bottom: 0.5rem"
                    language="typescript"
                    source={createRoocFunctionSignature(fun)}
            />
            {fun.description}
        </Card>
    {/each}
</Column>
<Separator/>
<h2 id="block_scoped_functions">Block scoped functions</h2>
<Column gap="0.5rem">
    <Column gap="0.4rem" style="margin-bottom: 1rem;">
        They are function blocks, it has as parameters one or more iterators over iterable data, they
        will declare a variable (or more using tuples destructuring) for each iterator and then execute
        the block.
        <br/>
        If there are more than one iterators, they will behave as nested iterators, where the first iterator
        is the outermost one
        <br/>
        <Card padding="0.8rem" style="overflow-x: auto">
            <SyntaxHighlighter  language="rooc"
                               source={'sum(i in 0..len(A), el in A[i]) { x_i * el }'}/>
        </Card>
    </Column>
    {#each blockScopedFunctions as fun}
        <Card padding="0.8rem" gap='0.2rem'>
            <SyntaxHighlighter language="typescript"
            style="overflow-x: auto; padding-bottom: 0.5rem"

                               source={createRoocFunctionSignature(fun)}/>
            {fun.description}
        </Card>
    {/each}
</Column>
<Separator/>
<h2 id="constraint_forms">Constraint forms</h2>
<Column gap="0.5rem">
    <Column gap="0.4rem" style="margin-bottom: 1rem;">
        They are not expressions but whole constraints, written in the s.t. section like a comparison.
        Like other constraints they can be named and expanded with a trailing for.
        <br/>
        <Card padding="0.8rem" style="overflow-x: auto">
            <SyntaxHighlighter language="rooc" source={'pick: sos1 { x, y, z }'}/>
        </Card>
    </Column>
    {#each constraintForms as form}
        <Card padding="0.8rem" gap='0.2rem'>
            <SyntaxHighlighter language="rooc"
                               style="overflow-x: auto; padding-bottom: 0.5rem"
                               source={form.example}/>
            {form.description}
        </Card>
    {/each}
</Column>
<h2>
    Execution pipes
</h2>
<Column gap="0.5rem">
    <Column gap="0.4rem" style="margin-bottom: 1rem;">
        Other than the model, you can define an execution pipeline that you can customise to do what you need.
        <br/>
        There are some presets you can choose from, but in general, each pipe step has an input and produces an output,
        each step of the pipeline will be executed one after the other in the order they are defined, and each result
        will be
        shown as the output.
    </Column>
    {#each Object.keys(PIPE_DESCRIPTIONS) as pipe}
        <Card padding="0.8rem" gap="0.5rem">
            <Column gap="0.2rem">
                <Row>
                    <div style="width: 8ch">Name:</div>
                    <b>{getDescriptionOfPipe(pipe).name}</b>
                </Row>
                <Row>
                    <div style="width: 8ch">Input:</div>
                    <code>{getDataOfPipe(getDescriptionOfPipe(pipe).input).name}</code>
                </Row>
                <Row>
                    <div style="width: 8ch">Output:</div>
                    <code>{getDataOfPipe(getDescriptionOfPipe(pipe).output).name}</code>
                </Row>
            </Column>
            <div>
                {getDescriptionOfPipe(pipe).description}
            </div>
        </Card>
    {/each}
</Column>


<style>
    code {
        background-color: var(--secondary-10);
        padding: 0rem 0.4rem;
        display: flex;
        align-items: center;
        border-radius: 0.3rem;
    }
</style>