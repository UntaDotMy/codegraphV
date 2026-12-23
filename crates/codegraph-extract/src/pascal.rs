//! Pascal / Delphi extraction — a port of languages/pascal.ts over the generic walk of
//! `TreeSitterExtractor` (src/extraction/tree-sitter.ts) with its Pascal branches
//! (visitPascalNode and the routines after it): a unit's module node, `declType` classes,
//! interfaces, enums and aliases, `uses` imports, implementation `defProc`s matched to the
//! routines their class or interface section declared (methodIndex), nested routines, the
//! calls of routine bodies — paren'd, paren-less (`Obj.Free;`) and the names that may run a
//! parameterless routine (#2514), with the source text standing in for a broken tree's
//! routines — the `@Handler` function values (#756) and the same-file constant reads.
//!
//! The walk reads the pre-parsed source; a routine's signature reads the file as written
//! (`signatureAsWritten`). The preParse keeps UTF-16 offsets, so a node's span maps onto the
//! file as written by its UTF-16 offsets.

use crate::buffers::{
    build_meta, edge_kind_index, node_kind_index, Arena, BoolFlags, EdgeRow, EmitOut, NodeRow,
    RefRow, StrRef, Tables, FLAG_IS_EXPORTED, FLAG_IS_STATIC, FUNCTION_REF_CODE, NONE, NONE_STR,
};
use crate::docstring::preceding_docstring;
use crate::ids;
use crate::textutil as util;
use crate::ts::Node;
use codegraph_types::jscompat::{is_js_space, js_trim, js_trim_end, js_trim_start};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const MAX_VALUE_REF_NODES: usize = 20_000;

/// PASCAL_NOT_ROUTINES (tree-sitter.ts): bare names never a project routine's call.
fn is_not_routine(lower: &str) -> bool {
    matches!(
        lower,
        "self" | "result" | "true" | "false" | "nil" | "exit" | "break" | "continue"
    )
}

/// PASCAL_SYSTEM_NAMES (languages/pascal-system.ts).
pub fn is_system_name(lower: &str) -> bool {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "abs",
            "addr",
            "arctan",
            "assert",
            "assigned",
            "assignfile",
            "atomiccmpexchange",
            "atomicdecrement",
            "atomicexchange",
            "atomicincrement",
            "blockread",
            "blockwrite",
            "break",
            "chdir",
            "chr",
            "closefile",
            "concat",
            "continue",
            "copy",
            "cos",
            "dec",
            "default",
            "delete",
            "dispose",
            "eof",
            "eoln",
            "exclude",
            "exit",
            "exp",
            "fail",
            "filepos",
            "filesize",
            "fillchar",
            "finalize",
            "frac",
            "freemem",
            "getdir",
            "getmem",
            "gettypekind",
            "halt",
            "hasweakref",
            "hi",
            "high",
            "inc",
            "include",
            "initialize",
            "insert",
            "int",
            "ioresult",
            "isconstvalue",
            "ismanagedtype",
            "length",
            "ln",
            "lo",
            "low",
            "mkdir",
            "move",
            "new",
            "odd",
            "ord",
            "paramcount",
            "paramstr",
            "pi",
            "pred",
            "ptr",
            "random",
            "randomize",
            "read",
            "readln",
            "reallocmem",
            "returnaddress",
            "rmdir",
            "round",
            "runerror",
            "setlength",
            "setstring",
            "sin",
            "sizeof",
            "slice",
            "sqr",
            "sqrt",
            "str",
            "succ",
            "swap",
            "trunc",
            "typehandle",
            "typeinfo",
            "typeof",
            "uniquestring",
            "upcase",
            "val",
            "vararrayredim",
            "write",
            "writeln",
            "abort",
            "date",
            "datetostr",
            "floattostr",
            "format",
            "freeandnil",
            "inttostr",
            "lowercase",
            "now",
            "pos",
            "strtodate",
            "strtofloat",
            "strtoint",
            "time",
            "trim",
            "uppercase",
            "ansichar",
            "ansistring",
            "boolean",
            "byte",
            "bytebool",
            "cardinal",
            "char",
            "comp",
            "currency",
            "double",
            "extended",
            "int16",
            "int32",
            "int64",
            "int8",
            "integer",
            "longbool",
            "longint",
            "longword",
            "nativeint",
            "nativeuint",
            "olevariant",
            "pansichar",
            "pchar",
            "pointer",
            "pwidechar",
            "rawbytestring",
            "real",
            "shortint",
            "shortstring",
            "single",
            "smallint",
            "string",
            "uint16",
            "uint32",
            "uint64",
            "uint8",
            "unicodestring",
            "utf8string",
            "variant",
            "widechar",
            "widestring",
            "word",
            "wordbool",
        ]
        .into_iter()
        .collect()
    })
    .contains(lower)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `/^\w+$/` with JS's ASCII `\w`.
fn is_word(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_word_char)
}

/// `/^[A-Za-z_]\w*$/`.
fn is_ascii_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(is_word_char)
}

/// A local declared with a routine type written out (`procedure of object`).
const PASCAL_ROUTINE_TYPE: &str = "procedure";

/// `/^[TI][A-Z]/` — the Delphi type-naming convention.
fn is_type_like(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && (b[0] == b'T' || b[0] == b'I') && b[1].is_ascii_uppercase()
}

/// PASCAL_DATA_NAME: `/^(?:F[A-Z][a-z]|[TE][A-Z][a-z]|[A-Z][A-Z0-9_]*$)/`.
fn is_data_name_shape(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() >= 3
        && (b[0] == b'F' || b[0] == b'T' || b[0] == b'E')
        && b[1].is_ascii_uppercase()
        && b[2].is_ascii_lowercase()
    {
        return true;
    }
    !b.is_empty()
        && b[0].is_ascii_uppercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
}

/// `/^[a-z][A-Za-z]*$/`.
fn is_lower_word(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b[0].is_ascii_lowercase() && b[1..].iter().all(|c| c.is_ascii_alphabetic())
}

/// `/^F?On[A-Z]/` — an event's name.
fn is_event_name(s: &str) -> bool {
    let s = s.strip_prefix('F').unwrap_or(s);
    let b = s.as_bytes();
    b.len() >= 3 && b[0] == b'O' && b[1] == b'n' && b[2].is_ascii_uppercase()
}

/// `/^k[A-Z]/` on a node type — a keyword token.
fn is_keyword_kind(kind: &str) -> bool {
    let b = kind.as_bytes();
    b.len() >= 2 && b[0] == b'k' && b[1].is_ascii_uppercase()
}

/// `.replace(/<[^>]*>/g, '')`.
fn strip_angles(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        match rest[i..].find('>') {
            Some(j) => rest = &rest[i + j + 1..],
            None => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The lowercase routine keywords a header starts with.
fn is_routine_keyword(word: &str) -> bool {
    [
        "procedure",
        "function",
        "constructor",
        "destructor",
        "operator",
    ]
    .iter()
    .any(|k| k.eq_ignore_ascii_case(word))
}

fn named_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn find_named<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    named_children(node).into_iter().find(|c| c.kind() == kind)
}

fn last_named<'t>(node: Node<'t>) -> Option<Node<'t>> {
    node.named_child_count()
        .checked_sub(1)
        .and_then(|i| node.named_child(i))
}

fn same(a: Option<Node>, b: Node) -> bool {
    a.is_some_and(|a| a.id() == b.id())
}

struct Scope {
    row: u32,
    kind: &'static str,
    name: String,
}

/// A node made so far, as the walk's lookups read `this.nodes`.
struct Rec {
    id: String,
    kind: &'static str,
    name: String,
    qualified_name: String,
}

/// A `pascalScopes` entry: the names a routine declares (lowercased → declared type).
struct PScope {
    locals: HashMap<String, Option<String>>,
    class_qn: Option<String>,
    routine: Option<String>,
    start_line: u32,
}

/// PascalTextRoutine: a routine header of the source text, for a broken tree's regions.
struct TextRoutine {
    line: u32,
    class_qn: Option<String>,
    routine: Option<String>,
    locals: HashMap<String, Option<String>>,
}

/// pascalScopeAt's answer: the class and routine a name belongs to, with the source text's
/// declarations (an index into the text routines) when the text says whose it is.
struct ScopeView {
    class_qn: Option<String>,
    routine: Option<String>,
    text: Option<usize>,
}

/// What an assignment target contributes to a paren-less name.
enum AssignTarget {
    Mode(&'static str),
    Name(String),
}

struct PendingRef {
    from: u32,
    name: String,
    line: u32,
    column: u32,
}

struct Cand {
    from: u32,
    name: String,
    line: u32,
    column: u32,
}

struct ValueScope<'t> {
    row: u32,
    node: Node<'t>,
    name: String,
}

#[derive(Default)]
struct Extra {
    docstring: Option<String>,
    signature: Option<String>,
    visibility: u8,
    is_exported: Option<bool>,
    is_static: Option<bool>,
    return_type: Option<String>,
    qualified_name: Option<String>,
}

/// The file as written, addressed by the pre-parsed source's spans.
struct Written<'t> {
    text: &'t str,
    /// Set when the preParse changed a byte length: the UTF-16 offset of each pre-parsed byte,
    /// and the written byte of each UTF-16 offset.
    map: Option<(Vec<u32>, Vec<usize>)>,
}

impl<'t> Written<'t> {
    fn new(pre: &str, text: &'t str) -> Self {
        if pre.len() == text.len() {
            return Written { text, map: None };
        }
        let mut pre_units = vec![0u32; pre.len() + 1];
        let mut units = 0u32;
        for (i, c) in pre.char_indices() {
            pre_units[i] = units;
            units += c.len_utf16() as u32;
        }
        pre_units[pre.len()] = units;
        let mut bytes = Vec::with_capacity(text.len() + 1);
        for (i, c) in text.char_indices() {
            for _ in 0..c.len_utf16() {
                bytes.push(i);
            }
        }
        bytes.push(text.len());
        Written {
            text,
            map: Some((pre_units, bytes)),
        }
    }

    fn slice(&self, node: Node) -> &'t str {
        let range = node.byte_range();
        match &self.map {
            None => self.text.get(range).unwrap_or(""),
            Some((pre_units, bytes)) => {
                let at = |b: usize| {
                    bytes
                        .get(pre_units[b] as usize)
                        .copied()
                        .unwrap_or(self.text.len())
                };
                let (s, e) = (at(range.start), at(range.end));
                self.text.get(s..e.max(s)).unwrap_or("")
            }
        }
    }
}

/// The routine keywords a header's name follows (`class` may come before them).
const ROUTINE_HEADER_KEYWORDS: [&str; 5] = ["kProcedure", "kFunction", "kConstructor", "kDestructor", "kOperator"];

/// Type names an implementation header may write for the type its declaration names otherwise.
fn type_synonym(ty: &str) -> &str {
    match ty {
        "longint" => "integer",
        "longword" | "dword" => "cardinal",
        _ => ty,
    }
}

/// A Pascal routine's declaration, as an implementation header is matched to it (#3453).
struct RoutineCandidate {
    /// The routine's node row.
    row: u32,
    /// One `modifier:type` per parameter: what tells overloads apart, with the result type.
    params: Vec<String>,
    /// `params`, `;`-joined.
    signature: String,
    /// The result type a function or an operator declares; empty for a procedure.
    result: String,
    implemented: bool,
    overloaded: bool,
    /// The start byte of the implementation the node was located at.
    body: Option<usize>,
}

struct Walker<'t> {
    src: &'t str,
    written: Written<'t>,
    file_path: &'t str,
    line_starts: Vec<usize>,
    has_error: bool,
    arena: Arena,
    node_id_allocator: ids::NodeIdAllocator,
    tables: Tables,
    stack: Vec<Scope>,
    nodes: Vec<Rec>,
    /// Each routine declaration by the names an implementation header may call it (`tlist<1>.add`,
    /// `add` for a free one): indices into `routine_candidates`.
    routine_index: HashMap<String, Vec<usize>>,
    routine_candidates: Vec<RoutineCandidate>,
    pscopes: Vec<PScope>,
    text_routines: Option<Vec<TextRoutine>>,
    with_depth: u32,
    data_name_sets: HashMap<String, HashSet<String>>,
    reads: Vec<(PendingRef, String, String)>,
    assigned: HashMap<String, HashSet<String>>,
    imported_names: HashSet<String>,
    fn_ref_cands: Vec<Cand>,
    fs_values: HashMap<String, u32>,
    fs_value_counts: HashMap<String, u32>,
    value_scopes: Vec<ValueScope<'t>>,
}

/// The tables of one file. @param file_path: the file; @param source: its text to parse; @param as_written: its text.
pub fn extract(file_path: &str, source: &str, as_written: &str) -> Result<EmitOut, String> {
    let grammar = crate::langs::grammar_for("pascal").ok_or("no pascal grammar")?;
    let t0 = std::time::Instant::now();
    let tree = crate::ts::parse(&grammar, "pascal", source)?;
    let root = tree.root_node();
    let mut w = Walker {
        src: source,
        written: Written::new(source, as_written),
        file_path,
        line_starts: util::line_starts(source),
        has_error: root.has_error(),
        arena: Arena::default(),
        node_id_allocator: ids::NodeIdAllocator::default(),
        tables: Tables::default(),
        stack: Vec::new(),
        nodes: Vec::new(),
        routine_index: HashMap::new(),
        routine_candidates: Vec::new(),
        pscopes: Vec::new(),
        text_routines: None,
        with_depth: 0,
        data_name_sets: HashMap::new(),
        reads: Vec::new(),
        assigned: HashMap::new(),
        imported_names: HashSet::new(),
        fn_ref_cands: Vec::new(),
        fs_values: HashMap::new(),
        fs_value_counts: HashMap::new(),
        value_scopes: Vec::new(),
    };

    // File node (tree-sitter.ts extract()).
    let line_count = source.bytes().filter(|b| *b == b'\n').count() as u32 + 1;
    let base_name = file_path.rsplit(['/', '\\']).next().unwrap_or(file_path);
    let mut flags = BoolFlags::default();
    flags.set(FLAG_IS_EXPORTED, false);
    let file_id = ids::file_node_id(file_path);
    let id_ref = w.arena.put(&file_id);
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
        id: id_ref,
        docstring: NONE_STR,
        signature: NONE_STR,
        decorators: NONE_STR,
        type_parameters: NONE_STR,
        return_type: NONE_STR,
        extra_json: NONE_STR,
    });
    w.nodes.push(Rec {
        id: file_id,
        kind: "file",
        name: base_name.to_string(),
        qualified_name: file_path.to_string(),
    });
    w.stack.push(Scope {
        row: 0,
        kind: "file",
        name: base_name.to_string(),
    });

    w.visit_node(root);
    w.flush_fn_ref_candidates();
    w.flush_value_refs(root);
    w.flush_pascal_reads();
    w.stack.pop();

    let duration_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let meta = build_meta(&w.tables, w.arena.len(), NONE_STR, duration_ms);
    Ok(EmitOut {
        script: None,
        meta,
        nodes: w.tables.nodes,
        edges: w.tables.edges,
        refs: w.tables.refs,
        arena: w.arena.into_vec(),
    })
}

fn opt_str(arena: &mut Arena, s: Option<&str>) -> StrRef {
    match s {
        Some(v) => arena.put(v),
        None => NONE_STR,
    }
}

impl<'t> Walker<'t> {
    fn text(&self, node: Node) -> &'t str {
        &self.src[node.byte_range()]
    }
    fn line_of(&self, node: Node) -> u32 {
        node.start_position().row as u32 + 1
    }
    fn col_of(&self, node: Node) -> u32 {
        util::col16(
            self.src,
            &self.line_starts,
            node.start_position().row,
            node.start_byte(),
        )
    }
    fn end_col_of(&self, node: Node) -> u32 {
        util::col16(
            self.src,
            &self.line_starts,
            node.end_position().row,
            node.end_byte(),
        )
    }
    fn top_row(&self) -> u32 {
        self.stack.last().map(|s| s.row).unwrap_or(0)
    }
    fn inside_class_like(&self) -> bool {
        self.stack.last().is_some_and(|s| {
            matches!(
                s.kind,
                "class"
                    | "struct"
                    | "union"
                    | "interface"
                    | "trait"
                    | "enum"
                    | "module"
                    | "enum_member"
            )
        })
    }
    /// Push an existing node onto the scope stack (`nodeStack.push(id)`).
    fn push_row(&mut self, row: u32) {
        let rec = &self.nodes[row as usize];
        self.stack.push(Scope {
            row,
            kind: rec.kind,
            name: rec.name.clone(),
        });
    }

    fn push_ref(&mut self, from_idx: u32, name: &str, kind: &str, at: Node) {
        let line = self.line_of(at);
        let column = self.col_of(at);
        self.push_ref_at(from_idx, name, kind, line, column);
    }

    fn push_ref_at(&mut self, from_idx: u32, name: &str, kind: &str, line: u32, column: u32) {
        let reference_name = self.arena.put(name);
        self.tables.push_ref(&RefRow {
            from_idx,
            kind: edge_kind_index(kind).unwrap(),
            line,
            column,
            reference_name,
            candidates: NONE_STR,
            from_id_str: NONE_STR,
        });
        if kind == "imports" {
            if util::simple_name().is_match(name) {
                self.imported_names.insert(name.to_string());
            } else if let Some(c) = util::qualified_import().captures(name) {
                self.imported_names.insert(c[1].to_string());
            }
        }
    }

    // --- createNode (tree-sitter.ts) ----------------------------------------

    fn create_node(
        &mut self,
        kind: &'static str,
        name: &str,
        node: Node<'t>,
        extra: Extra,
    ) -> Option<u32> {
        if name.is_empty() {
            return None;
        }
        let start_line = self.line_of(node);
        let column = self.col_of(node);
        let id = self
            .node_id_allocator
            .generate(self.file_path, kind, name, start_line, column);
        let qualified = match extra.qualified_name {
            Some(q) => q,
            None => {
                let mut parts: Vec<&str> = self
                    .stack
                    .iter()
                    .filter(|s| s.kind != "file")
                    .map(|s| s.name.as_str())
                    .collect();
                parts.push(name);
                parts.join("::")
            }
        };
        let name_ref = self.arena.put(name);
        let qn_ref = self.arena.put(&qualified);
        let id_ref = self.arena.put(&id);
        let doc_ref = opt_str(&mut self.arena, extra.docstring.as_deref());
        let sig_ref = opt_str(&mut self.arena, extra.signature.as_deref());
        let ret_ref = opt_str(&mut self.arena, extra.return_type.as_deref());
        let mut flags = BoolFlags::default();
        if let Some(v) = extra.is_exported {
            flags.set(FLAG_IS_EXPORTED, v);
        }
        if let Some(v) = extra.is_static {
            flags.set(FLAG_IS_STATIC, v);
        }
        let row = self.tables.push_node(&NodeRow {
            kind: node_kind_index(kind).unwrap(),
            visibility: extra.visibility,
            flags,
            start_line,
            end_line: node.end_position().row as u32 + 1,
            start_column: column,
            end_column: self.end_col_of(node),
            name: name_ref,
            qualified_name: qn_ref,
            id: id_ref,
            docstring: doc_ref,
            signature: sig_ref,
            decorators: NONE_STR,
            type_parameters: NONE_STR,
            return_type: ret_ref,
            extra_json: NONE_STR,
        });
        self.nodes.push(Rec {
            id,
            kind,
            name: name.to_string(),
            qualified_name: qualified,
        });
        if node.kind() == "declProc" && matches!(kind, "method" | "function") {
            self.index_routine(row, kind, node);
        }

        let parent_row = self.top_row();
        let parent_kind = self.stack.last().map(|s| s.kind).unwrap_or("file");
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

        // captureValueRefScope: Pascal targets `constant` only.
        if kind == "constant"
            && util::utf16_len(name) >= 3
            && util::has_upper_or_underscore().is_match(name)
            && matches!(parent_kind, "file" | "class" | "module" | "struct" | "enum")
        {
            self.fs_values.insert(name.to_string(), row);
            *self.fs_value_counts.entry(name.to_string()).or_insert(0) += 1;
        }
        if matches!(kind, "function" | "method" | "constant" | "variable") {
            self.value_scopes.push(ValueScope {
                row,
                node,
                name: name.to_string(),
            });
        }
        Some(row)
    }

    // --- languages/pascal.ts hooks ------------------------------------------

    /// extractName: the `name` field's text, else the first identifier child.
    fn extract_name(&self, node: Node<'t>) -> String {
        if let Some(n) = node.child_by_field_name("name") {
            return self.text(n).to_string();
        }
        match named_children(node)
            .into_iter()
            .find(|c| c.kind() == "identifier")
        {
            Some(c) => self.text(c).to_string(),
            None => "<anonymous>".to_string(),
        }
    }

    fn docstring_of(&self, node: Node<'t>) -> Option<String> {
        preceding_docstring(node, self.src)
    }

    /// getSignature: the parameters and `: ReturnType`, read from the file as written.
    fn signature_of(&self, node: Node<'t>) -> Option<String> {
        let args = node.child_by_field_name("args");
        let ret = find_named(node, "typeref");
        if args.is_none() && ret.is_none() {
            return None;
        }
        let mut sig = String::new();
        if let Some(a) = args {
            sig.push_str(self.written.slice(a));
        }
        if let Some(r) = ret {
            sig.push_str(": ");
            sig.push_str(self.written.slice(r));
        }
        (!sig.is_empty()).then_some(sig)
    }

    /// getReturnType: the bare class name of the `typeref` child.
    fn return_type_of(&self, node: Node<'t>) -> Option<String> {
        let typeref = find_named(node, "typeref")?;
        let id = find_named(typeref, "identifier").unwrap_or(typeref);
        let name = js_trim(self.text(id));
        is_ascii_ident(name).then(|| name.to_string())
    }

    /// getVisibility: the first visibility keyword of the nearest `declSection` that has one.
    fn visibility_of(&self, node: Node<'t>) -> u8 {
        let mut current = node.parent();
        while let Some(c) = current {
            if c.kind() == "declSection" {
                for i in 0..c.child_count() {
                    match c.child(i).map(|n| n.kind()) {
                        Some("kPublic" | "kPublished") => return 1,
                        Some("kPrivate") => return 2,
                        Some("kProtected") => return 3,
                        _ => {}
                    }
                }
            }
            current = c.parent();
        }
        0
    }

    /// isStatic: a `kClass` child (`class function`).
    fn is_static_of(&self, node: Node<'t>) -> bool {
        (0..node.child_count()).any(|i| node.child(i).is_some_and(|c| c.kind() == "kClass"))
    }

    // --- dispatchNode (generic walk with the Pascal branches) ---------------

    fn visit_node(&mut self, node: Node<'t>) {
        stack_guard!();
        if self.visit_pascal_node(node) {
            return;
        }
        self.maybe_capture_fn_refs(node);
        match node.kind() {
            "declProc" => {
                if self.inside_class_like() {
                    self.extract_method(node);
                } else {
                    self.extract_function(node);
                }
                return;
            }
            "declClass" => {
                self.extract_class(node);
                return;
            }
            "declIntf" => {
                self.extract_interface(node);
                return;
            }
            "declEnum" => {
                self.extract_enum(node);
                return;
            }
            _ => {}
        }
        for c in named_children(node) {
            self.visit_node(c);
        }
    }

    fn extract_function(&mut self, node: Node<'t>) {
        let name = self.extract_name(node);
        if name == "<anonymous>" {
            return; // no body field: nothing to walk
        }
        let extra = Extra {
            docstring: self.docstring_of(node),
            signature: self.signature_of(node),
            visibility: self.visibility_of(node),
            is_exported: Some(false),
            is_static: Some(self.is_static_of(node)),
            return_type: self.return_type_of(node),
            qualified_name: None,
        };
        self.create_node("function", &name, node, extra);
    }

    fn extract_method(&mut self, node: Node<'t>) {
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: self.docstring_of(node),
            signature: self.signature_of(node),
            visibility: self.visibility_of(node),
            is_exported: None,
            is_static: Some(self.is_static_of(node)),
            return_type: self.return_type_of(node),
            qualified_name: None,
        };
        self.create_node("method", &name, node, extra);
    }

    fn extract_class(&mut self, node: Node<'t>) {
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: self.docstring_of(node),
            visibility: self.visibility_of(node),
            is_exported: Some(false),
            ..Extra::default()
        };
        let Some(row) = self.create_node("class", &name, node, extra) else {
            return;
        };
        self.push_row(row);
        let body = node.child_by_field_name("body").unwrap_or(node);
        for c in named_children(body) {
            self.visit_node(c);
        }
        self.stack.pop();
    }

    fn extract_interface(&mut self, node: Node<'t>) {
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: self.docstring_of(node),
            is_exported: Some(false),
            ..Extra::default()
        };
        let Some(row) = self.create_node("interface", &name, node, extra) else {
            return;
        };
        self.push_row(row);
        let body = node.child_by_field_name("body").unwrap_or(node);
        for c in named_children(body) {
            self.visit_node(c);
        }
        self.stack.pop();
    }

    fn extract_enum(&mut self, node: Node<'t>) {
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        let name = self.extract_name(node);
        let extra = Extra {
            docstring: self.docstring_of(node),
            visibility: self.visibility_of(node),
            is_exported: Some(false),
            ..Extra::default()
        };
        let Some(row) = self.create_node("enum", &name, node, extra) else {
            return;
        };
        self.push_row(row);
        for c in named_children(body) {
            self.visit_node(c);
        }
        self.stack.pop();
    }

    // --- visitPascalNode ----------------------------------------------------

    fn visit_pascal_node(&mut self, node: Node<'t>) -> bool {
        stack_guard!();
        match node.kind() {
            "unit" | "program" | "library" => {
                let name = find_named(node, "moduleName")
                    .map(|m| self.text(m))
                    .unwrap_or("");
                let module_name = if name.is_empty() {
                    file_stem(self.file_path)
                } else {
                    name.to_string()
                };
                self.create_node("module", &module_name, node, Extra::default());
                for c in named_children(node) {
                    self.visit_node(c);
                }
                true
            }
            "declType" => {
                self.extract_decl_type(node);
                true
            }
            "declUses" => {
                self.extract_uses(node);
                true
            }
            "declConsts" => {
                for c in named_children(node) {
                    if c.kind() == "declConst" {
                        self.extract_const(c);
                    }
                }
                true
            }
            "declConst" => {
                self.extract_const(node);
                true
            }
            "declTypes" | "declSection" | "interface" | "implementation" => {
                for c in named_children(node) {
                    self.visit_node(c);
                }
                true
            }
            "declVars" => {
                for c in named_children(node) {
                    if c.kind() == "declVar" {
                        if let Some(n) = c.child_by_field_name("name") {
                            let name = self.text(n).to_string();
                            self.create_node("variable", &name, c, Extra::default());
                        }
                    }
                }
                true
            }
            "defProc" => {
                self.extract_def_proc(node);
                true
            }
            "declProp" | "declField" => {
                if let Some(n) = node.child_by_field_name("name") {
                    let name = self.text(n).to_string();
                    let kind = if node.kind() == "declProp" {
                        "property"
                    } else {
                        "field"
                    };
                    let extra = Extra {
                        visibility: self.visibility_of(node),
                        ..Extra::default()
                    };
                    self.create_node(kind, &name, node, extra);
                }
                true
            }
            "exprCall" => {
                self.extract_call(node, false);
                true
            }
            "block" | "blockTr" | "initialization" | "finalization" => {
                let outside = self.pscopes.is_empty();
                if outside {
                    let mut locals = HashMap::new();
                    locals.insert("result".to_string(), None);
                    self.pscopes.push(PScope {
                        locals,
                        class_qn: None,
                        routine: None,
                        start_line: 0,
                    });
                }
                self.visit_block(node, node.kind() == "blockTr");
                if outside {
                    self.pscopes.pop();
                }
                true
            }
            _ => false,
        }
    }

    /// extractPascalDeclType: a class, interface, enum or type alias named by the `declType`.
    fn extract_decl_type(&mut self, node: Node<'t>) {
        let declared = node.child_by_field_name("name");
        let swallowed = self.swallowed_type_name(node);
        let Some(name_node) = swallowed.or(declared) else {
            return;
        };
        let name = self.text(name_node).to_string();
        // The type the grammar could not read keeps its name, as an alias, and the class it ran
        // into starts at its own name.
        if let (Some(_), Some(declared)) = (swallowed, declared) {
            let alias = self.text(declared).to_string();
            self.create_node("type_alias", &alias, declared, Extra::default());
        }
        let start_at = swallowed.map(|s| (self.line_of(s), self.col_of(s)));
        let decl_class = find_named(node, "declClass");
        // A class or record helper (`TFooHelper = class helper for TFoo`) is a type of its own, whose
        // methods are written like a class's.
        let decl_helper = find_named(node, "declHelper");
        let decl_intf = find_named(node, "declIntf");
        let type_child = find_named(node, "type");
        if let Some(dc) = decl_class.or(decl_helper) {
            let extra = Extra {
                signature: decl_helper.map(|h| self.helper_signature(h)),
                ..Extra::default()
            };
            let Some(row) = self.create_node("class", &name, node, extra) else {
                return;
            };
            if let Some((line, column)) = start_at {
                self.tables.set_node_start(row, line, column);
            }
            if decl_class.is_some() {
                // extractPascalInheritance: the first typeref extends, the rest implement.
                let typerefs: Vec<Node> = named_children(dc)
                    .into_iter()
                    .filter(|c| c.kind() == "typeref")
                    .collect();
                for (i, r) in typerefs.into_iter().enumerate() {
                    let ref_name = self.text(r).to_string();
                    self.push_ref(
                        row,
                        &ref_name,
                        if i == 0 { "extends" } else { "implements" },
                        r,
                    );
                }
            } else {
                self.extract_helper_types(dc, row);
            }
            self.push_row(row);
            for c in named_children(dc) {
                self.visit_node(c);
            }
            self.stack.pop();
        } else if let Some(di) = decl_intf {
            let Some(row) = self.create_node("interface", &name, node, Extra::default()) else {
                return;
            };
            if let Some((line, column)) = start_at {
                self.tables.set_node_start(row, line, column);
            }
            self.push_row(row);
            for c in named_children(di) {
                self.visit_node(c);
            }
            self.stack.pop();
        } else if let Some(tc) = type_child {
            if let Some(de) = find_named(tc, "declEnum") {
                let Some(row) = self.create_node("enum", &name, node, Extra::default()) else {
                    return;
                };
                self.push_row(row);
                for c in named_children(de) {
                    if c.kind() == "declEnumValue" {
                        if let Some(m) = c.child_by_field_name("name") {
                            let member = self.text(m).to_string();
                            self.create_node("enum_member", &member, c, Extra::default());
                        }
                    }
                }
                self.stack.pop();
            } else {
                self.create_node("type_alias", &name, node, Extra::default());
            }
        } else {
            self.create_node("type_alias", &name, node, Extra::default());
        }
    }

    /// extractPascalUses: an import node and an `imports` ref per unit name.
    fn extract_uses(&mut self, node: Node<'t>) {
        let import_text = js_trim(self.text(node)).to_string();
        for c in named_children(node) {
            if c.kind() != "moduleName" {
                continue;
            }
            let unit = self.text(c).to_string();
            let extra = Extra {
                signature: Some(import_text.clone()),
                ..Extra::default()
            };
            self.create_node("import", &unit, c, extra);
            if !self.stack.is_empty() {
                let from = self.top_row();
                self.push_ref(from, &unit, "imports", c);
            }
        }
    }

    fn extract_const(&mut self, node: Node<'t>) {
        let Some(name_node) = node.child_by_field_name("name") else {
            return;
        };
        let name = self.text(name_node).to_string();
        let sig = find_named(node, "defaultValue").map(|d| self.text(d).to_string());
        self.create_node(
            "constant",
            &name,
            node,
            Extra {
                signature: sig,
                ..Extra::default()
            },
        );
    }

    // --- implementation routines --------------------------------------------

    /// extractPascalDefProc: walk an implementation routine under the node its declaration made.
    /// Parameter types and modifiers identify overloads; names, grouping and defaults do not.
    fn routine_params(&self, header: Node<'t>) -> Vec<String> {
        let Some(args) = header.child_by_field_name("args") else {
            return Vec::new();
        };
        let mut params = Vec::new();
        for arg in named_children(args) {
            if arg.kind() != "declArg" {
                continue;
            }
            let parts = named_children(arg);
            let modifier = parts.iter().find(|c| matches!(c.kind(), "kConst" | "kVar" | "kOut")).map_or("", |c| c.kind());
            let ty = self.type_tokens(arg.child_by_field_name("type"));
            for _ in parts.iter().filter(|c| c.kind() == "identifier") {
                params.push(format!("{modifier}:{ty}"));
            }
        }
        params
    }

    /// The result type a function or an operator declares: `class operator Implicit(const A:
    /// TDocValue): RawUtf8` and its `: Boolean` overload differ by it alone. Empty for a procedure.
    fn routine_result(&self, header: Node<'t>) -> String {
        // A header the parse broke can hold its result as a bare `typeref`.
        self.type_tokens(named_children(header).into_iter().find(|c| matches!(c.kind(), "type" | "typeref")))
    }

    fn declares_overload(&self, header: Node<'t>) -> bool {
        named_children(header)
            .iter()
            .any(|c| c.kind() == "procAttribute" && named_children(*c).iter().any(|a| a.kind() == "kOverload"))
    }

    /// A type as its tokens, lowercased and joined without the spacing between them.
    fn type_tokens(&self, node: Option<Node<'t>>) -> String {
        let Some(node) = node else {
            return String::new();
        };
        if matches!(node.kind(), "comment" | "pp") {
            return String::new();
        }
        if node.child_count() == 0 {
            return self.text(node).to_lowercase();
        }
        let mut out = String::new();
        let mut cursor = node.walk();
        for c in node.children(&mut cursor) {
            out.push_str(&self.type_tokens(Some(c)));
        }
        out
    }

    /// A routine's name as declaration and implementation both write it, lowercased: generic
    /// parameters can carry constraints only in the declaration, so a generic is its arity
    /// (`tlist<1>.add`).
    fn routine_name(&self, node: Option<Node<'t>>) -> String {
        let Some(node) = node else {
            return String::new();
        };
        match node.kind() {
            "genericTpl" => {
                let arity: usize = node.child_by_field_name("args").map_or(0, |args| {
                    named_children(args)
                        .into_iter()
                        .filter(|a| a.kind() == "genericArg")
                        .map(|a| named_children(a).into_iter().filter(|c| c.kind() == "identifier").count())
                        .sum()
                });
                format!("{}<{arity}>", self.routine_name(node.child_by_field_name("entity")))
            }
            "genericDot" => format!(
                "{}.{}",
                self.routine_name(node.child_by_field_name("lhs")),
                self.routine_name(node.child_by_field_name("rhs"))
            ),
            _ => js_trim(self.text(node)).to_lowercase(),
        }
    }

    /// The class a `declType` declares when a type before it that the grammar cannot read ran into
    /// it: `TPercent = 0 .. 100;` (HeidiSQL's VirtualTrees) or `TBits = set of 0..255;` (mORMot)
    /// parses as one type declaration holding the next class, whose own `TArea =` is left as an
    /// error right before the class body. None for any other declaration.
    /// The types a helper names: the helper it descends from (`class helper(TBaseHelper) for
    /// TFoo`), which it extends, and the type it helps, after `for`, which it references (a helper
    /// is no subclass of it).
    fn extract_helper_types(&mut self, helper: Node<'t>, row: u32) {
        let mut cursor = helper.walk();
        let children: Vec<Node<'t>> = helper.children(&mut cursor).collect();
        let mut after_for = false;
        for child in children {
            if child.kind() == "kFor" {
                after_for = true;
            } else if child.kind() == "typeref" {
                let name = self.text(child).to_string();
                self.push_ref(row, &name, if after_for { "references" } else { "extends" }, child);
                if after_for {
                    return;
                }
            }
        }
    }

    /// A helper's head as written, spaces collapsed: `class helper for TFoo`, `record
    /// helper(TBase) for TFoo`.
    fn helper_signature(&self, helper: Node<'t>) -> String {
        let mut end = helper.start_byte();
        let mut after_for = false;
        let mut cursor = helper.walk();
        for child in helper.children(&mut cursor) {
            if child.kind() == "kFor" {
                after_for = true;
            } else if after_for && child.kind() == "typeref" {
                end = child.end_byte();
                break;
            }
        }
        self.src[helper.start_byte()..end]
            .split(is_js_space)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn swallowed_type_name(&self, decl_type: Node<'t>) -> Option<Node<'t>> {
        let parts = named_children(decl_type);
        let at = parts.iter().position(|c| matches!(c.kind(), "declClass" | "declHelper" | "declIntf"))?;
        let error = *parts.get(at.checked_sub(1)?)?;
        if error.kind() != "ERROR" {
            return None;
        }
        let eq = last_named(error).filter(|e| e.kind() == "kEq")?;
        // The last name before the `=`, wherever the broken type put it.
        fn walk<'t>(n: Node<'t>, eq_start: usize, name: &mut Option<Node<'t>>) {
            if n.start_byte() >= eq_start {
                return;
            }
            if n.kind() == "identifier" {
                *name = Some(n);
            } else {
                for c in named_children(n) {
                    walk(c, eq_start, name);
                }
            }
        }
        let mut name = None;
        walk(error, eq.start_byte(), &mut name);
        let found = name?;
        js_trim(self.src.get(found.end_byte()..eq.start_byte()).unwrap_or("x")).is_empty().then_some(found)
    }

    /// indexPascalRoutine: a declared routine under each name an implementation header may give
    /// it. Bare names belong to free routines, never to a namesake class method.
    fn index_routine(&mut self, row: u32, kind: &str, header: Node<'t>) {
        let mut parts = vec![self.routine_name(header.child_by_field_name("name"))];
        let mut parent = header.parent();
        while let Some(p) = parent {
            if p.kind() == "declType" {
                let name = self.swallowed_type_name(p).or_else(|| p.child_by_field_name("name"));
                parts.insert(0, self.routine_name(name));
            }
            parent = p.parent();
        }
        let params = self.routine_params(header);
        let implementation = header.parent().filter(|p| p.kind() == "defProc");
        let candidate = self.routine_candidates.len();
        self.routine_candidates.push(RoutineCandidate {
            row,
            signature: params.join(";"),
            params,
            result: self.routine_result(header),
            implemented: implementation.is_some(),
            overloaded: self.declares_overload(header),
            body: implementation.map(|i| i.start_byte()),
        });
        let keys = if kind == "method" { parts.len().saturating_sub(1) } else { 1 };
        for i in 0..keys {
            self.routine_index.entry(parts[i..].join(".")).or_default().push(candidate);
        }
    }

    /// Where an implementation's source runs, header to body end, as the nodes its first and last
    /// characters are in. None when the parse joined no body to the header. A parse error the
    /// routine above ran into (DelphiMVCFramework's `const [ref] Src` parameter) starts it at its
    /// own header, not the routine above's.
    fn implementation_range(&self, node: Node<'t>, header: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
        if !node.has_error() {
            return Some((node, node));
        }
        let mut body: Option<Node<'t>> = None;
        let column = node.start_position().column;
        for child in named_children(node) {
            if child.kind() == "defProc" && (body.is_some() || child.start_position().column <= column) {
                body?;
                break;
            }
            if body.is_none() && matches!(child.kind(), "block" | "asm") {
                body = Some(child);
            }
        }
        let body = body?;
        let end = match body.next_sibling() {
            Some(t) if t.kind() == ";" => t,
            _ => body,
        };
        // The header's own keyword, before its name: what comes before it there is the routine
        // above, which the error ran into.
        let mut cursor = header.walk();
        let parts: Vec<Node<'t>> = header.children(&mut cursor).collect();
        let name_at = header
            .child_by_field_name("name")
            .and_then(|name| parts.iter().position(|p| p.start_byte() == name.start_byte()));
        let mut at = match name_at {
            Some(i) if i >= 1 && ROUTINE_HEADER_KEYWORDS.contains(&parts[i - 1].kind()) => i - 1,
            _ => 0,
        };
        if at > 0 && ROUTINE_HEADER_KEYWORDS.contains(&parts[at].kind()) && parts[at - 1].kind() == "kClass" {
            at -= 1;
        }
        Some((parts.get(at).copied().unwrap_or(header), end))
    }

    /// locatePascalRoutine: keep the declaration's identity and metadata, but give it its
    /// implementation's source range. A second implementation of the routine, under `{$IFDEF}`,
    /// joins the first one's range when only directives and comments stand between them (mORMot's
    /// `{$ifdef CPUX64}` assembler beside its Pascal version); else the first stays its source.
    fn locate_routine(&mut self, row: u32, candidate: Option<usize>, node: Node<'t>, header: Node<'t>) {
        let Some((start, end)) = self.implementation_range(node, header) else {
            return;
        };
        let first = candidate.and_then(|c| self.routine_candidates[c].body);
        match first {
            Some(first) if first != node.start_byte() => {
                if !twin_implementations(first, node) {
                    return;
                }
            }
            _ => {
                let (line, column) = (self.line_of(start), self.col_of(start));
                self.tables.set_node_start(row, line, column);
            }
        }
        let (line, column) = (end.end_position().row as u32 + 1, self.end_col_of(end));
        self.tables.set_node_end(row, line, column);
        if let Some(c) = candidate {
            self.routine_candidates[c].body = Some(node.start_byte());
        }
    }

    /// The declaration an implementation header implements, of the routines of its name:
    ///  - the one with its parameter and result types. When `{$IFDEF}` branches declare it twice
    ///    alike (SynEdit's `AddKey`), the first not yet implemented; an implemented one for a
    ///    second body.
    ///  - for a header that leaves out its parameters, the routine that is not overloaded.
    ///  - else the one not yet implemented that its parameters fit best, with at least half their
    ///    types alike: gnugettext implements an overload declared with `Number: Longint` as
    ///    `Number: Integer`.
    fn declaration_of(&self, candidates: &[usize], header: Node<'t>) -> Option<usize> {
        if candidates.is_empty() {
            return None;
        }
        let all = &self.routine_candidates;
        let params = self.routine_params(header);
        let signature = params.join(";");
        let result = self.routine_result(header);
        let exact: Vec<usize> =
            candidates.iter().copied().filter(|&c| all[c].signature == signature && all[c].result == result).collect();
        if !exact.is_empty() {
            return exact.iter().copied().find(|&c| !all[c].implemented).or(Some(exact[0]));
        }
        if header.child_by_field_name("args").is_none() {
            // `procedure Run; overload;` is an overload of its own, with no parameters.
            if self.declares_overload(header) {
                return None;
            }
            let plain: Vec<usize> = if candidates.len() == 1 {
                candidates.to_vec()
            } else {
                candidates.iter().copied().filter(|&c| !all[c].overloaded).collect()
            };
            return plain
                .iter()
                .copied()
                .find(|&c| !all[c].implemented)
                .or_else(|| (plain.len() == 1 && !all[plain[0]].overloaded).then(|| plain[0]));
        }
        let open: Vec<usize> = candidates.iter().copied().filter(|&c| !all[c].implemented).collect();
        // An unmatched, non-overloaded declaration is unique even when the body qualifies a type
        // differently.
        if candidates.len() == 1 && open.len() == 1 && !all[open[0]].overloaded {
            return Some(open[0]);
        }
        let type_of = |param: &str| -> String {
            let ty = param.split_once(':').map_or(param, |(_, t)| t);
            type_synonym(ty).to_string()
        };
        let modifier_of = |param: &str| -> String { param.split_once(':').map_or("", |(m, _)| m).to_string() };
        let mut best = None;
        let mut best_score: i64 = -1;
        let mut tied = false;
        for &c in &open {
            let theirs = &all[c].params;
            if theirs.len() != params.len() {
                continue;
            }
            let mut types = 0usize;
            let mut modifiers = 0usize;
            for (mine, other) in params.iter().zip(theirs) {
                if type_of(mine) == type_of(other) {
                    types += 1;
                }
                if modifier_of(mine) == modifier_of(other) {
                    modifiers += 1;
                }
            }
            if types * 2 < params.len() {
                continue;
            }
            let score = (types * 4 + modifiers * 2 + usize::from(all[c].result == result)) as i64;
            if score > best_score {
                best = Some(c);
                best_score = score;
                tied = false;
            } else if score == best_score {
                tied = true;
            }
        }
        if tied { None } else { best }
    }

    /// extractPascalDefProc: match an implementation to its declaration without merging
    /// overloads, and walk its body as that routine's.
    fn extract_def_proc(&mut self, node: Node<'t>) {
        stack_guard!();
        let Some(decl_proc) = find_named(node, "declProc") else {
            return;
        };
        let Some(name_node) = decl_proc.child_by_field_name("name") else {
            return;
        };
        let full_name = js_trim(self.text(name_node)).to_string();
        let full_key = self.routine_name(Some(name_node));
        let last = full_key.rsplit('.').next().unwrap_or("");
        let short_key = match last.rfind('<') {
            Some(i) if last.ends_with('>') && last[i + 1..last.len() - 1].bytes().all(|b| b.is_ascii_digit()) && i + 2 < last.len() => {
                last[..i].to_string()
            }
            _ => last.to_string(),
        };
        let candidates = self.routine_index.get(&full_key).cloned().unwrap_or_default();
        let mut candidate = self.declaration_of(&candidates, decl_proc);
        let mut routine = candidate.map(|c| self.routine_candidates[c].row);

        // No existing node? This is an implementation-only free procedure/function (no interface
        // declaration, not a class method). An ambiguous declaration stays unmatched.
        if routine.is_none()
            && !full_key.contains('.')
            && (candidates.is_empty()
                || decl_proc.child_by_field_name("args").is_some()
                || candidates.iter().all(|&c| self.routine_candidates[c].implemented))
        {
            let extra = Extra {
                signature: self.signature_of(decl_proc),
                visibility: self.visibility_of(decl_proc),
                ..Extra::default()
            };
            if let Some(row) = self.create_node("function", &full_name, decl_proc, extra) {
                routine = Some(row);
                candidate = self
                    .routine_index
                    .get(&full_key)
                    .and_then(|cs| cs.iter().copied().find(|&c| self.routine_candidates[c].row == row));
            }
        }

        if let Some(row) = routine {
            self.locate_routine(row, candidate, node, decl_proc);
        }
        if let Some(c) = candidate {
            self.routine_candidates[c].implemented = true;
        }
        let routine_row = match routine.or_else(|| self.stack.last().map(|s| s.row)) {
            Some(r) => r,
            None => return,
        };

        let owner = full_name.contains('.').then(|| {
            let stripped = strip_angles(&full_name);
            let parts: Vec<&str> = stripped.split('.').collect();
            parts[..parts.len() - 1].join("::")
        });
        // What a routine nested in this one is qualified under: the routine's node, or its name as
        // written when the implementation matched none.
        let qualified_name = match routine.and_then(|r| self.nodes.get(r as usize)) {
            Some(r) => r.qualified_name.clone(),
            None => strip_angles(&full_name).split('.').collect::<Vec<_>>().join("::"),
        };
        self.walk_routine(node, routine_row, owner, short_key, qualified_name);
    }

    /// walkPascalRoutine: a routine's declarations and body, with the routine as their caller.
    fn walk_routine(
        &mut self,
        node: Node<'t>,
        routine_row: u32,
        class_qn: Option<String>,
        routine: String,
        qualified_name: String,
    ) {
        stack_guard!();
        let locals = self.routine_locals(node, true);
        self.pscopes.push(PScope {
            locals,
            class_qn: class_qn.clone(),
            routine: Some(routine),
            start_line: node.start_position().row as u32 + 1,
        });
        self.push_row(routine_row);
        let mut block = None;
        let mut misplaced = Vec::new();
        let broken = node.has_error();
        let col = node.start_position().column;
        // In order: a section's names join the locals a nested routine after it sees.
        for c in named_children(node) {
            match c.kind() {
                "declVars" | "declConsts" => {
                    for d in named_children(c) {
                        let (ty, names) = self.local_decl(d);
                        let locals = &mut self.pscopes.last_mut().unwrap().locals;
                        for n in names {
                            locals.insert(n, ty.clone());
                        }
                    }
                }
                // A nested routine comes before the body. Where the tree has errors, its parse
                // can swallow the unit's routines after it, which start their lines where it does.
                "defProc" => {
                    if block.is_some() || (broken && c.start_position().column <= col) {
                        misplaced.push(c);
                    } else {
                        self.extract_nested_routine(c, class_qn.clone(), &qualified_name);
                    }
                }
                // The first: `{$IFDEF}`s around two bodies leave a second.
                "block" if block.is_none() => block = Some(c),
                _ => {}
            }
        }
        if let Some(b) = block {
            self.visit_block(b, false);
        }
        self.stack.pop();
        self.pscopes.pop();
        for c in misplaced {
            self.extract_def_proc(c);
        }
    }

    /// extractPascalNestedRoutine: a routine nested in another, qualified under it.
    fn extract_nested_routine(
        &mut self,
        node: Node<'t>,
        class_qn: Option<String>,
        outer_qualified_name: &str,
    ) {
        let Some(decl_proc) = find_named(node, "declProc") else {
            return;
        };
        let Some(name_node) = decl_proc.child_by_field_name("name") else {
            return;
        };
        if name_node.kind() != "identifier" {
            return;
        }
        let name = self.text(name_node).to_string();
        let qualified_name = format!("{outer_qualified_name}::{name}");
        let extra = Extra {
            signature: self.signature_of(decl_proc),
            qualified_name: Some(qualified_name.clone()),
            ..Extra::default()
        };
        let Some(row) = self.create_node("function", &name, node, extra) else {
            return;
        };
        self.walk_routine(node, row, class_qn, name.to_lowercase(), qualified_name);
    }

    /// pascalRoutineLocals: the names a routine (or an anonymous method) declares before its body.
    fn routine_locals(
        &self,
        routine: Node<'t>,
        header_only: bool,
    ) -> HashMap<String, Option<String>> {
        let mut names = HashMap::new();
        let header = if routine.kind() == "lambda" {
            Some(routine)
        } else {
            find_named(routine, "declProc")
        };
        names.insert(
            "result".to_string(),
            self.type_name(header.and_then(|h| find_named(h, "typeref"))),
        );
        if let Some(args) = header.and_then(|h| find_named(h, "declArgs")) {
            for arg in named_children(args) {
                if arg.kind() == "declArg" {
                    let (ty, ids) = self.local_decl(arg);
                    for n in ids {
                        names.insert(n, ty.clone());
                    }
                }
            }
        }
        if header_only {
            return names;
        }
        for c in named_children(routine) {
            if matches!(c.kind(), "declVars" | "declConsts") {
                for d in named_children(c) {
                    let (ty, ids) = self.local_decl(d);
                    for n in ids {
                        names.insert(n, ty.clone());
                    }
                }
            }
        }
        names
    }

    /// declarePascalLocal: the type a declaration gives and the lowercased names it declares.
    fn local_decl(&self, decl: Node<'t>) -> (Option<String>, Vec<String>) {
        let children = named_children(decl);
        let ty = self.local_type_name(
            children
                .iter()
                .copied()
                .find(|c| matches!(c.kind(), "type" | "typeref")),
        );
        let names = children
            .iter()
            .filter(|c| c.kind() == "identifier")
            .map(|c| self.text(*c).to_lowercase())
            .collect();
        (ty, names)
    }

    /// A local's declared type, or `procedure` when the type is a routine written out.
    fn local_type_name(&self, ty: Option<Node<'t>>) -> Option<String> {
        let ty = ty?;
        // `Written: function: Integer of object` — the result type is not the local's type.
        if ty.kind() == "type" && ty.named_child(0).is_some_and(|c| c.kind() == "declProcRef") {
            return Some(PASCAL_ROUTINE_TYPE.to_string());
        }
        if let Some(named) = self.type_name(Some(ty)) {
            return Some(named);
        }
        let text = self.text(ty);
        let head = text.split_whitespace().next().unwrap_or("");
        matches!(
            head.to_ascii_lowercase().as_str(),
            "procedure" | "function" | "reference"
        )
        .then(|| PASCAL_ROUTINE_TYPE.to_string())
    }

    /// declarePascalInline: a name the body declares where it stands joins the routine's locals.
    fn declare_inline(&mut self, node: Node<'t>) {
        if self.pscopes.is_empty() {
            return;
        }
        let (id, ty): (Option<Node>, Option<String>) = match node.kind() {
            "varAssignDef" | "varDef" => {
                let children = named_children(node);
                let mut ty = self.local_type_name(
                    children
                        .iter()
                        .copied()
                        .find(|c| matches!(c.kind(), "typeref" | "type")),
                );
                let value = node
                    .parent()
                    .filter(|p| p.kind() == "assignment")
                    .and_then(last_named);
                if ty.is_none() {
                    if let Some(v) = value.filter(|v| v.kind() == "exprDot") {
                        let cls = v.named_child(0);
                        let ctor = last_named(v);
                        if let (Some(cls), Some(ctor)) = (cls, ctor) {
                            if cls.kind() == "identifier"
                                && ctor.kind() == "identifier"
                                && self.text(ctor).eq_ignore_ascii_case("create")
                            {
                                ty = Some(self.text(cls).to_string());
                            }
                        }
                    }
                }
                (children.into_iter().find(|c| c.kind() == "identifier"), ty)
            }
            "foreach" => (node.child_by_field_name("iterator"), None),
            "for" => (
                find_named(node, "assignment").and_then(|a| a.named_child(0)),
                None,
            ),
            "exceptionHandler" => (
                node.child_by_field_name("variable"),
                self.type_name(find_named(node, "typeref")),
            ),
            _ => return,
        };
        let Some(id) = id.filter(|i| i.kind() == "identifier") else {
            return;
        };
        let name = self.text(id).to_lowercase();
        let locals = &mut self.pscopes.last_mut().unwrap().locals;
        if ty.is_some() || !locals.contains_key(&name) {
            locals.insert(name, ty);
        }
    }

    /// pascalTypeName: the class or record name a declared type stands for.
    fn type_name(&self, ty: Option<Node<'t>>) -> Option<String> {
        let ty = ty?;
        let r = if ty.kind() == "type" {
            ty.named_child(0)?
        } else {
            ty
        };
        if r.kind() != "typeref" {
            return None;
        }
        let mut r = r.named_child(0)?;
        if r.kind() == "typerefDot" {
            r = last_named(r)?;
        } else if r.kind() == "typerefTpl" {
            r = r.named_child(0)?;
        }
        (r.kind() == "identifier").then(|| self.text(r).to_string())
    }

    // --- calls ----------------------------------------------------------------

    fn identifiers_joined(&self, node: Node<'t>) -> String {
        named_children(node)
            .into_iter()
            .filter(|c| c.kind() == "identifier")
            .map(|c| self.text(c))
            .collect::<Vec<_>>()
            .join(".")
    }

    /// extractPascalCall.
    /// @param node: the call; @param receiver_link: whether it is the receiver of another call.
    fn extract_call(&mut self, node: Node<'t>, receiver_link: bool) {
        stack_guard!();
        let Some(caller) = self.stack.last().map(|s| s.row) else {
            return;
        };
        let Some(first) = node.named_child(0) else {
            return;
        };
        let mut callee = String::new();
        if first.kind() == "exprDot" {
            let children = named_children(first);
            let inner_call = children.iter().copied().find(|c| c.kind() == "exprCall");
            let outer_id = children
                .iter()
                .copied().rfind(|c| c.kind() == "identifier");
            let method = outer_id.map(|o| self.text(o)).unwrap_or("");
            if let (Some(ic), true) = (inner_call, !method.is_empty() && is_word(method)) {
                let inner_callee = match ic.named_child(0) {
                    Some(f) if f.kind() == "exprDot" => self.identifiers_joined(f),
                    Some(f) if f.kind() == "identifier" => self.text(f).to_string(),
                    _ => String::new(),
                };
                // A class-factory chain keeps the `TFoo().Method` spelling. Any other
                // chain is typed link by link, never left as the outer method's bare name.
                if !inner_callee.is_empty() && is_type_like(&inner_callee) {
                    callee = format!("{inner_callee}().{method}");
                } else {
                    self.push_chain_call(first, "args", node);
                }
            } else if first.named_child(0).is_some_and(|c| c.kind() == "exprDot") {
                // `FPanel.Series.Clear(1)`, `TLog.Create.Write('x')`.
                self.push_chain_call(first, "args", node);
            } else {
                callee = self.identifiers_joined(first);
            }
        } else if first.kind() == "identifier" {
            callee = self.text(first).to_string();
        } else if first.kind() == "inherited" {
            // `inherited Run(N)`: the ancestor's `Run` (see push_inherited_call).
            self.push_inherited_call(first);
        }
        let vague = receiver_link && first.kind() == "exprDot" && !callee.contains('.');
        let with_member = self.with_depth > 0
            && first.kind() == "identifier"
            && is_system_name(&callee.to_lowercase());
        if !callee.is_empty() && !vague && !with_member {
            self.push_ref(caller, &callee, "calls", node);
        }
        if first.kind() == "exprDot" {
            self.receiver_calls(first.named_child(0), true);
        } else if first.kind() != "identifier" && first.kind() != "inherited" {
            self.receiver_calls(Some(first), true);
        }
        if let Some(args) = find_named(node, "exprArgs") {
            self.visit_block(args, false);
        }
    }

    /// extractPascalReceiverCalls: the calls inside a call's or member access's receiver.
    fn receiver_calls(&mut self, node: Option<Node<'t>>, names: bool) {
        stack_guard!();
        let Some(node) = node else { return };
        match node.kind() {
            "identifier" => {
                if names {
                    self.parenless_name(node, None);
                }
            }
            "exprCall" => self.receiver_call(node, true),
            "exprDot" => {
                if names {
                    self.parenless_name(node, None);
                }
                self.receiver_calls(node.named_child(0), names);
            }
            "exprTpl" => self.receiver_calls(node.named_child(0), false),
            // `inherited GetList.Count`, `inherited Items[I]`: the ancestor's.
            "inherited" => self.push_inherited_call(node),
            "exprSubscript" => {
                self.receiver_calls(node.named_child(0), names);
                if let Some(index) = find_named(node, "exprArgs") {
                    self.visit_block(index, false);
                }
            }
            _ => self.visit_block(node, false),
        }
    }

    /// extractPascalReceiverCall: a receiver call, its arguments' routine values included.
    fn receiver_call(&mut self, call: Node<'t>, receiver_link: bool) {
        self.extract_call(call, receiver_link);
        if let Some(args) = find_named(call, "exprArgs") {
            self.maybe_capture_fn_refs(args);
        }
    }

    /// extractPascalParenlessCall: a statement-level `Obj.Method;`.
    /// @param node: the statement.
    fn parenless_call(&mut self, node: Node<'t>) {
        stack_guard!();
        let Some(caller) = self.stack.last().map(|s| s.row) else {
            return;
        };
        let receiver = node.named_child(0);
        let outer_id = named_children(node)
            .into_iter().rfind(|c| c.kind() == "identifier");
        let method = outer_id.map(|o| self.text(o)).unwrap_or("");
        if method.is_empty() {
            return;
        }
        let callee;
        match receiver.filter(|r| matches!(r.kind(), "exprDot" | "exprCall")) {
            Some(r) if is_word(method) => {
                let inner_node = if r.kind() == "exprCall" {
                    r.named_child(0)
                } else {
                    Some(r)
                };
                let inner = match inner_node {
                    None => String::new(),
                    Some(n) if n.kind() == "identifier" => self.text(n).to_string(),
                    Some(n) => self.identifiers_joined(n),
                };
                if !inner.is_empty() && is_type_like(&inner) {
                    callee = format!("{inner}().{method}");
                    if r.kind() == "exprCall" {
                        self.receiver_call(r, false);
                    } else {
                        self.parenless_call(r);
                    }
                } else {
                    // `FPanel.Series.BeginUpdate;` is the method of what each link is
                    // declared to be, never a namesake of its last name.
                    self.push_chain_call(node, "call", node);
                    self.receiver_calls(receiver, true);
                    callee = String::new();
                }
            }
            _ => {
                callee = self.identifiers_joined(node);
                self.receiver_calls(receiver, true);
            }
        }
        if !callee.is_empty() {
            self.push_ref(caller, &callee, "calls", node);
        }
    }

    /// pushPascalInheritedCall: a Pascal `inherited` call, which runs a method of an ancestor of
    /// the routine's class: `inherited Run(N)`, `inherited Run`, `Result := inherited Value`, or a
    /// bare `inherited;`, which runs the routine's own name with the parameters it was given.
    /// Recorded as `{inherited@Class}.Name`, a bare one as `{inherited/N@Class}.Name` with the
    /// routine's parameter count (see the resolver's pascal_scope), which links the method of the
    /// nearest ancestor that declares the name, never the class's own. Nothing is recorded outside
    /// a method, nor for a name the statement assigns to (`inherited Items[I] := X`, a property's).
    fn push_inherited_call(&mut self, inherited: Node<'t>) {
        let Some(caller) = self.stack.last().map(|s| s.row) else {
            return;
        };
        let line = self.line_of(inherited);
        let Some(scope) = self.scope_at(line) else {
            return;
        };
        let Some(class_qn) = scope.class_qn.clone() else {
            return;
        };
        let target = match inherited.parent() {
            Some(p) if p.kind() == "exprSubscript" => p,
            _ => inherited,
        };
        if let Some(p) = target.parent() {
            if p.kind() == "assignment" && p.named_child(0).is_some_and(|c| c.id() == target.id()) {
                return;
            }
        }
        let (name, arity) = match find_named(inherited, "identifier") {
            Some(id) => (self.text(id).to_string(), String::new()),
            None => {
                let Some((name, arity)) = self.routine_around(inherited, scope.routine.as_deref()) else {
                    return;
                };
                (name, arity.map_or(String::new(), |a| format!("/{a}")))
            }
        };
        let reference = format!("{{inherited{arity}@{class_qn}}}.{name}");
        self.push_ref(caller, &reference, "calls", inherited);
    }

    /// pascalRoutineAround: the routine a node is written in, for a bare `inherited`: its name as
    /// its header writes it (`TFoo.Bar<T>` → `Bar`) and its parameter count. Where the tree's
    /// routine isn't the one the scope names (`routine`, lowercased; a broken tree's text decides),
    /// that name and no count. None in an anonymous method, or outside a routine.
    fn routine_around(&self, node: Node<'t>, routine: Option<&str>) -> Option<(String, Option<usize>)> {
        let routine = routine?;
        let mut p = node.parent();
        while let Some(n) = p {
            if n.kind() == "lambda" {
                return None;
            }
            if n.kind() == "defProc" {
                let header = find_named(n, "declProc");
                let mut name = header.and_then(|h| h.child_by_field_name("name"));
                while let Some(nm) = name.filter(|x| matches!(x.kind(), "genericDot" | "genericTpl")) {
                    name = nm.child_by_field_name(if nm.kind() == "genericDot" { "rhs" } else { "entity" });
                }
                let written = match name {
                    Some(id) if id.kind() == "identifier" => self.text(id),
                    _ => "",
                };
                if written.to_lowercase() != routine {
                    break;
                }
                return Some((written.to_string(), header.map(|h| self.routine_params(h).len())));
            }
            p = n.parent();
        }
        Some((routine.to_string(), None))
    }

    /// visitPascalBlock: a block or statement tree's calls; with `declarations`, its
    /// declarations are visited as declarations.
    fn visit_block(&mut self, node: Node<'t>, declarations: bool) {
        stack_guard!();
        for child in named_children(node) {
            let kind = child.kind();
            if declarations
                && (kind.starts_with("decl")
                    || matches!(kind, "defProc" | "interface" | "implementation"))
            {
                self.visit_node(child);
                continue;
            }
            self.maybe_capture_fn_refs(child);
            self.declare_inline(child);
            self.learn_variable(child);
            match kind {
                "exprCall" => {
                    self.extract_call(child, false);
                    if let Some(args) = find_named(child, "exprArgs") {
                        self.maybe_capture_fn_refs(args);
                    }
                }
                "exprDot" => {
                    if node.kind() == "statement" {
                        if !self.is_header_name(child) {
                            self.parenless_call(child);
                        }
                    } else {
                        let receiver = child.named_child(0);
                        match receiver {
                            Some(r) if r.kind() == "exprCall" => self.receiver_call(r, false),
                            _ => self.receiver_calls(receiver, true),
                        }
                        self.parenless_name(child, Some(node));
                    }
                }
                "identifier" => self.parenless_name(child, Some(node)),
                // `inherited;`, `inherited Run;`, `Result := inherited Value`.
                "inherited" => self.push_inherited_call(child),
                "with" => {
                    self.with_depth += 1;
                    self.visit_block(child, declarations);
                    self.with_depth -= 1;
                }
                "lambda" => {
                    let (class_qn, start_line) = match self.pscopes.last() {
                        Some(o) => (o.class_qn.clone(), o.start_line),
                        None => (None, 0),
                    };
                    let locals = self.routine_locals(child, false);
                    self.pscopes.push(PScope {
                        locals,
                        class_qn,
                        routine: None,
                        start_line,
                    });
                    self.visit_block(child, declarations);
                    self.pscopes.pop();
                }
                _ => self.visit_block(child, declarations && kind != "block"),
            }
        }
    }

    /// The outer method of a call through a chain of members and functions.
    /// `{args}` is written with its arguments; `{call}` is a statement.
    fn push_chain_call(&mut self, callee: Node<'t>, mode: &str, at: Node<'t>) {
        if self.is_header_name(callee) {
            return;
        }
        let Some(caller) = self.stack.last().map(|s| s.row) else {
            return;
        };
        let Some(scope) = self.scope_at(at.start_position().row as u32 + 1) else {
            return;
        };
        let Some(mut links) = self.chain_links(callee) else {
            return;
        };
        let local = self.local_type(&links[0].to_lowercase(), scope.text);
        if self.with_depth > 0 && local.is_none() && !links[0].eq_ignore_ascii_case("self") {
            return;
        }
        if let Some(ty) = local {
            if ty.is_none() || ty.as_deref() == Some(PASCAL_ROUTINE_TYPE) {
                return;
            }
            links[0] = format!(":{}", ty.unwrap());
        }
        let class = match scope.class_qn.as_deref() {
            Some(c) if !c.is_empty() => format!("@{c}"),
            _ => String::new(),
        };
        let ref_name = format!("{{{mode}{class}}}.{}", links.join("."));
        self.push_ref_at(
            caller,
            &ref_name,
            "references",
            self.line_of(at),
            self.col_of(at),
        );
    }

    /// Names of a chain, head first. Calls' arguments and `^` are left out.
    /// None when a link is an index, a cast, or anything other than a name.
    fn chain_links(&self, node: Node<'t>) -> Option<Vec<String>> {
        let mut links = Vec::new();
        let mut n = Some(node);
        while let Some(cur) = n {
            let kind = cur.kind();
            let hat = kind == "exprUnary" && last_named(cur).is_some_and(|c| c.kind() == "kHat");
            if kind != "exprDot" && kind != "exprCall" && !hat {
                break;
            }
            if kind == "exprDot" {
                let last = last_named(cur).filter(|l| l.kind() == "identifier")?;
                links.push(self.text(last).to_string());
            }
            n = cur.named_child(0);
        }
        let head = n.filter(|h| h.kind() == "identifier")?;
        links.push(self.text(head).to_string());
        links.reverse();
        Some(links)
    }

    /// An assignment's target: a name the resolver looks up, a local's declared
    /// type, or the mode itself when the local's type is a routine written out.
    fn assignment_target(
        &self,
        target: Option<Node<'t>>,
        text: Option<usize>,
    ) -> Option<AssignTarget> {
        let target = target?;
        let mut links = if target.kind() == "identifier" {
            vec![self.text(target).to_string()]
        } else if target.kind() == "exprDot" {
            self.identifier_path(target)?
        } else {
            return None;
        };
        let local = self.local_type(&links[0].to_lowercase(), text);
        if let Some(ty) = local {
            if links.len() == 1 && (ty.is_none() || ty.as_deref() == Some(PASCAL_ROUTINE_TYPE)) {
                return Some(AssignTarget::Mode(if ty.is_some() {
                    "ref"
                } else {
                    "read"
                }));
            }
            if ty.is_none() || ty.as_deref() == Some(PASCAL_ROUTINE_TYPE) {
                return None;
            }
            links[0] = format!(":{}", ty.unwrap());
        }
        Some(AssignTarget::Name(links.join(".")))
    }

    // --- paren-less names (#2514) ---------------------------------------------

    /// extractPascalParenlessName.
    fn parenless_name(&mut self, name: Node<'t>, parent: Option<Node<'t>>) {
        let Some(scope) = self.scope_at(name.start_position().row as u32 + 1) else {
            return;
        };
        if self.is_header_name(name) {
            return;
        }
        let Some(caller) = self.stack.last().map(|s| s.row) else {
            return;
        };
        if name.kind() == "identifier" {
            let lower = self.text(name).to_lowercase();
            if is_not_routine(&lower) || self.local_type(&lower, scope.text).is_some() {
                return;
            }
            if self.is_data_name(scope.class_qn.as_deref(), &lower) {
                return;
            }
        }
        let mut mode = match parent {
            Some(p) => match self.name_mode(name, p) {
                Some(m) => m,
                None => return,
            },
            None => "recv",
        };
        if self.with_depth > 0 && (mode != "ref" || name.kind() != "identifier") {
            return;
        }
        // The target's declared type says whether a method given to it is a
        // method pointer. The mode its name gives stands where the declaration
        // doesn't say.
        let mut target = String::new();
        if parent.is_some_and(|p| p.kind() == "assignment") && self.with_depth == 0 {
            match self.assignment_target(parent.and_then(|p| p.named_child(0)), scope.text) {
                Some(AssignTarget::Mode(m)) => mode = m,
                Some(AssignTarget::Name(t)) => target = format!("={t}"),
                None => {}
            }
        }
        let mut path: Vec<String> = if name.kind() == "identifier" {
            vec![self.text(name).to_string()]
        } else {
            match self.identifier_path(name) {
                Some(p) => p,
                None => return,
            }
        };
        let lower = path[0].to_lowercase();
        let local = self.local_type(&lower, scope.text);
        let read = mode != "call" && mode != "ref";
        if read && is_data_name_shape(path.last().unwrap()) {
            return;
        }
        if path.len() == 1 {
            if is_not_routine(&lower) || local.is_some() {
                return;
            }
            if read && is_lower_word(&path[0]) {
                return;
            }
            if self.is_data_name(scope.class_qn.as_deref(), &lower) {
                return;
            }
        } else if let Some(local) = local {
            match local {
                Some(t)
                    if mode != "recv"
                        && t != PASCAL_ROUTINE_TYPE
                        && !(t.len() >= 2
                            && t.as_bytes()[0] == b'P'
                            && t.as_bytes()[1].is_ascii_uppercase()) =>
                {
                    path[0] = format!(":{t}");
                }
                _ => return,
            }
        } else if lower != "self" && is_not_routine(&lower) {
            return;
        }
        let at = match scope.class_qn.as_deref() {
            Some(c) if !c.is_empty() => format!("@{c}"),
            _ => String::new(),
        };
        let ref_name = format!("{{{mode}{target}{at}}}.{}", path.join("."));
        let line = self.line_of(name);
        let column = self.col_of(name);
        if path.len() == 1 && mode != "call" {
            let key = scope.class_qn.unwrap_or_default();
            self.reads.push((
                PendingRef {
                    from: caller,
                    name: ref_name,
                    line,
                    column,
                },
                key,
                lower,
            ));
        } else {
            self.push_ref_at(caller, &ref_name, "references", line, column);
        }
    }

    /// learnPascalVariable: a bare name assigned to, or passed to `Inc`/`Dec`, is data.
    fn learn_variable(&mut self, node: Node<'t>) {
        if self.with_depth > 0 {
            return;
        }
        let target = match node.kind() {
            "assignment" => node.named_child(0),
            "exprCall" => match node.named_child(0) {
                Some(callee)
                    if callee.kind() == "identifier"
                        && (self.text(callee).eq_ignore_ascii_case("inc")
                            || self.text(callee).eq_ignore_ascii_case("dec")) =>
                {
                    find_named(node, "exprArgs").and_then(|a| a.named_child(0))
                }
                _ => None,
            },
            _ => None,
        };
        let Some(target) = target.filter(|t| t.kind() == "identifier") else {
            return;
        };
        let Some(scope) = self.scope_at(target.start_position().row as u32 + 1) else {
            return;
        };
        let name = self.text(target).to_lowercase();
        if scope.routine.as_deref() == Some(name.as_str())
            || self.local_type(&name, scope.text).is_some()
        {
            return;
        }
        self.assigned
            .entry(scope.class_qn.unwrap_or_default())
            .or_default()
            .insert(name);
    }

    /// flushPascalReads: the bare names read, less those the file shows are variables.
    fn flush_pascal_reads(&mut self) {
        for (r, scope, name) in std::mem::take(&mut self.reads) {
            if !self.assigned.get(&scope).is_some_and(|s| s.contains(&name)) {
                self.push_ref_at(r.from, &r.name, "references", r.line, r.column);
            }
        }
    }

    /// isPascalHeaderName: the name a routine's header declares, in a broken tree.
    fn is_header_name(&self, node: Node<'t>) -> bool {
        if !self.has_error {
            return false;
        }
        let row = node.start_position().row;
        let start = self.line_starts.get(row).copied().unwrap_or(0);
        let prefix = self.src.get(start..node.start_byte()).unwrap_or("");
        let t = js_trim_start(prefix);
        let core = js_trim_end(t);
        if core.len() == t.len() {
            return false;
        }
        if core.len() > 5
            && core.is_char_boundary(5)
            && core[..5].eq_ignore_ascii_case("class")
            && core[5..].starts_with(is_js_space)
        {
            let kw = js_trim_start(&core[5..]);
            if is_routine_keyword(kw) {
                return true;
            }
        }
        is_routine_keyword(core)
    }

    /// pascalLocalType: the declared type of a name the enclosing routines declare.
    fn local_type(&self, lower: &str, text: Option<usize>) -> Option<Option<String>> {
        for s in self.pscopes.iter().rev() {
            if let Some(t) = s.locals.get(lower) {
                return Some(t.clone());
            }
        }
        let routines = self.text_routines.as_ref()?;
        text.and_then(|i| routines[i].locals.get(lower).cloned())
    }

    /// pascalScopeAt: the class and routine a name at `line` belongs to.
    fn scope_at(&mut self, line: u32) -> Option<ScopeView> {
        let scope = self.pscopes.last()?;
        let own = ScopeView {
            class_qn: scope.class_qn.clone(),
            routine: scope.routine.clone(),
            text: None,
        };
        if !self.has_error {
            return Some(own);
        }
        let start_line = scope.start_line;
        if self.text_routines.is_none() {
            self.text_routines = Some(read_text_routines(self.src));
        }
        let routines = self.text_routines.as_ref().unwrap();
        let hit = routines.partition_point(|r| r.line <= line);
        if hit == 0 {
            return Some(own);
        }
        let t = &routines[hit - 1];
        if t.line <= start_line || (start_line > 0 && t.routine.is_none()) {
            return Some(own);
        }
        Some(ScopeView {
            class_qn: t.class_qn.clone(),
            routine: t.routine.clone(),
            text: Some(hit - 1),
        })
    }

    /// pascalNameMode: how a name in `parent` may run a parameterless routine.
    /// @param name: the name; @param parent: the node it stands in.
    fn name_mode(&self, name: Node<'t>, parent: Node<'t>) -> Option<&'static str> {
        let is = |field: &str| same(parent.child_by_field_name(field), name);
        match parent.kind() {
            "statement" => {
                (parent.named_child_count() == 1 && name.kind() == "identifier").then_some("call")
            }
            "exprSubscript" => same(parent.named_child(0), name).then_some("recv"),
            "assignment" => {
                let target = parent.named_child(0)?;
                if target.id() == name.id() {
                    return None;
                }
                let last = if target.kind() == "exprDot" {
                    named_children(target)
                        .into_iter().rfind(|c| c.kind() == "identifier")
                } else {
                    Some(target)
                };
                Some(if last.is_some_and(|l| is_event_name(self.text(l))) {
                    "ref"
                } else {
                    "read"
                })
            }
            "exprArgs" => parent
                .parent()
                .is_some_and(|g| matches!(g.kind(), "exprCall" | "exprSubscript" | "inherited"))
                .then_some("read"),
            "exprBinary" => {
                let op = named_children(parent)
                    .into_iter()
                    .find(|c| c.id() != name.id() && is_keyword_kind(c.kind()));
                if op.is_some_and(|o| matches!(o.kind(), "kIs" | "kAs"))
                    && !same(parent.named_child(0), name)
                {
                    None
                } else {
                    Some("read")
                }
            }
            // `@Obj.Method` is a method pointer. `@Handler` stays the function-value path.
            "exprUnary" => {
                if parent.child(0).map(|c| c.kind()) == Some("kAt") {
                    (name.kind() == "exprDot").then_some("ref")
                } else {
                    Some("read")
                }
            }
            "if" | "ifElse" | "while" | "repeat" => is("condition").then_some("read"),
            "case" | "exprParens" => Some("read"),
            "foreach" => is("iterable").then_some("read"),
            "for" => is("end").then_some("read"),
            _ => None,
        }
    }

    /// pascalIdentifierPath: the identifiers of a plain dotted name.
    fn identifier_path(&self, dot: Node<'t>) -> Option<Vec<String>> {
        let mut links: Vec<String> = Vec::new();
        let mut n = Some(dot);
        while let Some(d) = n.filter(|d| d.kind() == "exprDot") {
            let last = last_named(d).filter(|l| l.kind() == "identifier")?;
            links.push(self.text(last).to_string());
            n = d.named_child(0);
        }
        let head = n.filter(|h| h.kind() == "identifier")?;
        links.push(self.text(head).to_string());
        links.reverse();
        Some(links)
    }

    /// pascalDataNames: whether `lower` is data for a routine of class `class_qn`.
    fn is_data_name(&mut self, class_qn: Option<&str>, lower: &str) -> bool {
        let key = class_qn.unwrap_or("").to_string();
        if !self.data_name_sets.contains_key(&key) {
            let prefix = class_qn
                .filter(|c| !c.is_empty())
                .map(|c| format!("{}::", c.to_lowercase()));
            let mut names = HashSet::new();
            for n in &self.nodes {
                if n.kind == "enum_member" {
                    names.insert(n.name.to_lowercase());
                    continue;
                }
                if !matches!(n.kind, "field" | "property" | "constant" | "variable") {
                    continue;
                }
                let qn = strip_angles(&n.qualified_name).to_lowercase();
                let own = prefix
                    .as_ref()
                    .is_some_and(|p| qn.starts_with(p.as_str()) && !qn[p.len()..].contains("::"));
                if own || !qn.contains("::") {
                    names.insert(n.name.to_lowercase());
                }
            }
            self.data_name_sets.insert(key.clone(), names);
        }
        self.data_name_sets[&key].contains(lower)
    }

    // --- function-as-value (#756): PASCAL_SPEC ---------------------------------

    /// maybeCaptureFnRefs with PASCAL_SPEC. The spec is `addressOfOnly` with no file-scope
    /// value/list positions, so only an explicit form (`@Handler`, an `exprUnary`) can pass the
    /// flush gate: a bare identifier is never captured.
    fn maybe_capture_fn_refs(&mut self, node: Node<'t>) {
        let values: Vec<Node> = match node.kind() {
            "exprArgs" => named_children(node),
            "assignment" => {
                let Some(rhs) = node.child_by_field_name("rhs") else {
                    return;
                };
                let lhs = node
                    .child_by_field_name("left")
                    .or_else(|| node.child_by_field_name("lhs"))
                    .or_else(|| node.child_by_field_name("target"))
                    .or_else(|| {
                        if node.named_child_count() >= 2 {
                            node.named_child(0)
                        } else {
                            None
                        }
                    });
                let lhs_last = lhs.and_then(|l| trailing_js_ident(self.text(l)));
                if lhs_last.is_some_and(|l| l == js_trim(self.text(rhs))) {
                    return;
                }
                vec![rhs]
            }
            _ => return,
        };
        let Some(from) = self.stack.last().map(|s| s.row) else {
            return;
        };
        for v in values {
            if v.kind() == "identifier" {
                continue;
            }
            let mut found = Vec::new();
            self.normalize_value(v, 0, &mut found);
            for (name, at) in found {
                if name.is_empty() || is_stoplisted(&name) {
                    continue;
                }
                let line = self.line_of(at);
                let column = self.col_of(at);
                self.fn_ref_cands.push(Cand {
                    from,
                    name,
                    line,
                    column,
                });
            }
        }
    }

    /// normalizeValue with PASCAL_SPEC: an identifier, or an `exprUnary`'s operand.
    fn normalize_value(&self, node: Node<'t>, depth: u32, out: &mut Vec<(String, Node<'t>)>) {
        if depth > 4 {
            return;
        }
        match node.kind() {
            "identifier" => out.push((self.text(node).to_string(), node)),
            "exprUnary" => {
                if let Some(inner) = node.child_by_field_name("operand") {
                    self.normalize_value(inner, depth + 1, out);
                }
            }
            _ => {}
        }
    }

    /// flushFnRefCandidates: a name defined in this file or imported, once per caller.
    fn flush_fn_ref_candidates(&mut self) {
        let cands = std::mem::take(&mut self.fn_ref_cands);
        if cands.is_empty() || util::is_generated_file(self.file_path) {
            return;
        }
        let defined: HashSet<&str> = self
            .nodes
            .iter()
            .filter(|n| n.kind == "function" || n.kind == "method")
            .map(|n| n.name.as_str())
            .collect();
        let mut seen: HashSet<(u32, String)> = HashSet::new();
        let mut out = Vec::new();
        for c in cands {
            if !c.name.starts_with("this.")
                && !c.name.contains("::")
                && !defined.contains(c.name.as_str())
                && !self.imported_names.contains(&c.name)
            {
                continue;
            }
            // fromNodeId|name: a row stands for one id.
            if !seen.insert((c.from, c.name.clone())) {
                continue;
            }
            out.push(c);
        }
        for c in out {
            let reference_name = self.arena.put(&c.name);
            self.tables.push_ref(&RefRow {
                from_idx: c.from,
                kind: FUNCTION_REF_CODE,
                line: c.line,
                column: c.column,
                reference_name,
                candidates: NONE_STR,
                from_id_str: NONE_STR,
            });
        }
    }

    // --- value refs (VALUE_REF_LANGS has 'pascal') ----------------------------

    fn flush_value_refs(&mut self, root: Node<'t>) {
        let scopes = std::mem::take(&mut self.value_scopes);
        let mut targets = std::mem::take(&mut self.fs_values);
        let counts = std::mem::take(&mut self.fs_value_counts);
        if std::env::var("CODEGRAPHV_VALUE_REFS").as_deref() == Ok("0") {
            return;
        }
        if targets.is_empty() || scopes.is_empty() || util::is_generated_file(self.file_path) {
            return;
        }
        // Shadow prune: a `declConst` / `declVar` of a target's name counts as a binding of it, and
        // so does an `assignment` — the switch's Python case, whose node type Pascal shares: its
        // target, or each named child of a target that is no identifier (`TFoo.Name := Name`).
        let mut decl_counts: HashMap<&str, u32> = HashMap::new();
        let src: &'t str = self.src;
        let bump = |nm: Option<Node>, counts: &mut HashMap<&'t str, u32>| {
            if let Some(nm) = nm.filter(|x| matches!(x.kind(), "identifier" | "simple_identifier"))
            {
                let t = &src[nm.byte_range()];
                if targets.contains_key(t) {
                    *counts.entry(t).or_insert(0) += 1;
                }
            }
        };
        let mut dstack: Vec<Node> = vec![root];
        let mut dvisited = 0usize;
        while let Some(n) = dstack.pop() {
            if dvisited >= MAX_VALUE_REF_NODES {
                break;
            }
            dvisited += 1;
            match n.kind() {
                "declConst" | "declVar" => bump(n.child_by_field_name("name"), &mut decl_counts),
                "assignment" => {
                    let left = n
                        .child_by_field_name("left")
                        .or_else(|| n.child_by_field_name("pattern"))
                        .or_else(|| n.named_child(0));
                    match left {
                        Some(l) if l.kind() == "identifier" => bump(Some(l), &mut decl_counts),
                        Some(l) => {
                            for c in named_children(l) {
                                bump(Some(c), &mut decl_counts);
                            }
                        }
                        None => {}
                    }
                }
                _ => {}
            }
            for i in 0..n.named_child_count() {
                if let Some(c) = n.named_child(i) {
                    dstack.push(c);
                }
            }
        }
        for (nm, c) in decl_counts {
            if c > counts.get(nm).copied().unwrap_or(1) {
                targets.remove(nm);
            }
        }
        if targets.is_empty() {
            return;
        }
        let refs_kind = edge_kind_index("references").unwrap();
        for scope in &scopes {
            let mut seen: HashSet<u32> = HashSet::new();
            let mut stack: Vec<Node> = vec![scope.node];
            // A Pascal `declProc`'s body is the `block` after it in its `defProc`; a nested
            // routine is stored as its whole `defProc`.
            if scope.node.kind() != "defProc" {
                if let Some(sib) = scope
                    .node
                    .next_named_sibling()
                    .filter(|s| matches!(s.kind(), "function_body" | "block"))
                {
                    stack.push(sib);
                }
            }
            let mut visited = 0usize;
            while let Some(n) = stack.pop() {
                if visited >= MAX_VALUE_REF_NODES {
                    break;
                }
                visited += 1;
                if matches!(
                    n.kind(),
                    "identifier" | "constant" | "name" | "simple_identifier"
                ) {
                    let ref_name = self.text(n);
                    if let Some(&target_row) = targets.get(ref_name) {
                        if self.nodes[target_row as usize].id != self.nodes[scope.row as usize].id
                            && ref_name != scope.name
                            && seen.insert(target_row)
                        {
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
}

/// NAME_STOPLIST (function-ref.ts).
fn is_stoplisted(name: &str) -> bool {
    matches!(
        name,
        "this"
            | "self"
            | "super"
            | "null"
            | "nil"
            | "true"
            | "false"
            | "undefined"
            | "new"
            | "NULL"
            | "nullptr"
            | "None"
    )
}

/// `text.match(/([A-Za-z_$][A-Za-z0-9_$]*)\s*$/)?.[1]`.
fn trailing_js_ident(text: &str) -> Option<&str> {
    let t = js_trim_end(text);
    let b = t.as_bytes();
    let mut start = b.len();
    while start > 0
        && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_' || b[start - 1] == b'$')
    {
        start -= 1;
    }
    let run = &t[start..];
    let first = run.find(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$')?;
    Some(&run[first..])
}

/// `path.basename(filePath).replace(/\.[^.]+$/, '')`.
fn file_stem(file_path: &str) -> String {
    let base = file_path.rsplit('/').next().unwrap_or(file_path);
    match base.rfind('.') {
        Some(i) if i + 1 < base.len() => base[..i].to_string(),
        _ => base.to_string(),
    }
}

// --- readPascalTextRoutines ---------------------------------------------------

/// The header regex of readPascalTextRoutines, from a line's start: `(\s*)(?:class\s+)?
/// (?:procedure|function|constructor|destructor|operator)\s+` and the dotted, generic name
/// after it. Returns (leading whitespace present, name text, byte end of the match).
fn match_header(line: &str) -> Option<(bool, &str, usize)> {
    let lead = line.len() - js_trim_start(line).len();
    let mut i = lead;
    let rest = &line[i..];
    let after_kw = |s: &str| -> Option<usize> {
        for kw in [
            "procedure",
            "function",
            "constructor",
            "destructor",
            "operator",
        ] {
            if s.len() >= kw.len()
                && s.is_char_boundary(kw.len())
                && s[..kw.len()].eq_ignore_ascii_case(kw)
            {
                let r = &s[kw.len()..];
                let ws = r.len() - js_trim_start(r).len();
                if ws > 0 {
                    return Some(kw.len() + ws);
                }
            }
        }
        None
    };
    // `(?:class\s+)?` first, falling back to none.
    let mut kw_end = None;
    if rest.len() > 5 && rest.is_char_boundary(5) && rest[..5].eq_ignore_ascii_case("class") {
        let r = &rest[5..];
        let ws = r.len() - js_trim_start(r).len();
        if ws > 0 {
            if let Some(k) = after_kw(&r[ws..]) {
                kw_end = Some(5 + ws + k);
            }
        }
    }
    if kw_end.is_none() {
        kw_end = after_kw(rest);
    }
    i += kw_end?;
    let name_start = i;
    let b = line.as_bytes();
    let ident = |mut j: usize| -> Option<usize> {
        if j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'_') {
            j += 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            Some(j)
        } else {
            None
        }
    };
    // `(?:<[^>]*>)?` after an identifier.
    let generic = |j: usize| -> usize {
        if j < b.len() && b[j] == b'<' {
            if let Some(k) = line[j + 1..].find('>') {
                return j + 1 + k + 1;
            }
        }
        j
    };
    let mut j = generic(ident(i)?);
    loop {
        if j < b.len() && b[j] == b'.' {
            if let Some(k) = ident(j + 1) {
                j = generic(k);
                continue;
            }
        }
        break;
    }
    Some((lead > 0, &line[name_start..j], j))
}

/// `/^\s*(?:begin|asm)\b/i`.
fn starts_body(line: &str) -> bool {
    let t = js_trim_start(line);
    for kw in ["begin", "asm"] {
        if t.len() >= kw.len()
            && t.is_char_boundary(kw.len())
            && t[..kw.len()].eq_ignore_ascii_case(kw)
        {
            let next = t.as_bytes().get(kw.len()).copied();
            if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return true;
            }
        }
    }
    false
}

/// `/^(?:end;|\s*(?:initialization|finalization)\b)/i`.
fn resumes_unit(line: &str) -> bool {
    if line.len() >= 4 && line.is_char_boundary(4) && line[..4].eq_ignore_ascii_case("end;") {
        return true;
    }
    let t = js_trim_start(line);
    for kw in ["initialization", "finalization"] {
        if t.len() >= kw.len()
            && t.is_char_boundary(kw.len())
            && t[..kw.len()].eq_ignore_ascii_case(kw)
        {
            let next = t.as_bytes().get(kw.len()).copied();
            if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return true;
            }
        }
    }
    false
}

/// `decl.replace(/\{[^}]*\}|\(\*[\s\S]*?\*\)|\/\/[^\n]*/g, ' ')`.
fn blank_comments(decl: &str) -> String {
    let mut out = String::with_capacity(decl.len());
    let mut i = 0;
    let b = decl.as_bytes();
    while i < b.len() {
        if b[i] == b'{' {
            if let Some(k) = decl[i + 1..].find('}') {
                out.push(' ');
                i = i + 1 + k + 1;
                continue;
            }
        } else if b[i] == b'(' && b.get(i + 1) == Some(&b'*') {
            if let Some(k) = decl[i + 2..].find("*)") {
                out.push(' ');
                i = i + 2 + k + 2;
                continue;
            }
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            let k = decl[i..].find('\n').map_or(decl.len(), |k| i + k);
            out.push(' ');
            i = k;
            continue;
        }
        let c = decl[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn ident_end(b: &[u8], mut j: usize) -> Option<usize> {
    if j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'_') {
        j += 1;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
            j += 1;
        }
        Some(j)
    } else {
        None
    }
}

fn skip_js_ws(s: &str, mut j: usize) -> usize {
    while let Some(c) = s[j..].chars().next() {
        if !is_js_space(c) {
            break;
        }
        j += c.len_utf8();
    }
    j
}

/// `[A-Za-z_][\w.]*` from `j`.
fn dotted_end(b: &[u8], mut j: usize) -> Option<usize> {
    if j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'_') {
        j += 1;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'.') {
            j += 1;
        }
        Some(j)
    } else {
        None
    }
}

/// `/^\s*(?:\([^)]*\))?\s*:\s*([A-Za-z_][\w.]*)/.exec(decl)?.[1]`.
fn result_type(decl: &str) -> Option<&str> {
    let b = decl.as_bytes();
    let start = skip_js_ws(decl, 0);
    let attempt = |from: usize| -> Option<&str> {
        let j = skip_js_ws(decl, from);
        if b.get(j) != Some(&b':') {
            return None;
        }
        let k = skip_js_ws(decl, j + 1);
        let e = dotted_end(b, k)?;
        Some(&decl[k..e])
    };
    if b.get(start) == Some(&b'(') {
        if let Some(close) = decl[start + 1..].find(')') {
            if let Some(t) = attempt(start + 1 + close + 1) {
                return Some(t);
            }
        }
    }
    attempt(start)
}

/// Every match of `/([A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*)\s*:(?!=)\s*([A-Za-z_][\w.]*)?/g`:
/// (the names, the type).
fn declared_names(decl: &str) -> Vec<(Vec<&str>, Option<&str>)> {
    let b = decl.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let Some(first_end) = ident_end(b, i) else {
            i += decl[i..].chars().next().map_or(1, |c| c.len_utf8());
            continue;
        };
        // The list's elements, greedily: each element's [start, end).
        let mut elems = vec![(i, first_end)];
        let mut j = first_end;
        loop {
            let k = skip_js_ws(decl, j);
            if b.get(k) != Some(&b',') {
                break;
            }
            let k = skip_js_ws(decl, k + 1);
            match ident_end(b, k) {
                Some(e) => {
                    elems.push((k, e));
                    j = e;
                }
                None => break,
            }
        }
        // Backtrack over the list's length until `\s*:(?!=)` follows.
        let mut matched = None;
        for n in (1..=elems.len()).rev() {
            let end = elems[n - 1].1;
            let c = skip_js_ws(decl, end);
            if b.get(c) == Some(&b':') && b.get(c + 1) != Some(&b'=') {
                matched = Some((n, c + 1));
                break;
            }
        }
        let Some((n, after_colon)) = matched else {
            i += 1;
            continue;
        };
        let names_text = &decl[i..elems[n - 1].1];
        let k = skip_js_ws(decl, after_colon);
        let (ty, end) = match dotted_end(b, k) {
            Some(e) => (Some(&decl[k..e]), e),
            None => (None, k),
        };
        out.push((names_text.split(',').collect(), ty));
        i = end.max(i + 1);
    }
    out
}

/// readPascalTextRoutines: each routine header of the source text, with its class, name and
/// what it declares before its body, and where the unit's own code resumes.
fn read_text_routines(src: &str) -> Vec<TextRoutine> {
    let lines: Vec<&str> = split_lines(src);
    let mut routines: Vec<TextRoutine> = Vec::new();
    let mut outer: Option<usize> = None;
    for (i, text) in lines.iter().enumerate() {
        if resumes_unit(text) {
            routines.push(TextRoutine {
                line: i as u32 + 1,
                class_qn: None,
                routine: None,
                locals: HashMap::new(),
            });
            outer = None;
            continue;
        }
        let Some((indented, name, end)) = match_header(text) else {
            continue;
        };
        let nested = indented && outer.is_some();
        let stripped = strip_angles(name);
        let mut parts: Vec<&str> = stripped.split('.').collect();
        let routine = parts.pop().unwrap_or("").to_lowercase();
        let mut decl = text[end..].to_string();
        let mut j = i + 1;
        while j < lines.len()
            && j <= i + 200
            && !starts_body(lines[j])
            && match_header(lines[j]).is_none()
        {
            decl.push('\n');
            decl.push_str(lines[j]);
            j += 1;
        }
        let decl = blank_comments(&decl);
        let mut locals: HashMap<String, Option<String>> = match (nested, outer) {
            (true, Some(o)) => routines[o].locals.clone(),
            _ => HashMap::new(),
        };
        locals.insert(
            "result".to_string(),
            result_type(&decl).map(|t| t.rsplit('.').next().unwrap_or("").to_string()),
        );
        for (names, ty) in declared_names(&decl) {
            let ty = ty.map(|t| {
                let simple = t.rsplit('.').next().unwrap_or("");
                if matches!(
                    simple.to_ascii_lowercase().as_str(),
                    "procedure" | "function" | "reference"
                ) {
                    PASCAL_ROUTINE_TYPE.to_string()
                } else {
                    simple.to_string()
                }
            });
            for n in names {
                locals.insert(js_trim(n).to_lowercase(), ty.clone());
            }
        }
        if nested {
            let o = &routines[outer.unwrap()];
            let (class_qn, routine) = (o.class_qn.clone(), o.routine.clone());
            routines.push(TextRoutine {
                line: i as u32 + 1,
                class_qn,
                routine,
                locals,
            });
        } else {
            let class_qn = (!parts.is_empty()).then(|| parts.join("::"));
            routines.push(TextRoutine {
                line: i as u32 + 1,
                class_qn,
                routine: Some(routine),
                locals,
            });
            outer = Some(routines.len() - 1);
        }
    }
    routines
}

/// `source.split(/\r?\n/)`.
/// Whether only directives and comments stand between two implementations, the first starting at
/// byte `first`.
fn twin_implementations(first: usize, second: Node) -> bool {
    let mut sibling = second.prev_sibling();
    while let Some(s) = sibling {
        if s.start_byte() == first {
            return true;
        }
        if !matches!(s.kind(), "pp" | "comment") {
            return false;
        }
        sibling = s.prev_sibling();
    }
    false
}

fn split_lines(src: &str) -> Vec<&str> {
    src.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_helpers_follow_the_js_regexes() {
        assert_eq!(trailing_js_ident("Self.FOnChange "), Some("FOnChange"));
        assert_eq!(trailing_js_ident("x.9b"), Some("b"));
        assert_eq!(trailing_js_ident("List[0]"), None);
        assert_eq!(strip_angles("TList<T>.Add<U>"), "TList.Add");
        assert_eq!(strip_angles("a<b"), "a<b");
        assert_eq!(file_stem("src/Edge.pas"), "Edge");
        assert_eq!(
            result_type("(const A: string): TFoo.TBar;"),
            Some("TFoo.TBar")
        );
        assert_eq!(result_type(": Integer;"), Some("Integer"));
        let names = declared_names(
            "(const A, B: string; var C: Integer): Boolean;\nvar\n  I := 0; S: TStrings;",
        );
        let flat: Vec<(Vec<&str>, Option<&str>)> = names;
        assert_eq!(flat[0], (vec!["A", " B"], Some("string")));
        assert_eq!(flat[1], (vec!["C"], Some("Integer")));
        assert!(flat
            .iter()
            .any(|(n, t)| n == &vec!["S"] && *t == Some("TStrings")));
        assert!(match_header("  class procedure TFoo<T>.Bar(X: Integer);")
            .is_some_and(|(ind, n, _)| ind && n == "TFoo<T>.Bar"));
        assert!(match_header("function Helper: Integer;")
            .is_some_and(|(ind, n, _)| !ind && n == "Helper"));
        assert!(match_header("procedurex Foo;").is_none());
    }

    #[test]
    fn units_routines_calls_and_function_values() {
        let src = "unit Edge;\ninterface\nuses System.SysUtils;\nconst MAX_ITEMS = 100;\ntype\n  TShape = class(TObject, IShape)\n  private\n    FName: string;\n    procedure DoChange;\n  public\n    constructor Create(const [ref] AName: string);\n  end;\nfunction Helper(X: Integer): Integer;\nimplementation\nfunction Helper(X: Integer): Integer;\nbegin\n  Result := X + MAX_ITEMS;\nend;\nconstructor TShape.Create(const [ref] AName: string);\n  procedure Inner;\n  begin\n    Helper(1);\n  end;\nbegin\n  Inner;\n  FName := AName;\n  Register(@DoChange);\n  Self.DoChange;\nend;\nprocedure TShape.DoChange;\nbegin\nend;\nend.\n";
        let r = crate::extract_source(
            "Edge.pas",
            src,
            codegraph_types::Language::parse("pascal").unwrap(),
        )
        .unwrap();
        let has = |kind: &str, qn: &str| {
            r.nodes
                .iter()
                .any(|n| n.kind.as_str() == kind && n.qualified_name == qn)
        };
        assert!(has("module", "Edge"));
        assert!(has("class", "TShape"));
        assert!(has("method", "TShape::Create"));
        assert!(has("function", "Helper"));
        assert!(has("function", "TShape::Create::Inner"));
        assert!(has("constant", "MAX_ITEMS"));
        let ctor = r
            .nodes
            .iter()
            .find(|n| n.qualified_name == "TShape::Create")
            .unwrap();
        assert_eq!(
            ctor.signature.as_deref(),
            Some("(const [ref] AName: string)")
        );
        let refs: Vec<(&str, &str)> = r
            .unresolved_references
            .iter()
            .map(|x| (x.reference_kind.as_str(), x.reference_name.as_str()))
            .collect();
        assert!(refs.contains(&("extends", "TObject")));
        assert!(refs.contains(&("implements", "IShape")));
        assert!(refs.contains(&("imports", "System.SysUtils")));
        assert!(refs.contains(&("calls", "Helper")));
        assert!(refs.contains(&("calls", "Self.DoChange")));
        assert!(refs.contains(&("function_ref", "DoChange")));
        assert!(refs.contains(&("references", "{call@TShape}.Inner")));
    }
}
