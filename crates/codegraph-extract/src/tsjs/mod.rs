//! TypeScript / TSX / JavaScript / JSX extraction — a faithful Rust port of
//! `TreeSitterExtractor`'s TS/JS paths (src/extraction/tree-sitter.ts) plus
//! the typescript/javascript LanguageExtractor configs.
//!
//! Porting contract (R2 of the migration plan): behavior parity with the wasm
//! path, verified by scripts/kernel-parity.mjs over real repos — including
//! bug-for-bug fidelity where the TS code has quirks. Every function notes the
//! TS function it mirrors; if you change one side, change the other or the
//! parity gate fails. Positions are emitted in UTF-16 code units (what
//! web-tree-sitter reports), see util::col16.

mod cfscript;
mod extractors;
mod fnref;
use crate::textutil as util;

use crate::buffers::{
    build_meta, edge_kind_index, node_kind_index, Arena, BoolFlags, EdgeRow, EmitOut, NodeRow,
    RefRow, StrRef, Tables, FLAG_IS_ASYNC, FLAG_IS_EXPORTED, FLAG_IS_STATIC, FUNCTION_REF_CODE,
    NONE, NONE_STR,
};
use crate::ids;
use crate::langs;
use std::collections::{HashMap, HashSet};
use crate::ts::Node;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Typescript,
    Tsx,
    Javascript,
    Jsx,
    /// ArkTS (`.ets`): the typescript extractor plus `struct_declaration`, the ArkUI call
    /// shapes and decorator names on nodes (languages/arkts.ts). Outside TS_JS_CHAIN_LANGUAGES.
    Arkts,
    /// CFScript (`component { … }`, `<cfscript>` bodies and tag expressions of CFML files):
    /// languages/cfscript.ts over the generic walker. Outside TS_JS_CHAIN_LANGUAGES.
    Cfscript,
    /// The `#…#` expressions of a `<cfquery>` body (languages/cfquery.ts): calls only.
    Cfquery,
}

impl Variant {
    pub fn from_language(language: &str) -> Option<Variant> {
        match language {
            "typescript" => Some(Variant::Typescript),
            "tsx" => Some(Variant::Tsx),
            "javascript" => Some(Variant::Javascript),
            "jsx" => Some(Variant::Jsx),
            "arkts" => Some(Variant::Arkts),
            "cfscript" => Some(Variant::Cfscript),
            "cfquery" => Some(Variant::Cfquery),
            _ => None,
        }
    }
    /// TS-family (typescript/tsx): type annotations, interfaces, enums,
    /// aliases, visibility. The JS family lacks all of those hooks.
    fn is_ts(self) -> bool {
        matches!(self, Variant::Typescript | Variant::Tsx | Variant::Arkts)
    }
    /// TS_JS_CHAIN_LANGUAGES (tree-sitter.ts) and the gates that spell those four out: every
    /// variant but ArkTS. ArkTS has no function-as-value spec either (FN_REF_SPECS).
    fn is_chain(self) -> bool {
        matches!(self, Variant::Typescript | Variant::Tsx | Variant::Javascript | Variant::Jsx)
    }
    /// The CFML grammars (cfscript, cfquery): their own config and dispatch (cfscript.rs).
    fn is_cf(self) -> bool {
        matches!(self, Variant::Cfscript | Variant::Cfquery)
    }
}

/// typescriptExtractor.methodTypes / javascriptExtractor.methodTypes.
fn is_method_type(v: Variant, kind: &str) -> bool {
    kind == "method_definition"
        || (v.is_ts() && matches!(kind, "public_field_definition" | "method_signature" | "abstract_method_signature"))
        || (!v.is_ts() && kind == "field_definition")
}

/// typescriptExtractor.propertyTypes. The interface counterpart of
/// `public_field_definition`: it carries no value, so it is always a property
/// and never goes through classify_ts_class_member (#1638).
fn is_property_type(v: Variant, kind: &str) -> bool {
    v.is_ts() && kind == "property_signature"
}

/// Method node types that spell a SIGNATURE — a declaration with no body (#1638).
///
/// They are a method of whatever type declares them and nothing on their own, so
/// they must not take `extract_method`'s "no class-like parent, so treat it as a
/// free function" fallback. The other method types can: a `method_definition`
/// outside a class really is a function. This one appears outside a class only
/// inside a type literal (`type Handle = { stop(): void }`), whose members
/// `extract_ts_type_alias_members` already extracts and attaches to the alias
/// (#359) — take the fallback and the file gains a phantom top-level
/// `function stop` beside the real `Handle::stop`. Mirrors the TS extractor's
/// SIGNATURE_METHOD_NODE_TYPES (extraction/tree-sitter.ts).
fn is_signature_method_type(kind: &str) -> bool {
    matches!(kind, "method_signature" | "abstract_method_signature")
}

fn is_function_type(kind: &str) -> bool {
    matches!(kind, "function_declaration" | "generator_function_declaration" | "arrow_function" | "function_expression" | "generator_function")
}

fn is_class_type(v: Variant, kind: &str) -> bool {
    kind == "class_declaration" || kind == "class" || (v.is_ts() && kind == "abstract_class_declaration")
}

/// Whether `node` is a class to extract: a class declaration, or a class
/// expression (`class`) with a name, `register(class Widget extends Base
/// {…})` (#2499); an anonymous one is passed over. Mirrors
/// TreeSitterExtractor.isClassTypeNode.
fn is_class_node(v: Variant, node: Node) -> bool {
    let kind = node.kind();
    is_class_type(v, kind) && (kind != "class" || node.child_by_field_name("name").is_some())
}

/// Whether a node declares variables: `const`, `let`, `var`, and `using` (a kind of its own in the
/// JavaScript grammar). @param kind: the node's kind.
fn is_variable_type(kind: &str) -> bool {
    matches!(kind, "lexical_declaration" | "variable_declaration" | "using_declaration")
}

/// LITERAL_RECEIVER_TYPES (tree-sitter.ts) — full set; only a handful occur in
/// TS/JS grammars but membership is what the TS code tests.
fn is_literal_receiver(kind: &str) -> bool {
    matches!(
        kind,
        "string" | "string_literal" | "interpreted_string_literal" | "raw_string_literal"
            | "template_string" | "concatenated_string" | "formatted_string" | "f_string"
            | "line_string_literal" | "string_content" | "heredoc_body"
            | "number" | "number_literal" | "integer" | "integer_literal" | "float"
            | "float_literal" | "int_literal" | "decimal_integer_literal" | "real_literal"
            | "char_literal" | "character_literal" | "rune_literal" | "regex" | "regex_literal"
            | "true" | "false" | "boolean_literal" | "bool_literal" | "none" | "null" | "nil"
            | "null_literal" | "undefined"
            | "list" | "list_literal" | "array" | "array_literal" | "array_creation_expression"
            | "dictionary" | "dict_literal" | "object" | "tuple" | "set"
    )
}

/// BUILTIN_TYPES (tree-sitter.ts) — names that never become type references.
fn is_builtin_type(name: &str) -> bool {
    matches!(
        name,
        "string" | "number" | "boolean" | "void" | "null" | "undefined" | "never" | "any"
            | "unknown" | "object" | "symbol" | "bigint" | "true" | "false"
            | "str" | "bool" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
            | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "f32" | "f64" | "char"
            | "int" | "long" | "short" | "byte" | "float" | "double"
            | "int8" | "int16" | "int32" | "int64" | "uint8" | "uint16" | "uint32" | "uint64"
            | "float32" | "float64" | "complex64" | "complex128" | "rune" | "error"
            | "Int" | "Long" | "Short" | "Byte" | "Float" | "Double" | "Boolean" | "Char"
            | "Unit" | "String" | "Any" | "AnyRef" | "AnyVal" | "Nothing" | "Null"
    )
}

/// REACT_COMPONENT_HOCS (tree-sitter.ts, #841).
fn is_react_hoc(callee: &str) -> bool {
    matches!(callee, "forwardRef" | "memo" | "React.forwardRef" | "React.memo")
}

fn is_vue_collection_name(name: &str) -> bool {
    matches!(name, "actions" | "mutations" | "getters")
}

/// OBJECT_MEMBER_FUNCTION_TYPES (tree-sitter.ts, #2300): the function values an
/// owned object literal's member can hold.
fn is_object_member_function(kind: &str) -> bool {
    matches!(kind, "arrow_function" | "function_expression" | "generator_function")
}

/// STATIC_OBJECT_KEY_TYPES (tree-sitter.ts, #2300): keys that name a member — a
/// computed `[expr]` key names nothing static.
fn is_static_object_key(kind: &str) -> bool {
    matches!(kind, "property_identifier" | "string" | "number")
}

/// HOST_GLOBAL_ROOTS (tree-sitter.ts, #2300): `window.App = {…}` defines the
/// global `App`. (`self` is usually `var self = this` in page code, not the global.)
fn is_host_global_root(name: &str) -> bool {
    matches!(name, "window" | "globalThis")
}

/// SFC_SCRIPT_HOST_FILE (tree-sitter.ts, upstream b66de29e, their #3393): a single-file
/// component, whose script blocks the TS extractor reads under the component's own path: what
/// its script default-exports is the component, whose options the Vue extractor names.
fn is_sfc_script_host(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".vue") || lower.ends_with(".svelte") || lower.ends_with(".astro")
}

/// One scope-stack entry (TS keeps node IDs; rows are our equivalent).
struct Scope {
    row: u32,
    kind: &'static str,
    name: String,
}

/// Extra node properties, per-extract-site (mirrors createNode's `extra`).
#[derive(Default)]
struct Extra {
    docstring: Option<String>,
    signature: Option<String>,
    visibility: Option<u8>,
    is_exported: Option<bool>,
    is_async: Option<bool>,
    is_static: Option<bool>,
    qualified_name: Option<String>,
    /// Never a value-read target: a local, or an object hung on a dotted path
    /// (createNode's `valueTarget = false`, #2300).
    not_value_target: bool,
}

struct ValueScope<'t> {
    row: u32,
    node: Node<'t>,
    name: String,
}

pub struct Walker<'t> {
    src: &'t str,
    file_path: &'t str,
    variant: Variant,
    line_starts: Vec<usize>,
    arena: Arena,
    node_id_allocator: ids::NodeIdAllocator,
    tables: Tables,
    stack: Vec<Scope>,
    /// Node id string per row. Rows are unique but IDS COLLIDE for same
    /// (kind, name, line) nodes — routine in minified one-line files — and the
    /// TS extractor's fn-ref dedupe and value-ref self-checks key on the ID,
    /// so parity requires comparing ids, not rows.
    node_ids: Vec<String>,
    /// Function/method names defined in this file (fn-ref flush gate).
    defined_fn_names: HashSet<String>,
    later_exports: std::cell::OnceCell<HashSet<String>>,
    /// Simple names from `imports` refs (fn-ref flush gate).
    imported_names: HashSet<String>,
    fn_ref_cands: Vec<(u32, fnref::Candidate)>,
    // Value-reference bookkeeping (flushValueRefs).
    fs_values: HashMap<String, u32>,
    fs_value_counts: HashMap<String, u32>,
    value_scopes: Vec<ValueScope<'t>>,
    vue_store_file: Option<bool>,
    /// An object literal hung on a path (`window.App = {…}`) is qualified by
    /// the path, and so is what it holds (#2300): row → that qualified name.
    /// Mirrors TreeSitterExtractor.objectPathOwners.
    object_path_owners: HashMap<u32, String>,
    /// ownsObjectLiterals: false for a generated or minified bundle (#2300).
    owns_objects: bool,
    /// The functions and classes each scope declares, by (scope row, name): what a
    /// `Ctor.prototype.m = function () {…}` or `Ctor.m = function () {…}` written in that scope
    /// hangs its method on (upstream bb0f254e, their #2966). Mirrors
    /// TreeSitterExtractor.scopeDeclarations.
    scope_declarations: HashMap<(u32, String), (u32, &'static str)>,
    /// The function of a `module.exports = {…}` member being extracted: the module exports it
    /// (#2966). Mirrors TreeSitterExtractor.exportedMemberFn.
    exported_member_fn: Option<usize>,
    /// The function whose body is being walked, where it has a node: the members of an object it returns are its own.
    body_of_fn: Option<usize>,
    /// Functions and objects that have been given their nodes: a walk of the code around them leaves them out.
    apart: HashSet<usize>,
    /// Type-position references already emitted, by (from row, name, line, column).
    type_refs_seen: HashSet<(u32, String, u32, u32)>,
}

const MAX_VALUE_REF_NODES: usize = 20_000;

pub fn extract(file_path: &str, source: &str, language: &str) -> Result<EmitOut, String> {
    extract_with_text(file_path, source, source, language)
}

/// [`extract`] parsing `source` while stored text is read from `as_written`, the same-length file text.
/// @param file_path: path stored on nodes; @param source: text parsed; @param as_written: text stored; @param language: language id.
pub fn extract_with_text(file_path: &str, source: &str, as_written: &str, language: &str) -> Result<EmitOut, String> {
    if source.len() != as_written.len() {
        return Err(format!("{file_path}: the parsed text and the text as written differ in length"));
    }
    let variant = Variant::from_language(language)
        .ok_or_else(|| format!("tsjs walker does not handle language: {language}"))?;
    let grammar = langs::grammar_for(language)
        .ok_or_else(|| format!("no grammar for language: {language}"))?;

    let t0 = std::time::Instant::now();
    let tree = crate::ts::parse(&grammar, language, source)?;
    let source = as_written;

    let mut w = Walker {
        src: source,
        file_path,
        variant,
        line_starts: util::line_starts(source),
        arena: Arena::default(),
        node_id_allocator: ids::NodeIdAllocator::default(),
        tables: Tables::default(),
        stack: Vec::new(),
        node_ids: Vec::new(),
        defined_fn_names: HashSet::new(),
        later_exports: std::cell::OnceCell::new(),
        imported_names: HashSet::new(),
        fn_ref_cands: Vec::new(),
        fs_values: HashMap::new(),
        fs_value_counts: HashMap::new(),
        value_scopes: Vec::new(),
        vue_store_file: None,
        object_path_owners: HashMap::new(),
        owns_objects: variant.is_chain() && !util::is_generated_file(file_path) && !util::is_minified_content(file_path, source),
        scope_declarations: HashMap::new(),
        exported_member_fn: None,
        body_of_fn: None,
        apart: HashSet::new(),
        type_refs_seen: HashSet::new(),
    };

    // File node (TreeSitterExtractor.extract): id `file:<path>`, endLine =
    // newline count + 1, isExported explicitly false.
    let line_count = source.bytes().filter(|b| *b == b'\n').count() as u32 + 1;
    let base_name = file_path.rsplit(['/', '\\']).next().unwrap_or(file_path);
    let mut flags = BoolFlags::default();
    flags.set(FLAG_IS_EXPORTED, false);
    let file_id = w.arena.put(&ids::file_node_id(file_path));
    let name_ref = w.arena.put(base_name);
    let qn_ref = w.arena.put(file_path);
    w.tables.push_node(&NodeRow {
        kind: node_kind_index("file").unwrap(),
        visibility: 0,
        flags,
        start_line: 1,
        end_line: line_count,
        start_column: 0,
        end_column: 0,
        name: name_ref,
        qualified_name: qn_ref,
        id: file_id,
        docstring: NONE_STR,
        signature: NONE_STR,
        decorators: NONE_STR,
        type_parameters: NONE_STR,
        return_type: NONE_STR,
        extra_json: NONE_STR,
    });
    w.node_ids.push(ids::file_node_id(file_path));
    w.stack.push(Scope { row: 0, kind: "file", name: base_name.to_string() });

    w.visit_node(tree.root_node());

    // End-of-file passes, in the TS extract() order.
    w.flush_fn_ref_candidates();
    w.flush_value_refs(tree.root_node());
    w.stack.pop();

    let script = if matches!(language, "javascript" | "jsx" | "typescript" | "tsx") { crate::tsast::script_of(&tree, language, source) } else { None };
    let duration_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let meta = build_meta(&w.tables, w.arena.len(), NONE_STR, duration_ms);
    Ok(EmitOut {
        table: script.map(crate::table::Table::Script),
        meta,
        nodes: w.tables.nodes,
        edges: w.tables.edges,
        refs: w.tables.refs,
        arena: w.arena.into_vec(),
    })
}

impl<'t> Walker<'t> {
    // --- small helpers --------------------------------------------------------

    fn text(&self, node: Node) -> &'t str {
        &self.src[node.byte_range()]
    }

    fn line_of(&self, node: Node) -> u32 {
        node.start_position().row as u32 + 1
    }

    fn col_of(&self, node: Node) -> u32 {
        util::col16(self.src, &self.line_starts, node.start_position().row, node.start_byte())
    }

    fn end_col_of(&self, node: Node) -> u32 {
        util::col16(self.src, &self.line_starts, node.end_position().row, node.end_byte())
    }

    fn top_row(&self) -> u32 {
        self.stack.last().map(|s| s.row).unwrap_or(0)
    }

    /// isInsideClassLikeNode.
    fn inside_class_like(&self) -> bool {
        self.stack
            .last()
            .map(|s| matches!(s.kind, "class" | "struct" | "interface" | "trait" | "enum" | "module"))
            .unwrap_or(false)
    }

    fn push_ref(&mut self, from_row: u32, name: &str, kind_code: u8, node: Node) {
        let name_ref = self.arena.put(name);
        self.tables.push_ref(&RefRow {
            from_idx: from_row,
            kind: kind_code,
            line: self.line_of(node),
            column: self.col_of(node),
            reference_name: name_ref,
            candidates: NONE_STR,
            from_id_str: NONE_STR,
        });
        if kind_code == edge_kind_index("imports").unwrap() {
            // Feed the fn-ref flush gate the same way flushFnRefCandidates
            // derives importedNames from `imports` refs.
            if util::simple_name().is_match(name) {
                self.imported_names.insert(name.to_string());
            } else if let Some(c) = util::qualified_import().captures(name) {
                self.imported_names.insert(c[1].to_string());
            }
        }
    }

    fn push_call_ref(&mut self, name: &str, node: Node) {
        self.push_ref(self.top_row(), name, edge_kind_index("calls").unwrap(), node);
    }

    /// Adds a node: its id, its qualified name from the scopes around it, the edge from the scope that contains it, and what value references need.
    /// @param kind: its kind; @param name: its name; @param node: its place in the tree; @param extra: what else is known of it.
    fn create_node(&mut self, kind: &'static str, name: &str, node: Node<'t>, extra: Extra) -> Option<u32> {
        if name.is_empty() {
            return None;
        }
        let start = annotated_declarator(kind, node).unwrap_or(node);
        let start_line = self.line_of(start);
        let column = self.col_of(start);
        let id = self.node_id_allocator.generate(self.file_path, kind, name, start_line, column);
        let value_target = !extra.not_value_target;

        // endLine body extension: resolveBody only (TS/JS: function-valued
        // class fields whose body nests in the arrow / HOF-wrapped arrow).
        let mut end_line = node.end_position().row as u32 + 1;
        if (kind == "function" || kind == "method") && matches!(node.kind(), "public_field_definition" | "field_definition")
        {
            if let Some(body) = resolve_field_body(node) {
                let be = body.end_position().row as u32 + 1;
                if be > end_line {
                    end_line = be;
                }
            }
        }

        let qualified = extra.qualified_name.unwrap_or_else(|| {
            let mut parts: Vec<&str> = Vec::new();
            for s in &self.stack {
                // A path-hung object literal qualifies what it holds by its
                // path (`window.App::init`), which carries its own scope.
                if let Some(path) = self.object_path_owners.get(&s.row) {
                    parts.clear();
                    parts.push(path);
                    continue;
                }
                if s.kind != "file" {
                    parts.push(&s.name);
                }
            }
            let mut qn = parts.join("::");
            if !qn.is_empty() {
                qn.push_str("::");
            }
            qn.push_str(name);
            qn
        });

        let mut flags = BoolFlags::default();
        if let Some(v) = extra.is_exported {
            flags.set(FLAG_IS_EXPORTED, v);
        }
        if let Some(v) = extra.is_async {
            flags.set(FLAG_IS_ASYNC, v);
        }
        if let Some(v) = extra.is_static {
            flags.set(FLAG_IS_STATIC, v);
        }

        let name_ref = self.arena.put(name);
        let qn_ref = self.arena.put(&qualified);
        let id_ref = self.arena.put(&id);
        let doc_ref = opt_str(&mut self.arena, extra.docstring.as_deref());
        let sig_ref = opt_str(&mut self.arena, extra.signature.as_deref());
        // arktsExtractor.extractModifiers: the decorator names, on the declarations that carry them.
        let decorators = if self.variant == Variant::Arkts {
            match arkts_decorator_names(node, self.src) {
                Some(names) => self.arena.put_list(&names),
                None => NONE_STR,
            }
        } else {
            NONE_STR
        };
        let row = self.tables.push_node(&NodeRow {
            kind: node_kind_index(kind).unwrap(),
            visibility: extra.visibility.unwrap_or(0),
            flags,
            start_line,
            end_line,
            start_column: column,
            end_column: self.end_col_of(node),
            name: name_ref,
            qualified_name: qn_ref,
            id: id_ref,
            docstring: doc_ref,
            signature: sig_ref,
            decorators,
            type_parameters: NONE_STR,
            return_type: NONE_STR,
            extra_json: NONE_STR,
        });

        // Containment edge from the current scope.
        let parent_row = self.top_row();
        self.tables.push_edge(&EdgeRow {
            source_idx: parent_row,
            target_idx: row,
            kind: edge_kind_index("contains").unwrap(),
            provenance: 0,
            line: NONE,
            column: NONE,
            metadata_json: NONE_STR,
            source_id_str: NONE_STR,
            target_id_str: NONE_STR,
        });
        if kind == "function" || kind == "class" {
            self.scope_declarations.insert((parent_row, name.to_string()), (row, kind));
        }

        self.node_ids.push(id);
        if kind == "function" || kind == "method" {
            self.defined_fn_names.insert(name.to_string());
        }
        self.capture_value_ref_scope(kind, name, row, node, value_target);
        Some(row)
    }

    // --- value references (captureValueRefScope / flushValueRefs) --------------

    fn capture_value_ref_scope(&mut self, kind: &'static str, name: &str, row: u32, node: Node<'t>, value_target: bool) {
        let target_kind_ok = kind == "constant" || kind == "variable";
        if value_target
            && target_kind_ok
            && util::utf16_len(name) >= 3
            && util::has_upper_or_underscore().is_match(name)
        {
            let parent_ok = self
                .stack
                .last()
                .map(|s| matches!(s.kind, "file" | "class" | "module" | "struct" | "enum"))
                .unwrap_or(false);
            if parent_ok {
                self.fs_values.insert(name.to_string(), row);
                *self.fs_value_counts.entry(name.to_string()).or_insert(0) += 1;
            }
        }
        // A React wrapper component reads values as a constant's declaration
        // does (`${BaseMenuItemCSS}` in a styled template).
        if matches!(kind, "function" | "method" | "constant" | "variable" | "component") {
            self.value_scopes.push(ValueScope { row, node, name: name.to_string() });
        }
    }

    fn flush_value_refs(&mut self, root: Node<'t>) {
        let scopes = std::mem::take(&mut self.value_scopes);
        let mut targets = std::mem::take(&mut self.fs_values);
        let counts = std::mem::take(&mut self.fs_value_counts);
        // VALUE_REF_LANGS has no CFML grammar.
        if self.variant.is_cf() {
            return;
        }
        if std::env::var("CODEGRAPHV_VALUE_REFS").as_deref() == Ok("0") {
            return;
        }
        if targets.is_empty() || scopes.is_empty() || util::is_generated_file(self.file_path) {
            return;
        }

        // Shadow prune: count declarators of each target name across the whole
        // tree; more declarators than file-scope nodes ⇒ an inner re-binding
        // shadows the target. (TS/JS declarators are `variable_declarator`;
        // the other kinds in the TS switch belong to other grammars.)
        let mut decl_counts: HashMap<&str, u32> = HashMap::new();
        let mut dstack: Vec<Node> = vec![root];
        let mut dvisited = 0usize;
        while let Some(n) = dstack.pop() {
            if dvisited >= MAX_VALUE_REF_NODES {
                break;
            }
            dvisited += 1;
            if n.kind() == "variable_declarator" {
                if let Some(first) = n.named_child(0) {
                    if first.kind() == "identifier" {
                        let nm = self.text(first);
                        if targets.contains_key(nm) {
                            *decl_counts.entry(nm).or_insert(0) += 1;
                        }
                    }
                }
            }
            for i in 0..n.named_child_count() {
                if let Some(c) = n.named_child(i) {
                    dstack.push(c);
                }
            }
        }
        let shadowed: Vec<String> = decl_counts
            .iter()
            .filter(|(nm, c)| **c > counts.get(**nm).copied().unwrap_or(1))
            .map(|(nm, _)| nm.to_string())
            .collect();
        for nm in shadowed {
            targets.remove(&nm);
        }
        if targets.is_empty() {
            return;
        }

        let refs_kind = edge_kind_index("references").unwrap();
        for scope in &scopes {
            // Self-skip and per-scope dedupe compare node ID STRINGS (which
            // collide for same-(kind, name, line) nodes), matching the TS side.
            let mut seen: HashSet<&str> = HashSet::new();
            let mut stack: Vec<Node> = vec![scope.node];
            let mut visited = 0usize;
            while let Some(n) = stack.pop() {
                if visited >= MAX_VALUE_REF_NODES {
                    break;
                }
                visited += 1;
                if matches!(n.kind(), "identifier" | "constant" | "name" | "simple_identifier") {
                    let ref_name = self.text(n);
                    if let Some(&target_row) = targets.get(ref_name) {
                        let target_id = self.node_ids[target_row as usize].as_str();
                        if target_id != self.node_ids[scope.row as usize]
                            && ref_name != scope.name
                            && !seen.contains(&target_id)
                        {
                            seen.insert(target_id);
                            let meta = self.arena.put(r#"{"valueRef":true}"#);
                            self.tables.push_edge(&EdgeRow {
                                source_idx: scope.row,
                                target_idx: target_row,
                                kind: refs_kind,
                                provenance: 0,
                                line: NONE,
                                column: NONE,
                                metadata_json: meta,
                                source_id_str: NONE_STR,
                                target_id_str: NONE_STR,
                            });
                        }
                    }
                }
                for i in 0..n.named_child_count() {
                    if let Some(c) = n.named_child(i) {
                        stack.push(c);
                    }
                }
            }
        }
    }

    // --- function-as-value refs (#756) -----------------------------------------

    fn maybe_capture_fn_refs(&mut self, node: Node<'t>) {
        if !self.variant.is_chain() {
            return;
        }
        let Some(mode) = fnref::dispatch(node.kind()) else { return };
        if self.stack.is_empty() {
            return;
        }
        let from = self.top_row();
        for (cand, _mode) in fnref::capture(node, mode, self.src) {
            self.fn_ref_cands.push((from, cand));
        }
    }

    /// scanFnRefSubtree: capture-only walk of subtrees the main walkers skip.
    /// `walked`: subtrees a body walk has already been through.
    fn scan_fn_ref_subtree(&mut self, node: Node<'t>, depth: u32, walked: Option<&HashSet<usize>>) {
        stack_guard!();
        if depth > 12 {
            return;
        }
        if walked.map(|w| w.contains(&node.id())).unwrap_or(false) {
            return;
        }
        let kind = node.kind();
        if depth > 0
            && (is_function_type(kind) || matches!(kind, "lambda_literal" | "lambda_expression"))
        {
            return;
        }
        self.maybe_capture_fn_refs(node);
        for i in 0..node.named_child_count() {
            if let Some(c) = node.named_child(i) {
                self.scan_fn_ref_subtree(c, depth + 1, walked);
            }
        }
    }

    fn flush_fn_ref_candidates(&mut self) {
        let cands = std::mem::take(&mut self.fn_ref_cands);
        if cands.is_empty() || util::is_generated_file(self.file_path) {
            return;
        }
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for (from, c) in cands {
            // Gate: `this.<member>` always flushes; everything else must match
            // a same-file function/method or an imported name. (The `::` and
            // ungated-mode policies belong to other languages' specs.)
            if !c.name.starts_with("this.")
                && !c.name.contains("::")
                && !self.defined_fn_names.contains(&c.name)
                && !self.imported_names.contains(&c.name)
            {
                continue;
            }
            // Dedupe on the node ID STRING, not the row — ids collide for
            // same-(kind, name, line) nodes (minified one-liners) and the TS
            // side keys its dedupe on `${fromNodeId}|${name}`.
            if !seen.insert((self.node_ids[from as usize].clone(), c.name.clone())) {
                continue;
            }
            let column = util::col16(self.src, &self.line_starts, c.row, c.column_byte);
            let name_ref = self.arena.put(&c.name);
            self.tables.push_ref(&RefRow {
                from_idx: from,
                kind: FUNCTION_REF_CODE,
                line: c.line,
                column,
                reference_name: name_ref,
                candidates: NONE_STR,
                from_id_str: NONE_STR,
            });
        }
    }

    // --- the dispatcher (visitNode) --------------------------------------------

    /// Walk one node at module level. @param node: node to walk.
    fn visit_node(&mut self, node: Node<'t>) {
        stack_guard!();
        if self.variant.is_cf() {
            return self.visit_node_cf(node);
        }
        let kind = node.kind();
        let mut skip_children = false;

        // Function-as-value capture — independent of the dispatch ladder.
        self.maybe_capture_fn_refs(node);

        // `window.App = {…}` / `App.utils = {…}`: the object's functions are
        // the path's members (#2300). Its whole subtree is handled there.
        if kind == "assignment_expression" && self.extract_assigned_object_owner(node, true) {
            return;
        }

        if kind == "for_in_statement" && self.extract_for_of_object_owner(node) {
            if let Some(body) = node.child_by_field_name("body") {
                self.visit_node(body);
            }
            skip_children = true;
        } else if is_function_type(kind) {
            // (the isInsideClassLike + methodTypes overlap is Python/Ruby-only)
            self.extract_function(node, None);
            skip_children = true;
        } else if kind == "function_signature" && self.variant.is_ts() && is_ambient_function_signature(node, self.file_path) {
            // A bodiless function that no implementation follows: a
            // `declare function`, a function in a `declare module` body or a `.d.ts`.
            self.extract_function(node, None);
            skip_children = true;
        } else if is_class_node(self.variant, node) {
            self.extract_class(node);
            skip_children = true;
        } else if is_method_type(self.variant, kind)
            && (!is_signature_method_type(kind) || self.inside_class_like())
        {
            if classify_ts_class_member(node) == Member::Property {
                let prop = self.extract_property(node);
                // The initializer walked under the property took its own
                // candidates; the scan covers the rest of the field.
                let mut walked: Option<HashSet<usize>> = None;
                if let (Some((row, name)), Some(value)) = (prop, node.child_by_field_name("value")) {
                    self.stack.push(Scope { row, kind: "property", name });
                    self.visit_function_body(value);
                    self.stack.pop();
                    walked = Some(HashSet::from([value.id()]));
                }
                self.scan_fn_ref_subtree(node, 0, walked.as_ref());
            } else {
                self.extract_method(node);
            }
            skip_children = true;
        } else if self.variant.is_ts() && kind == "interface_declaration" {
            self.extract_interface(node);
            skip_children = true;
        } else if self.variant == Variant::Arkts && kind == "struct_declaration" {
            self.extract_struct(node);
            skip_children = true;
        } else if self.variant.is_ts() && kind == "enum_declaration" {
            self.extract_enum(node);
            skip_children = true;
        } else if self.variant.is_ts() && kind == "type_alias_declaration" {
            skip_children = self.extract_type_alias(node);
        } else if is_variable_type(kind) && !self.inside_class_like() {
            // An initializer extract_variable walked under the symbol it
            // declares (a constant's, a component wrapper's) captured its own
            // candidates; the scan skips it.
            let walked = self.extract_variable(node);
            self.scan_fn_ref_subtree(node, 0, walked.as_ref());
            skip_children = true;
        } else if kind == "import_statement" {
            self.extract_import(node);
        } else if kind == "export_statement" && node.child_by_field_name("source").is_some() {
            // Re-export: `export { X } from './y'`, `export * from './y'`. It
            // imports the module as `import … from` does (an import node and a
            // reference to the module), then links each re-exported name.
            let before = self.tables.node_count;
            self.extract_import(node);
            crate::stack::note_re_export_imports(self.tables.node_count - before);
            self.emit_re_export_refs(node);
        } else if kind == "export_statement" && self.variant.is_chain() && self.extract_default_export_object(node) {
            // `export default { … }`: a Vuex module, or any other object with
            // function members (upstream b66de29e, their #3393).
            skip_children = true;
        } else if self.is_call_type(kind) {
            self.extract_call(node);
        } else if kind == "new_expression" {
            self.extract_instantiation(node);
        } else if is_property_type(self.variant, kind) && self.inside_class_like() {
            // NOTE: `property_signature` / `method_signature` used to be handled
            // here together, hanging their type annotations off the ENCLOSING
            // INTERFACE — the only anchor available while the members themselves
            // went unextracted. Since #1638 `method_signature` is a method type
            // and `property_signature` a property type, so the method branch
            // above claims the first (under the same inside_class_like guard
            // this branch had) and this one extracts the second as a real node.
            // The `references` edges survive — extract_method and
            // extract_property each call extract_type_annotations — but now hang
            // off the member, the more precise anchor: `Api::fetch → PageId`
            // says which member wants the type, where `Api → PageId` only said
            // the file did.
            self.extract_property(node);
            self.scan_fn_ref_subtree(node, 0, None);
            skip_children = true;
        }

        if !skip_children {
            for i in 0..node.named_child_count() {
                if let Some(c) = node.named_child(i) {
                    self.visit_node(c);
                }
            }
        }
    }

    // --- visitFunctionBody ------------------------------------------------------

    fn visit_function_body(&mut self, body: Node<'t>) {
        self.visit_for_calls_and_structure(body);
    }

    /// Walk one node inside a function body. @param node: node to walk.
    fn visit_for_calls_and_structure(&mut self, node: Node<'t>) {
        stack_guard!();
        if self.variant.is_cf() {
            return self.visit_body_cf(node);
        }
        if !self.apart.is_empty() && self.apart.contains(&node.id()) {
            return;
        }
        let kind = node.kind();
        self.maybe_capture_fn_refs(node);

        if kind == "object" && self.returned_by_walked_function(node) {
            self.extract_returned_members(node);
            return;
        }

        // A named object literal in a body (an IIFE's `const App = {…}`) owns
        // its function members as one at module scope does, and so does
        // `window.App = {…}` written in here (#2300). Each handles its subtree.
        if kind == "variable_declarator" && self.extract_local_object_owner(node) {
            return;
        }
        if kind == "assignment_expression" && self.extract_assigned_object_owner(node, false) {
            return;
        }
        if kind == "for_in_statement" && self.extract_for_of_object_owner(node) {
            if let Some(body) = node.child_by_field_name("body") {
                self.visit_for_calls_and_structure(body);
            }
            return;
        }

        if self.is_call_type(kind) {
            self.extract_call(node);
        } else if kind == "new_expression" {
            self.extract_instantiation(node);
        }

        // Local variable type annotations (TS family only).
        if self.variant.is_ts() && kind == "variable_declarator" {
            let owner = self.top_row();
            self.extract_variable_type_annotation(node, owner);
        }

        // Nested NAMED functions become their own nodes — and so does the
        // function a React handler hook binds a name to (`const onPress =
        // useCallback(() => {…}, [])`). Mirrors TreeSitterExtractor's
        // reactHookBoundName.
        if is_function_type(kind) {
            let name = self.extract_name(node);
            if name != "<anonymous>" {
                self.extract_function(node, None);
                return;
            }
            if let Some(bound) = self.react_hook_bound_name(node) {
                self.extract_function(node, Some(bound));
                return;
            }
            // `const run = Effect.fn("Session.run")(function* () {…})` (#1747):
            // the same declarator binding through a curried wrapper. Mirrors
            // TreeSitterExtractor's curriedWrapperBoundName.
            if let Some(bound) = self.curried_wrapper_bound_name(node) {
                self.extract_function(node, Some(bound));
                return;
            }
            // `const handleClear = () => {…}` inside a body (#1669): named by
            // its declarator, like at module scope. Mirrors
            // TreeSitterExtractor's declaratorBoundFunction.
            if self.declarator_bound_function(node) {
                self.extract_function(node, None);
                return;
            }
            // `Ctor.prototype.m = function () {…}` in a body (a module wrapper, a factory) is a
            // method of the constructor declared beside it (#2966). Mirrors
            // TreeSitterExtractor's visitFunctionBody.
            let constructor_member = node
                .parent()
                .filter(|p| p.kind() == "assignment_expression")
                .is_some_and(|assignment| self.constructor_member(assignment, node).is_some());
            if constructor_member {
                self.extract_function(node, None);
                return;
            }
        }

        if is_class_node(self.variant, node) {
            self.extract_class(node);
            return;
        }
        if self.variant == Variant::Arkts && kind == "struct_declaration" {
            self.extract_struct(node);
            return;
        }
        if self.variant.is_ts() && kind == "enum_declaration" {
            self.extract_enum(node);
            return;
        }
        if self.variant.is_ts() && kind == "interface_declaration" {
            self.extract_interface(node);
            return;
        }

        for i in 0..node.named_child_count() {
            if let Some(c) = node.named_child(i) {
                self.visit_for_calls_and_structure(c);
            }
        }
    }

    // --- name / signature / modifier helpers ------------------------------------

    /// Whether an anonymous function is the whole value of a
    /// `variable_declarator` with a plain identifier name —
    /// `const NAME = () => {…}` / `= function () {…}`.
    fn declarator_bound_function(&self, node: Node<'t>) -> bool {
        if !self.variant.is_chain() || !matches!(node.kind(), "arrow_function" | "function_expression") {
            return false;
        }
        let Some(declarator) = node.parent() else { return false };
        if declarator.kind() != "variable_declarator" {
            return false;
        }
        let Some(value) = declarator.child_by_field_name("value") else { return false };
        if value.start_byte() != node.start_byte() || value.end_byte() != node.end_byte() {
            return false;
        }
        declarator
            .child_by_field_name("name")
            .map(|n| n.kind() == "identifier")
            .unwrap_or(false)
    }

    /// The declarator name a React handler hook binds an anonymous function
    /// to — `const NAME = useCallback(<node>, [...])` (also `React.useCallback`,
    /// `useEffectEvent`, `useEvent`) — or None for any other shape. The node
    /// must be the call's FIRST argument and the call's value must be bound
    /// directly by a `variable_declarator`.
    fn react_hook_bound_name(&self, node: Node<'t>) -> Option<String> {
        if !self.variant.is_chain() || !matches!(node.kind(), "arrow_function" | "function_expression") {
            return None;
        }
        let args = node.parent()?;
        if args.kind() != "arguments" {
            return None;
        }
        let first = args.named_child(0)?;
        if first.start_byte() != node.start_byte() || first.end_byte() != node.end_byte() {
            return None;
        }
        let call = args.parent()?;
        if call.kind() != "call_expression" {
            return None;
        }
        let callee = call.child_by_field_name("function")?;
        let callee_text = self.text(callee);
        let hook = callee_text.strip_prefix("React.").unwrap_or(callee_text);
        if !matches!(hook, "useCallback" | "useEffectEvent" | "useEvent") {
            return None;
        }
        let declarator = call.parent()?;
        if declarator.kind() != "variable_declarator" {
            return None;
        }
        let name_node = declarator.child_by_field_name("name")?;
        if name_node.kind() != "identifier" {
            return None;
        }
        Some(self.text(name_node).to_string())
    }

    /// The declarator name for an anonymous function passed to a CURRIED
    /// wrapper call — `const NAME = factory(...)(function () {…})` — or the
    /// property key when the call is an object member, `{ NAME: factory(...)(fn) }`;
    /// else None.
    ///
    /// `react_hook_bound_name` above names a function through the declarator
    /// that binds it; the shape is general, but that method is bounded to the
    /// three React handler hooks. This is the same shape with a different,
    /// equally decidable bound: the callee is itself a call, i.e. a factory
    /// that returns the wrapper (#1747). Requiring that keeps it narrow —
    /// `useMemo(|| …, [])` and `arr.map(…)` are single calls and stay
    /// anonymous, exactly as before.
    ///
    /// Generators are admitted here and not in `react_hook_bound_name`: a
    /// React handler is never a generator, while `function*` is the common
    /// form in the ecosystem this shape comes from.
    ///
    /// Mirrors TreeSitterExtractor's curriedWrapperBoundName.
    fn curried_wrapper_bound_name(&self, node: Node<'t>) -> Option<String> {
        if !self.variant.is_chain() || !matches!(
            node.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        ) {
            return None;
        }
        let args = node.parent()?;
        if args.kind() != "arguments" {
            return None;
        }
        let first = args.named_child(0)?;
        if first.start_byte() != node.start_byte() || first.end_byte() != node.end_byte() {
            return None;
        }
        let call = args.parent()?;
        if call.kind() != "call_expression" {
            return None;
        }
        // The bound that replaces the hook allowlist: the thing being called
        // is itself a call, so this is a curried wrapper's second application.
        let callee = call.child_by_field_name("function")?;
        if callee.kind() != "call_expression" {
            return None;
        }
        let binder = call.parent()?;
        // `{ getMode: Effect.fn("…")(function* () {…}) }`: an object member is
        // named by its property key, as extract_object_literal_functions names
        // `key: () => {}`.
        if binder.kind() == "pair" {
            let key = binder.child_by_field_name("key")?;
            let value = binder.child_by_field_name("value")?;
            if value.start_byte() != call.start_byte() || value.end_byte() != call.end_byte() {
                return None;
            }
            return Some(util::object_key_name(self.text(key)));
        }
        if binder.kind() != "variable_declarator" {
            return None;
        }
        let name_node = binder.child_by_field_name("name")?;
        if name_node.kind() != "identifier" {
            return None;
        }
        Some(self.text(name_node).to_string())
    }

    /// extractName / extractNameRaw for the TS/JS configs.
    fn extract_name(&self, node: Node) -> String {
        // javascriptExtractor.resolveName: field_definition names its key the
        // `property` field.
        if matches!(self.variant, Variant::Javascript | Variant::Jsx) && node.kind() == "field_definition" {
            if let Some(prop) = node.child_by_field_name("property") {
                return self.text(prop).to_string();
            }
        }
        if let Some(name_node) = node.child_by_field_name("name") {
            return self.text(name_node).to_string();
        }
        if matches!(node.kind(), "arrow_function" | "function_expression" | "generator_function") {
            return "<anonymous>".to_string();
        }
        for i in 0..node.named_child_count() {
            if let Some(c) = node.named_child(i) {
                if matches!(c.kind(), "identifier" | "type_identifier" | "simple_identifier" | "constant") {
                    return self.text(c).to_string();
                }
            }
        }
        "<anonymous>".to_string()
    }

    /// typescriptExtractor.getSignature / javascriptExtractor.getSignature.
    fn signature_of(&self, node: Node) -> Option<String> {
        let params = node.child_by_field_name("parameters")?;
        let mut sig = self.text(params).to_string();
        if self.variant.is_ts() {
            if let Some(ret) = node.child_by_field_name("return_type") {
                let ret_text = self.text(ret);
                let stripped = ret_text.strip_prefix(':').unwrap_or(ret_text).trim_start();
                sig.push_str(": ");
                sig.push_str(stripped);
            }
        }
        Some(sig)
    }

    /// typescriptExtractor.getVisibility (TS only — JS has no hook).
    fn visibility_of(&self, node: Node) -> Option<u8> {
        if self.variant.is_cf() {
            return self.cf_visibility(node);
        }
        if !self.variant.is_ts() {
            return None;
        }
        for i in 0..node.child_count() {
            let child = node.child(i)?;
            if child.kind() == "accessibility_modifier" {
                return match self.text(child) {
                    "public" => Some(1),
                    "private" => Some(2),
                    "protected" => Some(3),
                    _ => None,
                };
            }
        }
        None
    }

    /// isExported: walk the parent chain for an export_statement, then ask
    /// whether a `declare module '…'` / `declare global` body exports it.
    fn is_exported(&self, node: Node) -> bool {
        let mut cur = node.parent();
        while let Some(p) = cur {
            if p.kind() == "export_statement" {
                return true;
            }
            cur = p.parent();
        }
        is_ambient_export(node)
    }

    /// The typescript extractor's callTypes, plus ArkTS's ArkUI component and detached-chain shapes.
    fn is_call_type(&self, kind: &str) -> bool {
        kind == "call_expression"
            || (self.variant == Variant::Arkts && matches!(kind, "arkui_component_expression" | "leading_dot_expression"))
    }

    fn has_keyword_child(&self, node: Node, kw: &str) -> bool {
        for i in 0..node.child_count() {
            if let Some(c) = node.child(i) {
                if c.kind() == kw {
                    return true;
                }
            }
        }
        false
    }

    fn is_async(&self, node: Node) -> bool {
        self.has_keyword_child(node, "async")
    }

    /// The isAsync hook's answer: absent for the CFML grammars.
    fn async_flag(&self, node: Node) -> Option<bool> {
        (!self.variant.is_cf()).then(|| self.is_async(node))
    }

    /// The isExported hook's answer for a declaration that carries it: absent for the CFML
    /// grammars, which have no hook.
    fn exported_flag(&self, node: Node) -> Option<bool> {
        (!self.variant.is_cf()).then(|| self.is_exported(node))
    }

    /// A member's own `static` keyword: the isStatic hook TS and JS share
    /// (hasStaticModifier, #2761).
    fn is_static(&self, node: Node) -> Option<bool> {
        if self.variant.is_cf() {
            return None;
        }
        Some(self.has_keyword_child(node, "static"))
    }

    /// Whether a declaration's names keep their first value: `const` and `using`. @param node: the declaration.
    fn is_const_decl(&self, node: Node) -> bool {
        is_variable_type(node.kind()) && (self.has_keyword_child(node, "const") || self.has_keyword_child(node, "using"))
    }

    // (extract_* functions continue in impl blocks below)
}

/// classifyTsClassMember (#808): a class field is a METHOD only when its value
/// is callable (arrow / function expression / HOF call wrapping one).
#[derive(PartialEq)]
enum Member {
    Method,
    Property,
}

fn classify_ts_class_member(node: Node) -> Member {
    if !matches!(node.kind(), "public_field_definition" | "field_definition") {
        return Member::Method;
    }
    for i in 0..node.named_child_count() {
        let Some(child) = node.named_child(i) else { continue };
        if matches!(child.kind(), "arrow_function" | "function_expression") {
            return Member::Method;
        }
        if child.kind() == "call_expression" {
            if let Some(args) = child.child_by_field_name("arguments") {
                for j in 0..args.named_child_count() {
                    if let Some(arg) = args.named_child(j) {
                        if matches!(arg.kind(), "arrow_function" | "function_expression") {
                            return Member::Method;
                        }
                    }
                }
            }
        }
    }
    Member::Property
}

/// Where a function held by a variable with a type of its own begins: at the variable, so that the overloads in that type are part of the function.
/// @param kind: the node's kind. @param node: the function's expression.
fn annotated_declarator<'t>(kind: &str, node: Node<'t>) -> Option<Node<'t>> {
    let holder = node.parent().filter(|p| kind == "function" && p.kind() == "variable_declarator")?;
    holder.child_by_field_name("type").map(|_| holder)
}

/// typescriptExtractor.resolveBody / javascriptExtractor.resolveBody: the body
/// of a function-valued class field, nested in the arrow / HOF-wrapped arrow.
fn resolve_field_body(node: Node) -> Option<Node> {
    if !matches!(node.kind(), "public_field_definition" | "field_definition") {
        return None;
    }
    for i in 0..node.named_child_count() {
        let child = node.named_child(i)?;
        if matches!(child.kind(), "arrow_function" | "function_expression") {
            return child.child_by_field_name("body");
        }
        if child.kind() == "call_expression" {
            if let Some(args) = child.child_by_field_name("arguments") {
                for j in 0..args.named_child_count() {
                    if let Some(arg) = args.named_child(j) {
                        if matches!(arg.kind(), "arrow_function" | "function_expression") {
                            return arg.child_by_field_name("body");
                        }
                    }
                }
            }
        }
    }
    None
}

/// resolveBody ?? getChildByField(node, 'body') — the body-walk resolution.
fn body_of(node: Node) -> Option<Node> {
    resolve_field_body(node).or_else(|| node.child_by_field_name("body"))
}

/// isAmbientExport (languages/typescript.ts): declared in a `declare module
/// 'x' { … }` or `declare global { … }` body, which TypeScript exports without
/// an `export` keyword unless the body holds an export declaration of its own.
fn is_ambient_export(node: Node) -> bool {
    let mut cur = node.parent();
    while let Some(p) = cur {
        if p.kind() == "statement_block" && has_export_declaration(p) {
            return false;
        }
        if p.kind() == "ambient_declaration" {
            // `declare global` is the keyword and a bare block, with no field names.
            for i in 0..p.child_count() {
                if p.child(i).is_some_and(|c| c.kind() == "global") {
                    return true;
                }
            }
            if let Some(declared) = p.named_child(0) {
                if declared.kind() == "module"
                    && declared.child_by_field_name("name").is_some_and(|n| n.kind() == "string")
                {
                    return true;
                }
            }
        }
        cur = p.parent();
    }
    false
}

/// isAmbientFunctionSignature (languages/typescript.ts): a bodiless
/// `function_signature` that is a function's declaration, not an overload of
/// an implementation that follows it — a `declare function`, one in a
/// `declare global` body, a declaration file's (`.d.ts`, `.d.mts`, `.d.cts`)
/// own, and one a declaration file's `declare module 'x'` body declares.
/// Never a namespace's (`declare namespace`, `module Foo {}`), nor one in an
/// ordinary module file's `declare module` body, an augmentation.
fn is_ambient_function_signature(node: Node, file_path: &str) -> bool {
    if node.kind() != "function_signature" {
        return false;
    }
    let lower = file_path.to_ascii_lowercase();
    let declaration_file = lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts");
    let mut ambient = false;
    let mut cur = node.parent();
    while let Some(p) = cur {
        match p.kind() {
            "internal_module" => return false,
            // `declare module 'x'`; `module Foo {}` is a namespace.
            "module" => {
                return declaration_file
                    && p.child_by_field_name("name").is_some_and(|n| n.kind() == "string");
            }
            "ambient_declaration" => ambient = true,
            _ => {}
        }
        cur = p.parent();
    }
    ambient || declaration_file
}

/// hasExportDeclaration: a statement that exports by name or by assignment
/// (`export {…}`, `export =`, `export default x`), not by declaring.
fn has_export_declaration(block: Node) -> bool {
    for i in 0..block.named_child_count() {
        if let Some(statement) = block.named_child(i) {
            if statement.kind() == "export_statement" && statement.child_by_field_name("declaration").is_none() {
                return true;
            }
        }
    }
    false
}

/// collectDecoratorNames (languages/arkts.ts): the decorators written on a struct, field, method
/// or function: the `decorator` siblings right before it, then its own `decorator` children.
fn arkts_decorator_names(node: Node, src: &str) -> Option<Vec<String>> {
    if !matches!(node.kind(), "struct_declaration" | "public_field_definition" | "method_definition" | "function_declaration") {
        return None;
    }
    let name_of = |dec: Node| -> Option<String> {
        for i in 0..dec.named_child_count() {
            let Some(child) = dec.named_child(i) else { continue };
            if child.kind() == "identifier" {
                return Some(src[child.byte_range()].to_string());
            }
            if child.kind() == "call_expression" {
                let f = child.child_by_field_name("function")?;
                return (f.kind() == "identifier").then(|| src[f.byte_range()].to_string());
            }
        }
        None
    };
    let mut names = Vec::new();
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i).filter(|c| c.kind() == "decorator") {
            names.extend(name_of(child));
        }
    }
    if let Some(parent) = node.parent() {
        let start = node.start_byte();
        let idx = (0..parent.named_child_count()).find(|&i| parent.named_child(i).is_some_and(|s| s.start_byte() == start));
        let mut before = Vec::new();
        let mut i = idx.map_or(-1, |i| i as isize) - 1;
        while i >= 0 {
            let Some(sib) = parent.named_child(i as usize).filter(|s| s.kind() == "decorator") else { break };
            before.extend(name_of(sib));
            i -= 1;
        }
        before.reverse();
        before.extend(names);
        names = before;
    }
    (!names.is_empty()).then_some(names)
}

fn opt_str(arena: &mut Arena, s: Option<&str>) -> StrRef {
    match s {
        Some(s) => arena.put(s),
        None => NONE_STR,
    }
}
