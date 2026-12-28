# Go method calls

For a loop over a slice of anonymous structs, the reader follows the declared type of each named field into the loop body. For a package variable holding a function, it resolves the result type using the imports where the variable was declared. A struct that embeds only external types can still declare its own methods. Once those have been checked, a promoted method belongs to the external package.

The resolver asks about the type of a selector's receiver before matching the method name. It follows local bindings, declared package variables, imports, fields, embedded types and function results. The caller's scope determines which declaration an identifier names.

For a method on a named interface the target is its declaration, including a method promoted from an embedded interface. A receiver known to come from an external package contributes no edge to a local method with the same name. When the type remains unknown the other resolution strategies can still answer.

If a package has multiple declarations of a variable or function guarded by build constraints, the reader uses the same target order as function resolution. The first target compatible with the caller and a unique declaration selects its type. When declarations overlap, their types must agree.

The fixture in `crates/codegraph-core/tests/typed_calls/go_selectors.txt` covers an interface, a concrete implementation in another build, a field and an external receiver. The runtime uses project sources and the existing Go scope index. Go tooling is only used for validation.
