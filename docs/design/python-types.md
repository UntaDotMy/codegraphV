# Python types

What a call in a Python file reaches is read from the annotations, the assignments and the `return` statements it depends on, through any number of files. The reader is `crates/codegraph-resolve/src/py_types/`; no Python and no installed packages are needed. `py_types::answer` is asked for every `calls` and `instantiates` reference of a `.py` or `.pyi` file before the strategies that go by names. TypeScript and JavaScript have a reader of their own ([TypeScript and JavaScript types](typescript-types.md)); both share the engine that asks questions (`questions.rs`), the parsed files (`source_files.rs`) and what becomes of an answer (`type_answers.rs`).

## The answers

| Answer | What becomes of the reference |
|---|---|
| `Declared` | An edge to each function, method or class it reaches, up to 8. A name whose definition is a `def` or a `class` leads there, decorated or not. A variable leads to what its value stands for: `start = car.start; start()` reaches `Car.start`, and calling an instance reaches its `__call__`. Overloads are one target, their implementation. |
| `Held` | The project declares what is called, but it holds a value that is not known; or one of the things it may be is not the project's and the rest is not known. The answer of the other strategies is taken only when it names that declaration or is at least 0.85 sure. |
| `Outside` | It reaches nothing that the project declares, such as `list.append` or a package that is not in the repository. No edge, whatever has the same name. |
| `Unknown` | The code does not say. The other strategies answer. |

The rules of the Python frameworks go by how a class is named, so they answer only where the types do not. An answer is never a guess, and in a file that could not be parsed whole every answer is `Unknown`.

## What is read

- **Scopes** as Python has them: functions, classes, comprehensions, `global` and `nonlocal`, a class's names that its methods do not see, names that only a branch binds. Of two definitions of which only one runs (`if`/`else`, `try`/`except`) both count.
- **Imports** of every kind: relative ones, packages with and without `__init__.py`, `src/` layouts, `from x import *` with and without `__all__`, imports in functions and under `TYPE_CHECKING`, a module that several imports bind bit by bit (`import a.b`). A module that no folder of the project can be is `Outside`; one that the project's own names could mean, but that is not there, is `Unknown`.
- **Annotations**: strings, `X | None`, `Optional`, `Union`, `Annotated`, `Callable`, `Literal`, `type[X]`, `Self`, type variables of both spellings with their bounds, `Protocol`, `TypedDict`, `NamedTuple`, `dataclass` fields.
- **What is not annotated**: what a function returns or yields, what a variable or an attribute is given anywhere in its class, a parameter's default, what a class above declares for the same parameter, the fixtures of pytest by the name of a parameter.
- **Flow**: the value that a variable, or a member such as `self.engine`, has at that place, through loops, `with`, `try`, `match`, walrus, `del` and early returns; a name of the code around a function is followed through that function too.
- **Tests** that tell values apart: `isinstance`, `is None`, truth, `==`, `in`, `callable`, `TypeGuard` and `TypeIs`, patterns of `match`.
- **Classes**: the order in which Python looks through the bases, `super()`, metaclasses, properties and other descriptors, `__getattr__`, operators (`a + b` gives what `__add__` gives), `__iter__`, `__enter__`, `__getitem__` and the rest, enumerations.
- **Decorators** give what they return: `functools.wraps`, `contextmanager`, `lru_cache`, `cached_property` and those of the project. One that says nothing about what it gives leaves the function as it is. `f = wrap(f)` after the definition is read like `@wrap` above it.
- **Python's own library** from `py_types/lib/*.pyi`: `builtins`, `typing`, `collections`, `contextlib`, `contextvars`, `functools`, `itertools`, `enum`, `dataclasses`, `asyncio`, `copy`, `weakref` and `unittest`, as far as a value of the project can pass through them, and `pytest.raises`. The other modules are `Outside`.

## The parts

| File | What is in it |
|---|---|
| `codegraph-extract/src/pyast.rs` | The syntax tree as one flat table that can be kept and shared |
| `codegraph-extract/src/pyshape.rs` | What a sync compares: the names a file declares, and what their types are read from |
| `py_types/names.rs` | The names a file binds, by scope |
| `py_types/ty.rs` | What an expression can be, and what is put in the place of type variables |
| `py_types/check.rs` | The questions |
| `py_types/check/lookup.rs` | Where a name leads: bindings, imports, modules |
| `py_types/check/flow.rs`, `narrowing.rs` | What a variable is at one place, and what the tests before it tell |
| `py_types/check/written.rs` | What an annotation means |
| `py_types/check/expressions.rs`, `calls.rs` | What an expression is, and what a call gives |
| `py_types/check/members.rs` | Members of classes, instances and modules |
| `py_types/check/parameters.rs`, `inference.rs` | What a parameter is; type variables and what a call puts in their place |

## Details that decide answers

- An attribute that a class only gives a value (`self._set = self._set_slow`), and that a class below defines as a method, reaches both.
- A loop that starts with `x = None` and gives `x` a value later: at the top of the loop `x` is either.
- `x = Foo()` in a method says what `self.x` is in every method; where one of them gives it `None`, that is left out, for nothing can be called on it.
- A function that comes back to itself (`return make(n - 1)`) gives what its other ways out give.
- An instance of a class that inherits from outside the project has members that nobody knows: a method the project does not define is `Outside`, not a guess.
- A branch for another platform or another version of Python counts like any other.
- `type("Sub", (Base,), {…})` gives a class that is read as `Base`.
- `self.x = self.x.copy()` alone does not say what `self.x` is: the classes above do.
- A method that a class has from outside or from its metaclass in the project is the metaclass's.

## Limits

The limits are those of the TypeScript reader: `FUEL` and `DEEPEST` in `questions.rs` bound the work for one call, so code of any depth is read with a small stack, and a circular question is settled in rounds, so an answer does not depend on which call was asked first. `FILES_LIMIT` bounds the parsed files a worker keeps.

An unannotated parameter without a default says nothing. A value that a package from outside hands back (`@click.group(cls=AppGroup)`) is `Outside`, even where it is made from a class of the project.

## How it is checked

- `crates/codegraph-core/tests/typed_calls.rs` indexes the small projects in `typed_calls/py_*.txt`, whose lines name what they reach. The marks were compared with Pyright's answers.
- Click, Flask, HTTPX, Requests and Rich were compared call by call with what Pyright and jedi resolve, with the platform set to Linux and to Windows: 9,585 of 9,591 calls into the project have their edge, and one edge is not among Pyright's answers (it names one of two definitions of a function that depends on the platform).
- FastAPI and Django were measured once the reader was written, and what they showed was corrected: 7,897 of 7,897 and 71,621 of 71,622 calls into the project have their edge. The one that is missing passes through a package that is not in the repository. FastAPI has no edge that Pyright does not name, Django 49: 42 of them are the classes in the table of serializers from which one is taken by name, where Pyright goes by the type written beside it.
- Random edits of the five projects, each followed by a sync, left the same index as a fresh one.
- `crates/codegraph-resolve/examples/py_truth.rs` prints the type of an expression in an indexed project:

```text
cargo run --release -p codegraph-resolve --example py_truth -- ROOT DB 'app/main.py:12:client.get'
```
