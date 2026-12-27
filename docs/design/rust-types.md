# Rust types

What a call in a Rust file reaches is read from the types of the code it stands in, through macros, traits and any number of files. The reader is `crates/codegraph-resolve/src/rs_types/`; no Rust, no `cargo` and no downloaded crates are needed. `rs_types::answers::answer` is asked for every call, every struct that is made and every function given as a value in a `.rs` file, before the strategies that go by names. Its siblings are [TypeScript and JavaScript types](typescript-types.md) and [Python types](python-types.md); what becomes of an answer (`type_answers.rs`) is the same for all three.

## The answers

| Answer | What becomes of the reference |
|---|---|
| `Declared` | An edge to the function, method or type it reaches. Code that a macro of the project makes counts for the place where its names were written; where one place stands for several calls, each has its edge. |
| `Outside` | It reaches nothing that the project declares, such as `Vec::push` or a function of a crate that is not in the repository, or the reader does not know what it reaches. No edge, whatever has the same name. |
| `Unknown` | The reader never came to that place: code that the build it reads for leaves out. The other strategies answer. |

A call on a value from another crate is `Outside`: what that crate declares is not known, and a method of the project with the same name is not a guess worth making. The rules of the Rust frameworks and the strategies that go by names answer only where the types do not.

## What is read

- **The project as cargo sees it**: every `Cargo.toml` of the repository, its library, programs, tests, examples and benches, the crates it depends on by path or as members of the workspace, renamed ones included. A crate from elsewhere is known by its name alone. A file that no `mod` names yet stands in the module that its path says.
- **One build**: Linux with every feature on, tests included, for that is where most code is there at once. `cfg`, `cfg_attr`, `cfg_if!` and `cfg_select!` are worked out for it. What is left out is read too, and counts where nothing else has the name, also inside the other one of two modules that have one name under opposite conditions.
- **Names** as the compiler finds them: modules in files and in line, `#[path]`, `use` with globs, renames, `self`, `super`, `crate` and re-exports in any order, visibility, the prelude, names that a block declares for itself, macros by their place in the text and `#[macro_export]`.
- **Macros**: `macro_rules!` of the project and of the standard library is expanded, a macro in what another gives included, and every token still says where it was written. Those that the compiler has built in (`format_args!`, `assert!`, `panic!`, `pin!` and so on) and `thread_local!` are read by what they give. The input of a macro from a crate that is not in the repository is read as what it looks like: items, statements, a list of expressions, or the arms of a `select!`. Of such crates only `pin_project!` and `#[pin_project]` are known by what they make.
- **Types**: generics with bounds and defaults, `where`, associated types and constants, `impl Trait`, `dyn Trait`, closures with the way they take what they capture, function pointers, `async`, slices, arrays, references with their mutability, `Self`, aliases.
- **Inference**: an expression whose type is not known yet leaves it open until something later says it, as in `let mut all = Vec::new(); all.push(Job::new()); all[0].run()`. Integer and floating-point literals, `?`, `await`, `return`, loops with a value and code that is never reached are read as the compiler reads them. A variable that holds a function reaches that function where it is called.
- **Methods**: by reference, by mutable reference and by value along the chain of `Deref`, the methods of a type before those of traits, only traits that are in sight, `impl`s for a reference, blanket `impl`s with their bounds, what `#[derive]` gives, operators and indexing.
- **The standard library**: `core`, `alloc` and `std` as they are declared, without the code in them (see below).

## The standard library

`codegraph-extract/src/rust/library.deflate` holds the declarations of the standard library of the Rust version that `rust-toolchain.toml` names: 11 MB of source without function bodies, private fields, documentation and tests, packed into 247 KB. What the library has only for itself on other systems than Linux is not among them. A thread of its own unpacks and reads it from the moment a run knows that there are Rust files, so it is there when the first reference is asked about. The index of it takes 40 MB while the run lasts. It is made with:

```text
rustup component add rust-src
cargo run --release -p codegraph-resolve --example pack_rust_library -- "$(rustc --print sysroot)/lib/rustlib/src/rust/library" crates/codegraph-extract/src/rust/library.deflate
```

It belongs with a change of `rust-toolchain.toml`. The standard library is Copyright (c) The Rust Project Contributors, under the Apache License 2.0 or the MIT license at the choice of whoever uses it; the README names it under *License*.

## The parts

| File | What is in it |
|---|---|
| `codegraph-extract/src/rust/lex.rs` | The tokens, each with the text and the place it was written in; mends the brackets of a file that is being written |
| `codegraph-extract/src/rust/parse.rs`, `tree.rs` | The syntax tree over a run of tokens, in the grammar of every edition |
| `codegraph-extract/src/rust/macros.rs` | What `macro_rules!` makes of its input |
| `codegraph-extract/src/rust/made.rs` | The functions and types that a file's own macros declare, for the graph's nodes |
| `codegraph-extract/src/rust/library.rs` | The standard library's declarations |
| `codegraph-extract/src/rsshape.rs` | What a sync compares: the names a file declares, and what their types are read from |
| `rs_types/cargo.rs` | The crates of the project |
| `rs_types/items.rs` | What the crates declare: modules, names, imports, `impl` blocks |
| `rs_types/projection.rs` | What `pin_project` adds to a type |
| `rs_types/ty.rs` | The types, and the ones still open |
| `rs_types/sigs.rs` | What a declaration says in types |
| `rs_types/solve.rs` | Which `impl` or bound gives a type a trait, and what the trait's own types are for it |
| `rs_types/code.rs` | The code of a function with its macros expanded |
| `rs_types/check.rs` | The types of statements and expressions |
| `rs_types/check/call.rs`, `method.rs`, `pattern.rs` | Calls and paths; which method a call reaches; patterns |
| `rs_types/answers.rs` | The answer to a reference |

Why not `tree-sitter`, which reads the files for the graph's nodes: its grammar leaves the input of a macro as loose tokens and does not say how `$x:expr` splits it, and a tree of text that a macro made has lost where its names were written. Of the calls that tokio makes to its own code, 24% stand in the input of a macro; of serde_json's, 27%.

## Details that decide answers

- A type parameter has the traits its bounds name and no others, so `T: Service` reaches `Service::call` and not one `impl` of it.
- What a type, a function or a method of another crate gives is taken to be made of what went into it. With `job: parking_lot::Mutex<Job>`, `job.lock().run()` reaches `Job::run`, and so does `?`, `await` or a `for` on such a value. If nothing that went in has the method, the call is `Outside`.
- A trait of another crate is known by the `impl` blocks that the project has for it: `impl Layer<S> for Auth` tells that `Layer` has `layer`, and a call through a bound reaches nothing in the project.
- Two definitions under opposite conditions (`#[cfg(unix)]`, `#[cfg(windows)]`) are both in the graph; a call reaches the one of the build that is read, and in code that this build leaves out the name rules answer.
- A method of the project that has the name of a method of `Iterator` or `Future` is reached only if the value's type has it: `map.next()` on a standard iterator is `Outside`.
- A `match` whose arms give different types that are one after coercion (`&[u8; 4]` and `&[u8]`, a function and a closure) gives that one.
- What `cfg(miri)`, a sanitizer or a build script decides counts as off, but for `target_pointer_width = "64"` and its kind.

## Limits

A function is read once and its calls are kept, so all references in it cost one pass. Work that does not end by itself is bounded: how deep macros may lie in each other (64) and how much they may make in one function (20,000 macros, 400,000 tokens for one), and how far one bound may lead to the next (24).

Not read:

- Procedural macros, but for the ones named above, so an item that only `#[some_macro]` makes has no declaration.
- The inside of a crate that is not in the repository, and `asm!`.
- An item without a node in the graph, so a call of it has no edge. The nodes of a file are made from that file alone and stand where a name is written: an item has one if it is written out in a macro's input, or if a macro of the same file takes its name from the input. It has none if the macro stands in another file (`units!(Celsius)`), or if the macro itself writes the name, as with `fn degrees` in a macro's `impl $name`. In the projects below that is 25 of 40,244 calls.

## How it is checked

- Extraction revision 32 adds declarations produced by macros. Rebuild an older index to include them. The sync comparison against the previous reader records 88 additional nodes in serde_json, 86 in tokio and 33 in the pinned codegraphV checkout. No nodes were removed and the synthesis inputs stayed the same. The comparison also covers changes to call targets and the recorded resolution method.
- `crates/codegraph-core/tests/typed_calls.rs` indexes the small projects in `typed_calls/rs_*.txt`, whose lines name what they reach. The projects compile, and the marks were compared with rust-analyzer's answers.
- Thirteen published projects were compared call by call with what rust-analyzer resolves on Linux with every feature on: axum, clap (`clap_builder`), handlebars, hyper, itertools, rayon, regex (`regex-automata`), reqwest, serde_json, tokio, toml_edit, ureq and url. 40,179 of 40,244 calls into the project have their edge, and 20 edges are not among its answers. A second edge to the same function under the opposite condition (19 in tokio) is not counted as wrong.
- Five of them were measured only once the reader was written: handlebars, rayon, reqwest, toml_edit and url. At first sight 99.3% of their 8,582 calls had their edge; what they showed was corrected since.
- What is still missed or wrong: assertions and mocks that other crates' macros make (`assert_ok!`, `mock!`), tuples of twelve with an `impl` each, and conversions into a type that only another crate's `impl` tells.
- Random edits of tokio and serde_json, each followed by a sync, left the same index as a fresh one. `crates/codegraph-core/tests/sync_moved_names.rs` holds the cases one by one, and the tests in `codegraph-extract/src/rsshape.rs` what an edit moves.
- `crates/codegraph-extract/tests/rust_items_in_macros.rs` checks which items of a macro have nodes, and that the packed library is read to the end of every file.
