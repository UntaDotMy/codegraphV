# TypeScript and JavaScript types

What a call in a script reaches is read from the types that the project writes, as TypeScript's own checker reads them. The reader is `crates/codegraph-resolve/src/ts_types/`; no compiler and no `node_modules` are needed. `ts_types::settle` is asked for every `calls` and `instantiates` reference of a `.ts`, `.tsx`, `.js` or `.jsx` file before the strategies that go by names.

## The answers

| Answer | What becomes of the reference |
|---|---|
| `Declared` | An edge to each declaration it reaches, up to 8: a call on a union reaches one in each of its members. Overloads are one target. |
| `Held` | The project declares what is called, but it holds a value (a property, a variable, a parameter). The answer of the other strategies is taken only when it names that declaration or is at least 0.85 sure. |
| `Outside` | It reaches nothing that the project declares, such as `Array.prototype.map` or a package that is not in the repository. No edge, whatever has the same name. |
| `Unknown` | The types do not say. The other strategies answer. |

A framework that gives a call a meaning of its own keeps it. An answer is never a guess: whatever cannot be worked out is `Unknown`, and an `Unknown` part of a type makes the whole question `Unknown` where the part could change the answer.

## What is read

- Imports and re-exports of every kind: ES modules, `import A = B.C`, `export =`, namespaces, `declare module`, workspace packages, a package that imports itself by its name, CommonJS (`module.exports = { a, b }`, `exports.a = …`, `require`). Two modules that give out different things under one name through `export *` give out neither.
- Declared types, inferred returns, type arguments and their inference, overloads, `this` types, `ThisType<…>`, mapped, conditional and indexed types, index signatures, tuples and rest parameters.
- The types that the parameters of a callback get from where it is passed.
- Narrowing by `typeof`, `instanceof`, `in`, comparisons, `switch`, type guards (`value is Kind`, `this is Kind`) and early returns. `instanceof` goes by what a class says it is, not by its shape.
- JavaScript as TypeScript reads it: JSDoc (`@param`, `@returns`, `@type`, `@typedef`, `@callback`, `@import`, `@template`, …), constructor functions, `Ctor.prototype.m = …`, `Ctor.prototype = { … }`, `util.inherits`, properties that methods put on `this`, what is assigned to a variable later. A TypeScript project reads no JavaScript of its own unless its configuration says so.
- JavaScript's built-in objects from `ts_types/lib.d.ts`, a short description of the members that calls go through.

## The parts

| File | What is in it |
|---|---|
| `codegraph-extract/src/tsast.rs` | The syntax tree as one flat table that can be kept and shared |
| `codegraph-extract/src/jsdoc.rs` | Puts the types of JSDoc where TypeScript has them; no line moves |
| `ts_types/names.rs` | The names a file declares, imports and gives out, by scope |
| `ts_types/ty.rs` | What a type is, and what is put in the place of its parameters |
| `ts_types/check.rs` | The questions and their limits |
| `ts_types/check/lookup.rs` | What a name, an import or a member of a module stands for |
| `ts_types/check/written.rs` | Types that are written |
| `ts_types/check/parameters.rs`, `inference.rs` | Type parameters and what a call puts in their place |
| `ts_types/check/members.rs` | Members of classes, interfaces, objects and constructor functions |
| `ts_types/check/values.rs`, `lists.rs` | What a declaration holds; arrays, tuples and promises |
| `ts_types/check/calls.rs` | Which signature is meant, and what it gives |
| `ts_types/check/expected.rs`, `expressions.rs` | The type of an expression, and what its place expects of it |
| `ts_types/check/narrowing.rs` | What the checks before a place say about a value |

## Details that decide answers

- An implementation behind overloads cannot be called as itself, so only the overloads are looked at; the edge goes to the function as one target.
- A list that is spread into a call may be empty, so the parameters that the call needs stand before it. A tuple counts as its elements.
- A callback fits a parameter only if that can be called, and takes as many arguments.
- `run.bind(…)` is still `run`; `run.call(…)` and `run.apply(…)` give what `run` gives. `Object.create(x)` has every member of `x`.
- `this.x = null` in a constructor only makes room for what comes later, so the later assignment says the type.
- In a loop, another round may have put something else into a variable: an assignment before the loop then says nothing.
- A check outside a function says nothing about a variable that may change before the function runs.
- What a page or a program puts on its global object (`globalThis`, `global`, `window`, `self`) may be the project's own, so a name that is not found there is `Unknown`, not `Outside`.
- In a file that could not be parsed whole, as one with Flow's types, every answer is `Unknown`.

## Limits

Questions that come back to themselves end as TypeScript's do: a circular part is `Unknown` and is asked again once what it waits for is known, so the answer does not depend on which call was asked first. `FUEL` (100,000 steps for one call) and `DEEPEST` (160 questions inside each other) bound the work, so code of any depth is read with a small stack. `FILES_LIMIT` bounds the parsed files that a worker keeps; the parsed files of one run are shared between the workers.

## How it is checked

- `crates/codegraph-core/tests/typed_calls.rs` indexes small projects in `typed_calls/*.txt` whose lines name what they reach. The marks were compared with TypeScript's checker.
- `crates/codegraph-resolve/tests/ts_types.rs` has chains, rings and nesting of great depth, a small stack, and the same question in different orders.
- `crates/codegraph-resolve/examples/ts_truth.rs` asks for the type of an expression in an indexed project, or compares the answers with a file of calls that a compiler resolved:

```text
cargo run --release -p codegraph-resolve --example ts_truth -- ROOT DB x -e 'src/app.ts:12:client.get'
```
