# A sync and the types that moved

A sync reads only the files that changed. What a call reaches, though, is read from the declarations of the names around it, through any number of files: when `interface Client { get(): Reply }` gets another return type, `client.get().text()` can reach another method in a file that nobody edited and that names neither `Client` nor `Reply`. A sync must leave the index as a full index of the same files would be, so it finds those references and asks them again.

## What is compared

Every file has one row in the table `file_shapes`: for each name the file declares, the hash of the name and the hash of what a type is read from in its declaration.

- For scripts (`codegraph-extract/src/shape.rs`) that is the declaration without what no type is read from: the body of a function that says what it returns, the value of a variable that says its type. An edit inside such a body moves nothing.
- For Python (`codegraph-extract/src/pyshape.rs`) it is likewise the declaration without what no type is read from. A function that says what it returns counts with its first line and what it gives to attributes; one that does not counts with what its `return` and `yield` read as well, followed back through its own variables. A class's members count by the class's name.
- For Rust (`codegraph-extract/src/rsshape.rs`) it is what the names of the file are declared with, read from its tokens and tree. A function counts with its first line, since that says what it returns; a type with its fields, an `impl` with the type and the trait it is for, a `use` with the path each name stands for, a `mod` with its conditions and its `#[path]`, a macro with all of it.
- For the other languages (`codegraph-extract/src/declared.rs`) it is the text of the declaration, found from the file's nodes without a parser.

A sync keeps the rows of the changed files from before, and compares. The names whose rows differ are the names that moved.

## Whose answers can differ

`codegraph-resolve/src/moved.rs` follows the names that moved through the declarations that name them, until no more do. What is left is a set of names. A reference is asked again when the function it is written in, or a class around it, names one of them, or for a script or a Python file the statement at the top of the file that holds it.

A script takes the type of a name only from the modules it imports. So in scripts the names are followed only through files that import, over any number of others, a file that the sync touched, or that imported one before it was removed. Files whose names are seen without an import (`declare global`, a script that is no module) can move anything, and then every script counts. A Python file can take a type from another without importing it (the fixtures of a `conftest.py`), so there every file counts that names what moved.

`from x import *` names nothing. When a Python file starts, stops or changes such an import, all the names of the module move that it hands on.

In Rust a name moves in one of two ways, and each goes on to other names by its own rule:

- It stands for something else now: an import, an alias, a module, a macro, a field's type. Everything that names it moves too, and what is found in a module or an enum that moved moves with it, whole file by whole file.
- It is still the same and something found through it is not: a type that has a new method, another field, another `Deref` target, or that got or lost a trait. What reads the type is asked again, and a name whose own type it is moves in this second way; an alias or an import of it does not stand for anything else.

A Rust file that is being written may lack a bracket or a quote. Its tokens are paired by how far the lines are set in, so the rest of the file keeps its names.

A Python or a Rust import is asked again as well as the calls: `from .mid import A` reaches another class when `mid.py` takes `A` from another module, and so does `use crate::A` behind a `pub use`. What a `Cargo.toml` says of names, libraries and dependencies is one text in the index's metadata; when it differs, every Rust reference is asked again.

`Resolver::references_answered_anew` asks those references and compares the answers with the edges there are. Only the ones that differ are taken out and resolved anew (`reopen_moved`), so a sync whose answers stay the same writes nothing. What the passes after resolution settled (inherited `this.` members, chained calls, parameter flow, synthesized edges) is settled again when a reference moved.

`CODEGRAPHV_NO_REBIND=1` turns the step off. `CODEGRAPHV_SYNTH_TIMINGS=1` prints `sync-moved-names` with the numbers of names, references asked and edges moved.

## How it is checked

- `crates/codegraph-core/tests/sync_moved_names.rs` has the cases by name.
- `cargo xtask sync-equivalence BASE HEAD` syncs real repositories with two builds and compares the two indexes: nodes, edges, unresolved references and synthesis inputs. The workflow `sync-equivalence.yml` runs it on every pull request that touches the sync, and prints wall time and peak memory for information. A change that means to alter an index declares every difference in `scripts/bench/sync-equivalence-expected.txt`: row by row, or, where more than 200 rows of a table differ, by their number and the SHA-256 digest of them all. One row more or less then fails the check.
