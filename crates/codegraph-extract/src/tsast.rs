//! A compact syntax tree of a TypeScript or JavaScript file, for the resolver's type reading: one flat table of 24-byte rows that can be kept, shared and climbed cheaply, where the tree-sitter tree borrows its parser's memory and walks to every child.
//! Comments and punctuation are left out; the few words that change a declaration's meaning (`static`, `async`, …) are nodes of their own.

use crate::preparse::jsx_reserved::rename_reserved_jsx_names;
use crate::ts;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

/// A node's place in its file's table.
pub type Id = u32;

/// No node.
pub const NIL: Id = u32::MAX;

/// @param $doc: what the type is; @param $ty: its name; @param $other: what stands for any other text; @param $var: a kind; @param $text: how the grammar names it.
macro_rules! names {
    ($(#[$doc:meta])* $ty:ident, $other:ident; $($var:ident $text:literal),* $(,)?) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        #[repr(u8)]
        pub enum $ty { $other, $($var),* }
        impl $ty {
            /// The value for a grammar's name. @param text: the grammar's name.
            fn of(text: &str) -> $ty {
                match text { $($text => $ty::$var,)* _ => $ty::$other }
            }
        }
    };
}

names! {
    /// What a node is.
    K, Other;
    Program "program", Identifier "identifier", PropertyIdentifier "property_identifier",
    PrivateName "private_property_identifier", TypeIdentifier "type_identifier",
    ShorthandProperty "shorthand_property_identifier", ShorthandPattern "shorthand_property_identifier_pattern",
    This "this", Super "super", Str "string", StringFragment "string_fragment", Template "template_string", Number "number", Regex "regex",
    True "true", False "false", Null "null", Undefined "undefined",
    StatementBlock "statement_block", ExpressionStatement "expression_statement", ReturnStatement "return_statement",
    ThrowStatement "throw_statement", ContinueStatement "continue_statement", BreakStatement "break_statement",
    IfStatement "if_statement", ElseClause "else_clause", ForStatement "for_statement", ForInStatement "for_in_statement", WhileStatement "while_statement", DoStatement "do_statement",
    SwitchBody "switch_body", SwitchCase "switch_case", SwitchDefault "switch_default", CatchClause "catch_clause",
    LexicalDeclaration "lexical_declaration", UsingDeclaration "using_declaration", VariableDeclaration "variable_declaration", VariableDeclarator "variable_declarator",
    FunctionDeclaration "function_declaration", GeneratorDeclaration "generator_function_declaration", FunctionSignature "function_signature",
    FunctionExpression "function_expression", GeneratorExpression "generator_function", ArrowFunction "arrow_function",
    ClassDeclaration "class_declaration", AbstractClass "abstract_class_declaration", ClassExpression "class", ClassBody "class_body",
    ClassHeritage "class_heritage", ExtendsClause "extends_clause", ImplementsClause "implements_clause", ClassStaticBlock "class_static_block",
    MethodDefinition "method_definition", MethodSignature "method_signature", AbstractMethod "abstract_method_signature",
    Field "public_field_definition", JsField "field_definition", PropertySignature "property_signature",
    CallSignature "call_signature", ConstructSignature "construct_signature", IndexSignature "index_signature",
    InterfaceDeclaration "interface_declaration", InterfaceBody "interface_body", ExtendsTypeClause "extends_type_clause",
    TypeAlias "type_alias_declaration", EnumDeclaration "enum_declaration", EnumBody "enum_body", EnumAssignment "enum_assignment",
    InternalModule "internal_module", Module "module", AmbientDeclaration "ambient_declaration",
    ExportStatement "export_statement", ExportClause "export_clause", ExportSpecifier "export_specifier", NamespaceExport "namespace_export",
    ImportStatement "import_statement", ImportClause "import_clause", NamedImports "named_imports", ImportSpecifier "import_specifier",
    NamespaceImport "namespace_import", ImportRequire "import_require_clause", ImportAlias "import_alias", Import "import",
    FormalParameters "formal_parameters", RequiredParameter "required_parameter", OptionalParameter "optional_parameter",
    RestPattern "rest_pattern", AssignmentPattern "assignment_pattern", ObjectPattern "object_pattern", ArrayPattern "array_pattern",
    PairPattern "pair_pattern", ObjectAssignmentPattern "object_assignment_pattern", Accessibility "accessibility_modifier",
    TypeParameters "type_parameters", TypeParameter "type_parameter", Constraint "constraint", DefaultType "default_type",
    Call "call_expression", New "new_expression", Arguments "arguments", Member "member_expression", Subscript "subscript_expression",
    Paren "parenthesized_expression", As "as_expression", Satisfies "satisfies_expression", TypeAssertion "type_assertion", NonNull "non_null_expression",
    Instantiation "instantiation_expression", Ternary "ternary_expression", Binary "binary_expression", Unary "unary_expression", Update "update_expression",
    Assignment "assignment_expression", AugmentedAssignment "augmented_assignment_expression", Sequence "sequence_expression",
    Await "await_expression", Yield "yield_expression", Object "object", Array "array", Pair "pair", Spread "spread_element", ComputedName "computed_property_name",
    TypeAnnotation "type_annotation", TypePredicate "type_predicate", TypePredicateAnnotation "type_predicate_annotation",
    Asserts "asserts", AssertsAnnotation "asserts_annotation", TypeArguments "type_arguments", GenericType "generic_type",
    NestedType "nested_type_identifier", NestedIdentifier "nested_identifier", UnionType "union_type", IntersectionType "intersection_type",
    ArrayType "array_type", TupleType "tuple_type", ParenType "parenthesized_type", ReadonlyType "readonly_type", RestType "rest_type", OptionalType "optional_type",
    FunctionType "function_type", ConstructorType "constructor_type", ObjectType "object_type", TypeQuery "type_query", LookupType "lookup_type",
    LiteralType "literal_type", PredefinedType "predefined_type", ThisType "this_type", ConditionalType "conditional_type", InferType "infer_type",
    IndexTypeQuery "index_type_query", TemplateLiteralType "template_literal_type", MappedTypeClause "mapped_type_clause",
    Decorator "decorator", Error "ERROR",
    WordStatic "static", WordAsync "async", WordGet "get", WordSet "set", WordStar "*", WordDefault "default", WordType "type", WordOptional "?",
    WordAwait "await", WordOf "of", WordIn "in", WordNew "new",
}

names! {
    /// The field a node fills in its parent.
    Field, None;
    Name "name", Value "value", Type "type", Body "body", Function "function", Arguments "arguments", TypeArguments "type_arguments",
    TypeParameters "type_parameters", Parameters "parameters", Parameter "parameter", Pattern "pattern", ReturnType "return_type", Object "object",
    Property "property", Index "index", Left "left", Right "right", Operator "operator", Kind "kind", Condition "condition", Consequence "consequence",
    Alternative "alternative", Constructor "constructor", Source "source", Alias "alias", Declaration "declaration", Key "key",
    Module "module", Constraint "constraint", Argument "argument", Initializer "initializer",
}

struct Row {
    kind: K,
    field: Field,
    start: u32,
    end: u32,
    parent: Id,
    first: Id,
    next: Id,
}

/// A file's text and its nodes, the root first.
pub struct Ast {
    pub source: Box<str>,
    rows: Vec<Row>,
    lines: Vec<u32>,
    /// Where the characters stand that take more than one byte.
    wide: Vec<u32>,
    /// The comments that may write types: `/** … @tag … */`.
    docs: Vec<(u32, u32)>,
    /// The parts of `source` that the file itself does not have, in order.
    added: Vec<(u32, u32)>,
    /// The parser took all of it, and skipped nothing.
    pub is_whole: bool,
}

/// The words kept although the grammar gives them no name of their own.
const KEPT_WORDS: [&str; 12] = ["static", "async", "get", "set", "*", "default", "type", "?", "await", "of", "in", "new"];

/// Read `source` into a table; none when the parser gives up on it.
/// @param language: "typescript", "tsx", "javascript" or "jsx"; @param source: the file's text.
pub fn read(language: &str, source: &str) -> Option<Ast> {
    let grammar = crate::langs::grammar_for(language)?;
    let tree = crate::stack::with_error_tolerance(true, || ts::parse(&grammar, language, source)).ok()?;
    table(&tree, source)
}

/// Read a script as the graph has it: a name JSX reserves is one here too, and the types that a JavaScript file's comments write are written out.
/// @param language: "typescript", "tsx", "javascript" or "jsx"; @param source: the file's text.
pub fn read_script(language: &str, source: &str) -> Option<Ast> {
    let is_javascript = matches!(language, "javascript" | "jsx");
    let readable = if is_javascript { Cow::Owned(rename_reserved_jsx_names(source)) } else { Cow::Borrowed(source) };
    let grammar = crate::langs::grammar_for(language)?;
    let tree = crate::stack::with_error_tolerance(true, || ts::parse(&grammar, language, &readable)).ok()?;
    script_of(&tree, language, source)
}

/// The table of a script that is parsed. @param tree: the parser's tree; @param language: as for `read_script`; @param source: the file's text.
pub(crate) fn script_of(tree: &ts::Tree, language: &str, source: &str) -> Option<Ast> {
    let ast = table(tree, source)?;
    Some(if matches!(language, "javascript" | "jsx") { crate::jsdoc::typed(&ast).unwrap_or(ast) } else { ast })
}

/// The scripts that extraction has read, kept for the resolution that asks them next, so that neither parses a file again.
/// Of more than there is room for the smallest go: the largest take the longest to parse, with everyone else waiting for them.
#[derive(Default)]
pub struct Scripts {
    kept: HashMap<String, Ast>,
    by_weight: BTreeSet<(usize, String)>,
    weight: usize,
}

impl Scripts {
    /// The memory they may take, in bytes.
    const LIMIT: usize = 64 << 20;

    /// Keep a file's table. @param path: the file; @param ast: its table.
    pub fn keep(&mut self, path: &str, ast: Ast) {
        let weight = ast.weight();
        if let Some(older) = self.kept.insert(path.to_string(), ast) {
            self.by_weight.remove(&(older.weight(), path.to_string()));
            self.weight -= older.weight();
        }
        self.by_weight.insert((weight, path.to_string()));
        self.weight += weight;
        while self.weight > Self::LIMIT {
            let Some((lightest, path)) = self.by_weight.pop_first() else { break };
            self.kept.remove(&path);
            self.weight -= lightest;
        }
    }

    /// The tables by file.
    pub fn into_tables(self) -> HashMap<String, Ast> {
        self.kept
    }
}

/// Like `read`, but none when the parser had to skip anything. @param language: the grammar; @param source: the text.
pub(crate) fn read_whole(language: &str, source: &str) -> Option<Ast> {
    let grammar = crate::langs::grammar_for(language)?;
    let tree = crate::stack::with_error_tolerance(true, || ts::parse(&grammar, language, source)).ok()?;
    if tree.root_node().has_error() { None } else { table(&tree, source) }
}

/// Copy a tree into a table; none when it has no nodes. @param tree: the parser's tree; @param source: the text it was read from.
pub fn table(tree: &ts::Tree, source: &str) -> Option<Ast> {
    let mut rows: Vec<Row> = Vec::with_capacity(source.len() / 6 + 8);
    let mut open: Vec<(usize, Id, Id)> = Vec::new();
    let mut docs = Vec::new();
    tree.visit(&mut |depth, kind, named, field, start, end| {
        while open.last().is_some_and(|(d, _, _)| *d >= depth) {
            open.pop();
        }
        let field = field.map_or(Field::None, Field::of);
        let keep = if named { kind != "comment" && kind != "html_comment" } else { KEPT_WORDS.contains(&kind) || matches!(field, Field::Operator | Field::Kind) };
        if !keep {
            if kind == "comment" && source.get(start..end).is_some_and(|text| text.starts_with("/**") && text.contains('@')) {
                docs.push((start as u32, end as u32));
            }
            return false;
        }
        let id = rows.len() as Id;
        let parent = match open.last_mut() {
            Some((_, parent, last)) => {
                if *last == NIL {
                    rows[*parent as usize].first = id;
                } else {
                    rows[*last as usize].next = id;
                }
                *last = id;
                *parent
            }
            None => NIL,
        };
        rows.push(Row { kind: K::of(kind), field, start: start as u32, end: end as u32, parent, first: NIL, next: NIL });
        open.push((depth, id, NIL));
        true
    });
    if rows.is_empty() {
        return None;
    }
    rows.shrink_to_fit();
    let mut lines = vec![0];
    lines.extend(source.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1));
    let wide = source.char_indices().filter(|(_, c)| !c.is_ascii()).map(|(i, _)| i as u32).collect();
    Some(Ast { source: source.into(), rows, lines, wide, docs, added: Vec::new(), is_whole: !tree.root_node().has_error() })
}

impl Ast {
    /// The same table of a text that has parts which the file itself does not have. @param added: their ranges, in order.
    pub(crate) fn with_added(self, added: Vec<(u32, u32)>) -> Ast {
        Ast { added, ..self }
    }
    /// The ranges of the comments that may write types.
    pub(crate) fn docs(&self) -> &[(u32, u32)] {
        &self.docs
    }
    /// How many nodes there are.
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// The memory the tree holds, in bytes.
    pub fn weight(&self) -> usize {
        self.source.len() + self.rows.len() * std::mem::size_of::<Row>() + (self.lines.len() + self.wide.len()) * 4
    }
    /// @param id: a node.
    #[inline]
    pub fn kind(&self, id: Id) -> K {
        self.rows.get(id as usize).map_or(K::Other, |r| r.kind)
    }
    /// The field a node fills in its parent. @param id: a node.
    #[inline]
    pub fn field_of(&self, id: Id) -> Field {
        self.rows.get(id as usize).map_or(Field::None, |r| r.field)
    }
    /// @param id: a node.
    #[inline]
    pub fn parent(&self, id: Id) -> Id {
        self.rows.get(id as usize).map_or(NIL, |r| r.parent)
    }
    /// The byte range of a node. @param id: a node.
    #[inline]
    pub fn range(&self, id: Id) -> (usize, usize) {
        self.rows.get(id as usize).map_or((0, 0), |r| (r.start as usize, r.end as usize))
    }
    /// The source of a node. @param id: a node.
    pub fn text(&self, id: Id) -> &str {
        let (start, end) = self.range(id);
        self.source.get(start..end).unwrap_or("")
    }
    /// A node's children in source order. @param id: a node.
    pub fn children(&self, id: Id) -> Children<'_> {
        Children { ast: self, at: self.rows.get(id as usize).map_or(NIL, |r| r.first) }
    }
    /// The first child that fills `field`. @param id: a node; @param field: the field.
    pub fn child(&self, id: Id, field: Field) -> Option<Id> {
        self.children(id).find(|c| self.field_of(*c) == field)
    }
    /// The first child of a kind. @param id: a node; @param kind: the kind.
    pub fn child_of(&self, id: Id, kind: K) -> Option<Id> {
        self.children(id).find(|c| self.kind(*c) == kind)
    }
    /// Whether a node has a child of a kind. @param id: a node; @param kind: the kind.
    pub fn has(&self, id: Id, kind: K) -> bool {
        self.child_of(id, kind).is_some()
    }
    /// The place after a node and all below it: nodes stand before their children. @param id: a node.
    pub fn after(&self, id: Id) -> Id {
        let mut at = id;
        while let Some(row) = self.rows.get(at as usize) {
            if row.next != NIL {
                return row.next;
            }
            at = row.parent;
        }
        self.rows.len() as Id
    }
    /// The nodes around `id`, the nearest first. @param id: a node.
    pub fn ancestors(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        let mut at = id;
        std::iter::from_fn(move || {
            at = self.parent(at);
            (at != NIL).then_some(at)
        })
    }
    /// The 1-based line a byte is on. @param byte: an offset into the source.
    pub fn line_of(&self, byte: usize) -> u32 {
        self.lines.partition_point(|s| *s as usize <= byte) as u32
    }
    /// The byte a 1-based line and a UTF-16 column name. @param line: the line; @param column: the column.
    pub fn byte_at(&self, line: u32, column: u32) -> Option<usize> {
        let start = *self.lines.get((line as usize).checked_sub(1)?)? as usize;
        let end = self.lines.get(line as usize).map_or(self.source.len(), |e| *e as usize);
        let mut wide = &self.wide[self.wide.partition_point(|at| (*at as usize) < start)..];
        let mut added = &self.added[self.added.partition_point(|(_, to)| (*to as usize) <= start)..];
        let (mut at, mut left) = (start, column as usize);
        while at < end {
            let next_added = added.first().map_or(end, |(from, _)| (*from as usize).clamp(at, end));
            let next_wide = wide.first().map_or(end, |at| (*at as usize).min(end));
            let plain = next_added.min(next_wide) - at;
            if left < plain || (left == plain && next_wide < next_added) {
                return Some(at + left);
            }
            left -= plain;
            at += plain;
            if at == end {
                break;
            }
            if next_added == at {
                at = added[0].1 as usize;
                added = &added[1..];
                wide = &wide[wide.partition_point(|w| (*w as usize) < at)..];
            } else {
                let c = self.source[at..].chars().next()?;
                left = left.saturating_sub(c.len_utf16());
                at += c.len_utf8();
                wide = &wide[1..];
            }
        }
        Some(end)
    }
    /// The innermost node around a byte. @param byte: an offset into the source.
    pub fn innermost(&self, byte: usize) -> Id {
        let last = self.rows.partition_point(|row| row.start as usize <= byte).saturating_sub(1) as Id;
        std::iter::once(last).chain(self.ancestors(last)).find(|id| self.range(*id).1 > byte).unwrap_or(0)
    }
    /// The nodes that start at a byte, the outermost first. @param byte: an offset into the source.
    pub fn starting_at(&self, byte: usize) -> Vec<Id> {
        let first = self.rows.partition_point(|row| (row.start as usize) < byte);
        self.rows[first..].iter().zip(first as Id..).take_while(|(row, _)| row.start as usize == byte).filter(|(row, _)| row.end as usize > byte).map(|(_, id)| id).collect()
    }
}

/// A node's children, one after the other.
pub struct Children<'a> {
    ast: &'a Ast,
    at: Id,
}

impl Iterator for Children<'_> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        let id = self.at;
        if id == NIL {
            return None;
        }
        self.at = self.ast.rows[id as usize].next;
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_into_a_table_that_can_be_climbed() {
        let ast = read("typescript", "class A { static é = 1; run(x: B) { return x.go().stop() } }\n").unwrap();
        let class = ast.children(0).next().unwrap();
        assert_eq!(ast.kind(class), K::ClassDeclaration);
        assert_eq!(ast.text(ast.child(class, Field::Name).unwrap()), "A");
        let body = ast.child(class, Field::Body).unwrap();
        let members: Vec<K> = ast.children(body).map(|m| ast.kind(m)).collect();
        assert_eq!(members, [K::Field, K::MethodDefinition]);
        assert!(ast.has(ast.children(body).next().unwrap(), K::WordStatic));
        let byte = ast.byte_at(1, 43).unwrap();
        assert!(ast.source[byte..].starts_with("x.go()"));
        let calls: Vec<&str> = ast.starting_at(byte).into_iter().filter(|n| ast.kind(*n) == K::Call).map(|n| ast.text(n)).collect();
        assert_eq!(calls, ["x.go().stop()", "x.go()"]);
        assert!(ast.ancestors(ast.starting_at(byte)[0]).any(|n| ast.kind(n) == K::MethodDefinition));
        assert_eq!(ast.line_of(byte), 1);
    }

    #[test]
    fn what_starts_at_a_byte_is_every_node_that_does() {
        let source = "a.b().c(d => { e(); });\n\nclass F extends G { h() { return `${i}`; } }\nlet = ;\n";
        for ast in [read("typescript", source).unwrap(), read("javascript", source).unwrap(), read("typescript", "").unwrap()] {
            for byte in 0..=source.len() {
                let all = (0..ast.len() as Id).filter(|id| ast.range(*id).0 == byte && ast.range(*id).1 > byte);
                assert_eq!(ast.starting_at(byte), all.collect::<Vec<_>>(), "{byte}");
                let around = (0..ast.len() as Id).rfind(|id| (ast.range(*id).0..ast.range(*id).1).contains(&byte));
                assert_eq!(ast.innermost(byte), around.unwrap_or(0), "{byte}");
            }
        }
    }

    #[test]
    fn a_script_is_read_with_its_reserved_names_and_the_types_of_its_comments() {
        let source = "/** @param {Map<string, F>} m */\nfunction g(m) { return <a.default class=\"x\">{m.get('k').h()}</a.default>; }\n";
        let ast = read_script("jsx", source).unwrap();
        assert!(ast.source.contains("m: Map<string, F>"), "{}", ast.source);
        let calls = (0..ast.len() as Id).filter(|id| ast.kind(*id) == K::Call).map(|id| ast.text(id)).collect::<Vec<_>>();
        assert_eq!(calls, ["m.get('k').h()", "m.get('k')"]);
        assert_eq!(read_script("javascript", source).unwrap().source, ast.source);
    }

    #[test]
    fn of_too_many_scripts_the_smallest_go() {
        // @param bytes: how long its first line is.
        let script = |bytes: usize| read("javascript", &format!("// {}\nf();", "x".repeat(bytes))).unwrap();
        let mut scripts = Scripts::default();
        for (path, megabytes) in [("small", 1), ("large", 30), ("middle", 20), ("other", 10), ("large", 31), ("last", 5)] {
            scripts.keep(path, script(megabytes << 20));
        }
        assert!(scripts.weight <= Scripts::LIMIT);
        let mut kept: Vec<String> = scripts.into_tables().into_keys().collect();
        kept.sort();
        assert_eq!(kept, ["large", "middle", "other"]);
    }

    #[test]
    fn a_column_counts_neither_bytes_nor_what_was_added() {
        let source = "a(); é(); b();\n\n𝒳𝒴(c, é); d(); // é\nx();";
        for added in [vec![], vec![(0, 2)], vec![(5, 9)], vec![(3, 4), (6, 8), (11, 13)], vec![(17, 25), (25, 26), (30, 33)], vec![(0, 14), (17, 60)]] {
            let ast = read("typescript", source).unwrap().with_added(added.clone());
            for (n, line) in source.split_inclusive('\n').enumerate() {
                let start = source.split_inclusive('\n').take(n).map(str::len).sum::<usize>();
                for column in 0..40 {
                    let mut units = 0;
                    let mut own = line.char_indices().map(|(at, c)| (start + at, c)).filter(|(at, _)| !added.iter().any(|(from, to)| (*from as usize..*to as usize).contains(at)));
                    let asked = own.find(|(_, c)| {
                        units += c.len_utf16();
                        units > column + c.len_utf16() - 1
                    });
                    assert_eq!(ast.byte_at(n as u32 + 1, column as u32), Some(asked.map_or(start + line.len(), |(at, _)| at)), "{added:?} {n} {column}");
                }
            }
        }
    }
}
