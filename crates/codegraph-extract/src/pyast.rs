//! The syntax tree of a Python file in the flat table of `tsast`, with the annotations that are written as strings read as the types they name.

use crate::ts;
use crate::tsast::{names, table_of, Field, Id};

/// A Python file's table.
pub type Ast = crate::tsast::Ast<P>;

names! {
    /// What a node of a Python file is.
    P, Other;
    Module "module", Identifier "identifier", DottedName "dotted_name", Str "string", Concatenated "concatenated_string", Interpolation "interpolation",
    Integer "integer", Float "float", True "true", False "false", NoneValue "none", Ellipsis "ellipsis",
    Import "import_statement", ImportFrom "import_from_statement", ImportFuture "future_import_statement", RelativeImport "relative_import", ImportPrefix "import_prefix",
    AliasedImport "aliased_import", WildcardImport "wildcard_import",
    ExpressionStatement "expression_statement", Assert "assert_statement", Return "return_statement", Raise "raise_statement", Delete "delete_statement",
    Pass "pass_statement", Break "break_statement", Continue "continue_statement", Global "global_statement", Nonlocal "nonlocal_statement",
    If "if_statement", Elif "elif_clause", Else "else_clause", For "for_statement", While "while_statement",
    Try "try_statement", Except "except_clause", ExceptGroup "except_group_clause", Finally "finally_clause",
    With "with_statement", WithClause "with_clause", WithItem "with_item", AsPattern "as_pattern", AsTarget "as_pattern_target",
    Match "match_statement", Case "case_clause", CasePattern "case_pattern", ClassPattern "class_pattern", KeywordPattern "keyword_pattern",
    UnionPattern "union_pattern", DictPattern "dict_pattern", SplatPattern "splat_pattern",
    Function "function_definition", Class "class_definition", Decorated "decorated_definition", Decorator "decorator", Lambda "lambda",
    Parameters "parameters", LambdaParameters "lambda_parameters", TypedParameter "typed_parameter", DefaultParameter "default_parameter",
    TypedDefaultParameter "typed_default_parameter", ListSplatPattern "list_splat_pattern", DictSplatPattern "dictionary_splat_pattern",
    KeywordSeparator "keyword_separator", PositionalSeparator "positional_separator", TypeParameters "type_parameter",
    Block "block", Assignment "assignment", Augmented "augmented_assignment", Walrus "named_expression", TypeAlias "type_alias_statement",
    PatternList "pattern_list", TuplePattern "tuple_pattern", ListPattern "list_pattern", ExpressionList "expression_list",
    Attribute "attribute", Subscript "subscript", Slice "slice", Call "call", Arguments "argument_list", KeywordArgument "keyword_argument",
    ListSplat "list_splat", DictSplat "dictionary_splat", ParenSplat "parenthesized_list_splat",
    Paren "parenthesized_expression", Conditional "conditional_expression", Boolean "boolean_operator", Not "not_operator",
    Binary "binary_operator", Unary "unary_operator", Comparison "comparison_operator", Await "await", Yield "yield",
    List "list", Set "set", Tuple "tuple", Dictionary "dictionary", Pair "pair",
    ListComprehension "list_comprehension", SetComprehension "set_comprehension", DictComprehension "dictionary_comprehension", Generator "generator_expression",
    ForIn "for_in_clause", IfClause "if_clause",
    Type "type", GenericType "generic_type", UnionType "union_type", MemberType "member_type", ConstrainedType "constrained_type", SplatType "splat_type",
    Error "ERROR",
    WordAsync "async", WordFrom "from", WordIs "is", WordIsNot "is not", WordEquals "==", WordDiffers "!=", WordIn "in", WordNotIn "not in", WordAnd "and", WordOr "or", WordBar "|",
}

/// The names of `typing` whose brackets hold types wherever they stand.
const HOLDERS: [&str; 34] = [
    "Union", "Optional", "List", "Dict", "Set", "FrozenSet", "Tuple", "Type", "Callable", "Sequence", "MutableSequence", "Mapping", "MutableMapping", "Iterable", "Iterator", "Generator",
    "AsyncIterable", "AsyncIterator", "AsyncGenerator", "Awaitable", "Coroutine", "Collection", "Container", "Deque", "DefaultDict", "OrderedDict", "ContextManager", "AsyncContextManager",
    "Generic", "Protocol", "ClassVar", "Final", "Concatenate", "Annotated",
];

/// Parse one text into its table. @param source: the text.
fn parsed(source: &str) -> Option<Ast> {
    let grammar = crate::langs::grammar_for("python")?;
    let tree = crate::stack::with_error_tolerance(true, || ts::parse(&grammar, "python", source)).ok()?;
    of_tree(&tree, source)
}

/// The table of a tree. @param tree: the parser's tree; @param source: the text it was read from.
fn of_tree(tree: &ts::Tree, source: &str) -> Option<Ast> {
    table_of(tree, source, |kind, named, field, _, _| {
        if named {
            !matches!(kind, "comment" | "string_start" | "string_content" | "string_end" | "escape_sequence" | "escape_interpolation" | "line_continuation" | "type_conversion" | "format_specifier")
        } else {
            matches!(kind, "async" | "from") || matches!(field, Field::Operator | Field::Operators)
        }
    })
}

/// Read a Python file. @param source: its text.
pub fn read(source: &str) -> Option<Ast> {
    let ast = parsed(source)?;
    Some(with_types(ast))
}

/// The table of a file that is parsed. @param tree: the parser's tree; @param source: its text.
pub(crate) fn file_of(tree: &ts::Tree, source: &str) -> Option<Ast> {
    of_tree(tree, source).map(with_types)
}

/// The table with the quotes gone from the types that are written as strings; each byte stays where it was. @param ast: the table.
fn with_types(ast: Ast) -> Ast {
    let quoted = quoted_types(&ast);
    if quoted.is_empty() {
        return ast;
    }
    let mut text = ast.source.to_string().into_bytes();
    for (start, end, width) in quoted {
        text[start..start + width].fill(b' ');
        text[end - width..end].fill(b' ');
    }
    let plain = String::from_utf8(text).ok().and_then(|text| parsed(&text));
    plain.filter(|plain| plain.is_whole || !ast.is_whole).unwrap_or(ast)
}

/// The strings that stand for a type: their range, and how many quotes they have at each end. @param ast: the table.
fn quoted_types(ast: &Ast) -> Vec<(usize, usize, usize)> {
    (0..ast.len() as Id)
        .filter(|id| ast.kind(*id) == P::Str && ast.children(*id).next().is_none())
        .filter_map(|id| {
            let text = ast.text(id);
            let width = if text.starts_with("\"\"\"") || text.starts_with("'''") { 3 } else { 1 };
            let inner = text.get(width..text.len().checked_sub(width)?)?;
            let is_plain = text.starts_with(['"', '\'']) && !inner.trim().is_empty() && !inner.contains(['\\', '\n', '\r']);
            let (start, end) = ast.range(id);
            (is_plain && stands_for_type(ast, id)).then_some((start, end, width))
        })
        .collect()
}

/// Whether what a string says is a type. @param ast: the table; @param id: the string.
fn stands_for_type(ast: &Ast, id: Id) -> bool {
    let mut inner = id;
    for outer in ast.ancestors(id) {
        match ast.kind(outer) {
            P::Subscript | P::GenericType => {
                let Some(holder) = ast.children(outer).next() else { return false };
                let name = ast.text(holder).rsplit('.').next().unwrap_or("");
                let list = ast.child_of(outer, P::TypeParameters);
                let is_first = ast.children(list.unwrap_or(outer)).find(|c| *c != holder).is_some_and(|first| contains(ast, first, id));
                match name {
                    _ if holder == inner => return false,
                    "Literal" | "LiteralString" => return false,
                    "Annotated" => return is_first,
                    _ if HOLDERS.contains(&name) => return true,
                    _ => {}
                }
            }
            P::Type if ast.kind(ast.parent(outer)) == P::TypeParameters => {}
            P::Type => return true,
            P::KeywordArgument => return ast.child(outer, Field::Name).is_some_and(|n| ast.text(n) == "bound"),
            P::Arguments => {
                let called = ast.child(ast.parent(outer), Field::Function).map_or("", |f| ast.text(f).rsplit('.').next().unwrap_or(""));
                return called == "cast" && ast.children(outer).next() == Some(inner);
            }
            P::Tuple | P::List | P::Binary | P::Paren | P::TypeParameters | P::UnionType | P::ExpressionList => {}
            _ => return false,
        }
        inner = outer;
    }
    false
}

/// Whether a node is another or inside it. @param ast: the table; @param outer: the outer node; @param inner: the inner one.
pub fn contains(ast: &Ast, outer: Id, inner: Id) -> bool {
    inner >= outer && inner < ast.after(outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nodes of a kind as text. @param ast: the table; @param kind: the kind.
    fn all(ast: &Ast, kind: P) -> Vec<&str> {
        (0..ast.len() as Id).filter(|id| ast.kind(*id) == kind).map(|id| ast.text(id)).collect()
    }

    #[test]
    fn a_type_in_quotes_is_read_as_a_type() {
        let source = "x: \"Foo[Bar]\" = cast('A.B', \"C\")\ndef f(a: List['D'], b: Literal['e'], c=\"F\", d: Annotated['K', 'l'] = 1) -> '''G''': pass\ny = Optional[\"H\"]; z[\"I\"]\nT = TypeVar('T', bound='J')\n";
        let ast = read(source).unwrap();
        assert!(ast.is_whole);
        assert_eq!(ast.source.len(), source.len());
        assert_eq!(all(&ast, P::Str), ["\"C\"", "'e'", "\"F\"", "'l'", "\"I\"", "'T'"]);
        assert!(all(&ast, P::Identifier).contains(&"J"));
    }

    #[test]
    fn words_that_change_a_meaning_are_nodes() {
        let ast = read("async def f():\n    yield from x\n    if a is not None and b not in c: pass\n").unwrap();
        for kind in [P::WordAsync, P::WordFrom, P::WordIsNot, P::WordNotIn, P::WordAnd] {
            assert_eq!(all(&ast, kind).len(), 1, "{kind:?}");
        }
    }
}
