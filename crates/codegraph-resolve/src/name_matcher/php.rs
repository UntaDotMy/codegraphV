//! PHP scope rules: which class a bare name is (its namespace's, or the one a `use` names), which
//! method `$this->` / `self::` / `parent::` reaches through the class hierarchy and its traits, and
//! whether a receiver's name points at a class that has a method.

use super::js_store::enclosing_scope_start_line;
use super::lang_shape::RefShape;
use super::members::find_own_method;
use super::method::split_camel_case;
use super::util::*;
use crate::ctx::Ctx;
use crate::types::{NodeRef, ResolvedBy, ResolvedRef, Tri, UnresolvedRef};
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::{Language, Node, NodeKind};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

fn is_php_type_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Class | NodeKind::Trait | NodeKind::Interface | NodeKind::Enum)
}

/// A file's namespace and its `use` imports (alias or last segment → fully qualified name).
pub struct PhpFileScope {
    pub namespace: String,
    pub uses: HashMap<String, String>,
}

memo_map!(PhpFileScopeMemo, String, Rc<PhpFileScope>);
memo_map!(PhpSupersMemo, String, Rc<Vec<String>>);
memo_map!(PhpAncestryMemo, String, Rc<PhpAncestry>);
memo_map!(PhpTypeMethodMemo, String, Option<PhpTypeMethod>);

pub fn php_file_scope(file: &str, ctx: &Ctx) -> Rc<PhpFileScope> {
    memoized::<PhpFileScopeMemo>(ctx, file.to_string(), || {
        let text = ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default();
        let namespace = re!(r"^\s*namespace\s+([\w\\]+)\s*[;{]", "m").captures(&text).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
        let mut uses = HashMap::new();
        // Only the imports above the first class-like declaration.
        let header_end = re!(r"^\s*(?:(?:abstract|final|readonly)\s+)*(?:class|trait|interface|enum)\s", "m")
            .find(&text)
            .map(|m| m.start())
            .filter(|at| *at > 0)
            .unwrap_or(text.len());
        let header = &text[..header_end];
        for m in re!(r"^\s*use\s+(?:function\s+|const\s+)?([\w\\]+)(?:\s+as\s+(\w+))?\s*;", "gm").captures_iter(header) {
            let fqn = m.text(1).unwrap_or("").trim_start_matches('\\').to_string();
            let key = m.text(2).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| fqn.rsplit('\\').next().unwrap_or("").to_string());
            uses.insert(key, fqn);
        }
        // `use App\Models\{User, Post as Article};`
        for m in re!(r"^\s*use\s+(?:function\s+|const\s+)?([\w\\]+)\\\{([^}]*)\}\s*;", "gm").captures_iter(header) {
            let prefix = m.text(1).unwrap_or("").trim_start_matches('\\');
            for item in m.text(2).unwrap_or("").split(',') {
                let Some(named) = re!(r"^\s*([\w\\]+)(?:\s+as\s+(\w+))?\s*$").captures(item) else { continue };
                let item_name = named.text(1).unwrap_or("");
                if item_name.is_empty() {
                    continue;
                }
                let alias = named
                    .text(2)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| item_name.rsplit('\\').next().unwrap_or("").to_string());
                uses.insert(alias, format!("{prefix}\\{item_name}"));
            }
        }
        Rc::new(PhpFileScope { namespace, uses })
    })
}

memo_map!(PhpClassImportsMemo, String, Rc<HashMap<String, String>>);
memo_map!(PhpImportedClassMemo, String, Rc<PhpImportedClass>);

/// The fully qualified name a PHP file's `use` gives the short class name `name`, matched without
/// regard to case as PHP does; `None` when none does. `use function` and `use const` name no
/// class (upstream b0779f76).
pub fn php_imported_as(name: &str, file: &str, ctx: &Ctx) -> Option<String> {
    let imports = memoized::<PhpClassImportsMemo>(ctx, file.to_string(), || {
        let text = ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default();
        let header_end = re!(r"^\s*(?:(?:abstract|final|readonly)\s+)*(?:class|trait|interface|enum)\s", "m")
            .find(&text)
            .map(|m| m.start())
            .filter(|at| *at > 0)
            .unwrap_or(text.len());
        let header = &text[..header_end];
        let mut others: HashSet<String> = HashSet::new();
        let short = |fqn: &str, alias: Option<&str>| alias.filter(|a| !a.is_empty()).unwrap_or_else(|| fqn.rsplit('\\').next().unwrap_or("")).to_lowercase();
        for m in re!(r"^\s*use\s+(?:function|const)\s+([\w\\]+)(?:\s+as\s+(\w+))?\s*;", "gm").captures_iter(header) {
            others.insert(short(m.text(1).unwrap_or(""), m.text(2)));
        }
        for m in re!(r"^\s*use\s+(?:function|const)\s+[\w\\]+\\\{([^}]*)\}\s*;", "gm").captures_iter(header) {
            for item in m.text(1).unwrap_or("").split(',') {
                if let Some(named) = re!(r"^\s*([\w\\]+)(?:\s+as\s+(\w+))?\s*$").captures(item) {
                    others.insert(short(named.text(1).unwrap_or(""), named.text(2)));
                }
            }
        }
        let imports: HashMap<String, String> = php_file_scope(file, ctx)
            .uses
            .iter()
            .filter(|(alias, _)| !others.contains(&alias.to_lowercase()))
            .map(|(alias, fqn)| (alias.to_lowercase(), fqn.clone()))
            .collect();
        Rc::new(imports)
    });
    imports.get(&name.to_lowercase()).cloned()
}

/// A class a PHP file imports, by its fully qualified name: whether it is a Laravel facade (a static
/// proxy, whose name a variable holding what it hands out shares without being one), and its nodes
/// in the project (none when it comes from outside).
pub struct PhpImportedClass {
    pub facade: bool,
    pub nodes: Vec<NodeRef>,
}

pub fn php_imported_class(fqn: &str, ctx: &Ctx) -> Rc<PhpImportedClass> {
    memoized::<PhpImportedClassMemo>(ctx, fqn.to_string(), || {
        let qn = php_type_qn(&format!("\\{fqn}"), "", ctx);
        let decls = ctx.get_nodes_by_qualified_name(&qn);
        let facade = decls
            .iter()
            .any(|n| n.language == Language::Php && n.kind == NodeKind::Class && php_supertype_qns(n, ctx).iter().any(|s| s.ends_with("::Facade")));
        let nodes = decls.iter().filter(|n| n.language == Language::Php && super::lang_shape::is_method_owner_kind(n)).cloned().collect();
        Rc::new(PhpImportedClass { facade, nodes })
    })
}

/// Whether a PHP class has `method` from a parent class: neither declaring it nor taking it from a
/// trait.
pub fn is_php_inherited_from_parent(method: &Node, cls: &Node, ctx: &Ctx) -> bool {
    let owner = &method.qualified_name[..method.qualified_name.rfind("::").unwrap_or(0)];
    owner != cls.qualified_name && !ctx.get_nodes_by_qualified_name(owner).iter().any(|n| n.language == Language::Php && n.kind == NodeKind::Trait)
}

/// A PHP class name as the qualified name the graph stores: `Ns\Cls` → `Ns::Cls`.
pub fn php_type_qn(name: &str, file: &str, ctx: &Ctx) -> String {
    let fqn = if let Some(rest) = name.strip_prefix('\\') {
        rest.to_string()
    } else {
        let scope = php_file_scope(file, ctx);
        let mut parts = name.split('\\');
        let head = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        match scope.uses.get(head) {
            Some(imported) => std::iter::once(imported.as_str()).chain(rest).collect::<Vec<_>>().join("\\"),
            None if !scope.namespace.is_empty() => format!("{}\\{name}", scope.namespace),
            None => name.to_string(),
        }
    };
    match fqn.rfind('\\') {
        Some(at) => format!("{}::{}", &fqn[..at], &fqn[at + 1..]),
        None => fqn,
    }
}

/// The traits a class uses, then the parents it extends: the order PHP finds a method in.
/// A declaration starts at its attributes, so the head is read from the `class` line.
fn php_supertype_qns(decl: &Node, ctx: &Ctx) -> Rc<Vec<String>> {
    memoized::<PhpSupersMemo>(ctx, decl.id.clone(), || {
        let lines = lines_of(ctx, &decl.file_path);
        let named = Re::cached(&format!(r"\b(?:class|interface|trait|enum)\s+{}\b", escape_regex(&decl.name)), "i");
        let mut at = decl.start_line.saturating_sub(1) as usize;
        let last = decl.end_line.saturating_sub(1) as usize;
        while at < last && !named.is_match(lines.get(at).map(String::as_str).unwrap_or("")) {
            at += 1;
        }
        if at >= last {
            at = decl.start_line.saturating_sub(1) as usize;
        }
        let head_to = (at + 12).min(lines.len());
        let head = if at < lines.len() { lines[at..head_to].join(" ") } else { String::new() };
        let body_from = (at + 1).min(lines.len());
        let body_to = (decl.end_line as usize).min(at + 81).min(lines.len());
        let body_lines: &[String] = if body_from < body_to { &lines[body_from..body_to] } else { &[] };
        let first_function = body_lines.iter().position(|l| re!(r"\bfunction\b").is_match(l));
        let body = body_lines[..first_function.unwrap_or(body_lines.len())].join("\n");
        let mut names: Vec<String> = Vec::new();
        for used in re!(r"^\s*use\s+([\w\\,\s]+?)\s*[;{]", "gm").captures_iter(&body) {
            for t in used.text(1).unwrap_or("").split(',') {
                let t = t.trim();
                if !t.is_empty() {
                    names.push(t.to_string());
                }
            }
        }
        let extended = re!(r"\bextends\s+([^{]*?)(?:\bimplements\b|\{)").captures(&head).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
        for m in re!(r"(\\?[A-Za-z_][\w\\]*)", "g").captures_iter(&extended) {
            names.push(m.text(1).unwrap_or("").to_string());
        }
        Rc::new(names.iter().map(|n| php_type_qn(n, &decl.file_path, ctx)).collect())
    })
}

/// Every class a start set derives from (parents and traits), and whether the walk left the repo.
pub struct PhpAncestry {
    qns: HashSet<String>,
    leaves_repo: bool,
}

fn php_ancestry(start: &[String], ctx: &Ctx) -> Rc<PhpAncestry> {
    memoized::<PhpAncestryMemo>(ctx, start.join("\0"), || {
        let mut qns: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<String> = start.iter().cloned().collect();
        let mut leaves_repo = false;
        while let Some(qn) = queue.pop_front() {
            if qns.len() >= 80 {
                break;
            }
            if !qns.insert(qn.clone()) {
                continue;
            }
            let decls: Vec<_> = ctx.get_nodes_by_qualified_name(&qn).iter().filter(|d| d.language == Language::Php && is_php_type_kind(d.kind)).cloned().collect();
            if decls.is_empty() {
                leaves_repo = true;
            }
            for decl in &decls {
                queue.extend(php_supertype_qns(decl, ctx).iter().cloned());
            }
        }
        Rc::new(PhpAncestry { qns, leaves_repo })
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PhpVia {
    SelfVia,
    Parent,
}

/// `$this->m()` / `self::m()` / `static::m()` → self; `parent::m()` → parent.
pub fn php_self_receiver(r: &UnresolvedRef, ctx: &Ctx) -> Option<PhpVia> {
    if r.language != Language::Php || !is_calls(r) || !re!(r"^\w+$").is_match(&r.reference_name) {
        return None;
    }
    let line = line_at(ctx, &r.file_path, r.line).filter(|l| !l.is_empty()).or_else(|| {
        ctx.read_file(&r.file_path).and_then(|s| s.split('\n').nth((r.line as usize).wrapping_sub(1)).map(String::from)).filter(|l| !l.is_empty())
    })?;
    let name = &r.reference_name;
    if Re::cached(&format!(r"\$this\s*\??->\s*{name}\s*\(|\b(?:self|static)\s*::\s*{name}\s*\("), "").is_match(&line) {
        return Some(PhpVia::SelfVia);
    }
    if Re::cached(&format!(r"\bparent\s*::\s*{name}\s*\("), "").is_match(&line) {
        return Some(PhpVia::Parent);
    }
    None
}

/// Whether a method found by name is one `self::` / `parent::` / `$this->` can reach from the class around the call: the class's own, an ancestor's, or (through `self`) a descendant's.
/// @param method: the method found; @param r: the reference; @param via: the word the call goes through; @param ctx: the resolver's context.
pub fn is_php_method_in_scope(method: &Node, r: &UnresolvedRef, via: PhpVia, ctx: &Ctx) -> bool {
    let Some(cut) = method.qualified_name.rfind("::") else { return true };
    let owner_qn = &method.qualified_name[..cut];
    // Inside `new class … { … }` the class is that anonymous one, which the index holds no node
    // for: what it extends and the traits it uses (upstream b0779f76).
    let anonymous = php_anonymous_class_at(r, ctx).map(|(classes, at)| classes[at].supers());
    let enclosing = if anonymous.is_some() {
        None
    } else {
        let mut types: Vec<_> = ctx.get_nodes_in_file(&r.file_path).iter().filter(|n| is_php_type_kind(n.kind) && n.start_line <= r.line && n.end_line >= r.line).cloned().collect();
        types.sort_by_key(|class| std::cmp::Reverse(class.start_line));
        // Inside a trait, `$this` is whichever class uses it.
        match types.into_iter().next() {
            Some(t) if t.kind != NodeKind::Trait => Some(t),
            _ => return true,
        }
    };
    let start: Vec<String> = match (&anonymous, &enclosing) {
        (Some(supers), _) => supers.clone(),
        (None, Some(e)) if via == PhpVia::Parent => php_supertype_qns(e, ctx).to_vec(),
        (None, Some(e)) => vec![e.qualified_name.clone()],
        (None, None) => return true,
    };
    let up = php_ancestry(&start, ctx);
    if up.qns.contains(owner_qn) {
        return true;
    }
    if via == PhpVia::SelfVia && enclosing.as_ref().is_some_and(|e| php_ancestry(&[owner_qn.to_string()], ctx).qns.contains(&e.qualified_name)) {
        return true;
    }
    // `parent::x()` above a parent from outside the project is that parent's, not a trait of this one.
    via == PhpVia::SelfVia && up.leaves_repo && ctx.get_nodes_by_qualified_name(owner_qn).iter().any(|d| d.kind == NodeKind::Trait)
}

/// Whether a receiver's name (`$orderService`, `this.mailer`) names a class that is, or derives from, the method's owner.
/// @param receiver: the receiver as written; @param method: the method found; @param ctx: the resolver's context.
pub fn php_receiver_reaches(receiver: &str, method: &Node, ctx: &Ctx) -> bool {
    let Some(cut) = method.qualified_name.rfind("::") else { return false };
    let owner = &method.qualified_name[..cut];
    let last = receiver.rsplit('.').next().unwrap_or("");
    let last = last.strip_prefix('$').unwrap_or(last);
    if last.is_empty() {
        return false;
    }
    let words = split_camel_case(last);
    let capitalize = |w: &str| {
        let mut chars = w.chars();
        chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
    };
    let mut names: Vec<String> = vec![capitalize(last), capitalize(words.last().map_or(last, |w| w.as_str()))];
    names.dedup();
    for name in names {
        for decl in ctx.get_nodes_by_name(&name).iter() {
            if decl.language != Language::Php || !is_php_type_kind(decl.kind) {
                continue;
            }
            if php_ancestry(std::slice::from_ref(&decl.qualified_name), ctx).qns.contains(owner) {
                return true;
            }
        }
    }
    false
}

/// The method `name` a PHP type reaches in a trait it uses, then up what it extends.
fn php_ancestor_method(decl: &Node, name: &str, ctx: &Ctx, seen: &mut HashSet<String>) -> Option<NodeRef> {
    for qn in php_supertype_qns(decl, ctx).iter() {
        if !seen.insert(qn.clone()) {
            continue;
        }
        for up in ctx.get_nodes_by_qualified_name(qn).iter() {
            if up.language != Language::Php || !is_php_type_kind(up.kind) {
                continue;
            }
            let nodes = ctx.get_nodes_in_file(&up.file_path);
            if let Some(found) = find_own_method(&nodes, up, name, None).or_else(|| php_ancestor_method(up, name, ctx, seen)) {
                return Some(found);
            }
        }
    }
    None
}

/// A class's own method, or the one its traits and parents reach.
pub fn php_class_method(class_node: &Node, method_name: &str, ctx: &Ctx) -> Option<NodeRef> {
    let nodes = ctx.get_nodes_in_file(&class_node.file_path);
    if let Some(own) = find_own_method(&nodes, class_node, method_name, None) {
        return Some(own);
    }
    let mut seen = HashSet::from([class_node.qualified_name.clone()]);
    php_ancestor_method(class_node, method_name, ctx, &mut seen)
}

/// Whether a PHP file names a class by its short name: its own namespace, or a `use`.
pub fn php_file_names_class(candidate: &Node, file: &str, ctx: &Ctx) -> bool {
    let scope = php_file_scope(file, ctx);
    let fqn = candidate.qualified_name.replace("::", "\\").to_lowercase();
    let own = if scope.namespace.is_empty() { candidate.name.to_lowercase() } else { format!("{}\\{}", scope.namespace, candidate.name).to_lowercase() };
    fqn == own || scope.uses.values().any(|used| used.to_lowercase() == fqn)
}

/// The method a variable named after a class reaches when the file cannot name that class.
pub fn php_unnamed_class_method(class_node: &Node, method_name: &str, only_of_name: bool, ctx: &Ctx) -> Option<NodeRef> {
    let nodes = ctx.get_nodes_in_file(&class_node.file_path);
    let own = find_own_method(&nodes, class_node, method_name, None);
    own.or_else(|| if only_of_name { php_class_method(class_node, method_name, ctx) } else { None })
}

/// The method a Laravel facade hands a static call on to, when `getFacadeAccessor` returns `Name::class`.
pub fn php_facade_method(facade: &Node, name: &str, ctx: &Ctx) -> Option<NodeRef> {
    if !php_supertype_qns(facade, ctx).iter().any(|qn| qn.ends_with("::Facade")) {
        return None;
    }
    let nodes = ctx.get_nodes_in_file(&facade.file_path);
    let accessor = find_own_method(&nodes, facade, "getFacadeAccessor", None)?;
    let lines = lines_of(ctx, &facade.file_path);
    let from = (accessor.start_line as usize).saturating_sub(1).min(lines.len());
    let to = (accessor.end_line as usize).min(lines.len()).max(from);
    let named = re!(r"\breturn\s+(\\?[A-Za-z_][\w\\]*)::class\s*;").captures(&lines[from..to].join("\n")).and_then(|c| c.text(1).map(String::from))?;
    php_type_method(&php_type_qn(&named, &facade.file_path, ctx), name, ctx).and_then(|hit| hit.method)
}

/// The method `name` of the PHP type qualified `qn`. `None` when the project declares no such type.
#[derive(Clone)]
pub struct PhpTypeMethod {
    pub method: Option<NodeRef>,
}

/// The byte index of the `)` closing the `(` at `open` in PHP code, quoted strings skipped.
fn php_closing_paren(text: &str, open: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
        } else if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// `(new Foo(…)).bar`, `(new \A\Foo).bar`, `(new static).bar`, the way the extractor records
/// `(new Foo(…))->bar()`: the class as written and the method. None for any other shape, such as a
/// call further down a chain, `(new Foo())->a().b`, or an anonymous class.
fn php_new_receiver_shape(name: &str) -> Option<(String, String)> {
    if !re!(r"^\(\s*new\s", "i").is_match(name) {
        return None;
    }
    let close = php_closing_paren(name, 0)?;
    let method = re!(r"^\.(\w+)$").captures(&name[close + 1..]).and_then(|c| c.text(1).map(str::to_string))?;
    let inner = &name[1..close];
    let head = re!(r"^\s*new\s+(\\?[A-Za-z_]\w*(?:\\[A-Za-z_]\w*)*)\s*", "i").captures(inner)?;
    let written = head.text(1).unwrap_or("").to_string();
    if written.eq_ignore_ascii_case("class") {
        return None;
    }
    // After the class name, only its argument list: `(new Foo($a) . 'x')` builds nothing to call.
    let args = inner[head.get(0).map_or(0, |m| m.end())..].trim_end();
    if !args.is_empty() && !(args.starts_with('(') && php_closing_paren(args, 0) == Some(args.len() - 1)) {
        return None;
    }
    Some((written, method))
}

/// A PHP anonymous class (`new class($x) extends Base implements I { use T; … }`): where its body
/// runs, what it extends and the traits it uses, and the methods it declares, which the index holds
/// no node for.
pub struct PhpAnonymousClass {
    /// Byte offsets of the body's `{` and `}`.
    open: usize,
    close: usize,
    /// The qualified names of the traits it uses, in order.
    traits: Vec<String>,
    /// The qualified name of what it extends.
    parent: Option<String>,
    /// The methods its body declares, lowercased.
    own: HashSet<String>,
}

impl PhpAnonymousClass {
    /// What it extends and the traits it uses, the traits first: the order PHP finds a method in.
    fn supers(&self) -> Vec<String> {
        self.traits.iter().cloned().chain(self.parent.clone()).collect()
    }
}

/// A PHP file's anonymous classes, read with strings and comments blanked. A port of upstream's
/// phpAnonymousClasses (b0779f76).
fn php_anonymous_classes(file: &str, ctx: &Ctx) -> Rc<Vec<PhpAnonymousClass>> {
    memoized::<PhpAnonymousClassesMemo>(ctx, file.to_string(), || {
        let text = ctx.read_file(file).map(|t| t.to_string()).unwrap_or_default();
        let opener = re!(r"\bnew\s+(?:#\[[^\]]*\]\s*)*(?:readonly\s+)?class\b", "gi");
        if !opener.is_match(&text) {
            return Rc::new(Vec::new());
        }
        let code = php_blank_code(&text);
        let b = code.as_bytes();
        let mut found = Vec::new();
        for m in opener.captures_iter(&code) {
            let Some(whole) = m.get(0) else { continue };
            let mut at = whole.end();
            while b.get(at).is_some_and(|c| c.is_ascii_whitespace()) {
                at += 1;
            }
            if b.get(at) == Some(&b'(') {
                let Some(args) = php_closing_paren(&code, at) else { continue };
                at = args + 1;
            }
            let Some(open) = code[at..].find('{').map(|p| p + at) else { continue };
            let Some(shape) = re!(r"^\s*(?:extends\s+(\\?[A-Za-z_][\w\\]*)\s*)?(?:implements\s+[\w\\,\s]+)?$", "i").captures(&code[at..open]) else {
                continue;
            };
            let mut depth = 0i32;
            let mut close = None;
            for (i, &c) in b.iter().enumerate().skip(open) {
                if c == b'{' {
                    depth += 1;
                } else if c == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                }
            }
            let Some(close) = close else { continue };
            // The class's own statements: its body with every nested block taken out.
            let mut level = String::new();
            let mut depth = 0i32;
            for &c in &b[open + 1..close] {
                if c == b'{' {
                    depth += 1;
                } else if c == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        level.push('}');
                    }
                } else if depth == 0 {
                    level.push(c as char);
                }
            }
            let mut traits = Vec::new();
            for used in re!(r"(?:^|[;}])\s*use\s+([\w\\,\s]+?)\s*(?=[;}])", "g").captures_iter(&level) {
                for t in used.text(1).unwrap_or("").split(',') {
                    let t = t.trim();
                    if !t.is_empty() {
                        traits.push(php_type_qn(t, file, ctx));
                    }
                }
            }
            let own = re!(r"\bfunction\s+&?\s*([A-Za-z_]\w*)\s*\(", "g")
                .captures_iter(&level)
                .filter_map(|f| f.text(1).map(str::to_lowercase))
                .collect();
            let parent = shape.text(1).filter(|p| !p.is_empty()).map(|p| php_type_qn(p, file, ctx));
            found.push(PhpAnonymousClass { open, close, traits, parent, own });
        }
        Rc::new(found)
    })
}

memo_map!(PhpAnonymousClassesMemo, String, Rc<Vec<PhpAnonymousClass>>);

/// PHP source with its comments, string contents and heredoc bodies blanked to spaces (newlines
/// kept), so a byte offset in it is one in the source and the braces left are code. `#[` opens an
/// attribute, not a comment. A port of upstream's phpCodeText.
fn php_blank_code(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for slot in out.iter_mut().take(to).skip(from) {
            if *slot != b'\n' {
                *slot = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' || c == b'`' {
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            blank(&mut out, i + 1, j.min(b.len()));
            i = j + 1;
        } else if c == b'<' && text[i..].starts_with("<<<") {
            let Some(head) = re!(r#"^<<<[ \t]*(["']?)([A-Za-z_]\w*)\1\r?\n"#).captures(&text[i..]) else {
                i += 3;
                continue;
            };
            let from = i + head.get(0).map_or(3, |m| m.end());
            let label = head.text(2).unwrap_or("");
            let end = Re::cached(&format!(r"^[ \t]*{label}\b"), "m").find(&text[from..]).map(|m| from + m.start());
            let stop = end.unwrap_or(b.len());
            blank(&mut out, from, stop);
            i = stop;
        } else if (c == b'#' && b.get(i + 1) != Some(&b'[')) || (c == b'/' && b.get(i + 1) == Some(&b'/')) {
            let j = b[i..].iter().position(|&x| x == b'\n').map_or(b.len(), |p| p + i);
            blank(&mut out, i, j);
            i = j;
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let j = text[i + 2..].find("*/").map_or(b.len(), |p| p + i + 4);
            blank(&mut out, i, j);
            i = j;
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// The innermost PHP anonymous class whose body holds the reference: there `$this`, `self`,
/// `static` and `parent` are that class, what it extends and its traits, never the named class
/// whose method writes `new class`.
fn php_anonymous_class_at(r: &UnresolvedRef, ctx: &Ctx) -> Option<(Rc<Vec<PhpAnonymousClass>>, usize)> {
    let classes = php_anonymous_classes(&r.file_path, ctx);
    if classes.is_empty() {
        return None;
    }
    let text = ctx.read_file(&r.file_path)?;
    let line_start: usize = text.split_inclusive('\n').take((r.line as usize).saturating_sub(1)).map(str::len).sum();
    let line = text[line_start..].split('\n').next().unwrap_or("");
    let at = line_start + codegraph_types::jscompat::utf16_prefix(line, r.column as usize).len();
    let inner = classes.iter().enumerate().filter(|(_, c)| at > c.open && at < c.close).max_by_key(|(_, c)| c.open).map(|(i, _)| i)?;
    Some((classes, inner))
}

/// Whether the reference sits inside a PHP anonymous class's body.
fn php_in_anonymous_class(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    php_anonymous_class_at(r, ctx).is_some()
}

/// `parent::x()`, `self::x()`, `static::x()` or `$this->x()` inside a PHP anonymous class, looked
/// up as PHP does (upstream b0779f76, their #3314): `parent::` in what the class extends, the
/// others in the class's own methods (which the index holds no node for), then its traits, then
/// what it extends. framework's `parent::many($keys)` in `new class extends ArrayStore` is
/// ArrayStore's trait `RetrievesMultipleKeys::many`, and a `parent::__construct($app)` above
/// `QueueFake` is QueueFake's own, not the `QueueManager` one it overrides. Undefined outside an
/// anonymous class, or past a parent from outside the project, where the name strategies decide as
/// for a named class.
pub fn match_php_anonymous_class_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    let Some((classes, at)) = php_anonymous_class_at(r, ctx) else { return Tri::Undefined };
    let Some(via) = php_self_receiver(r, ctx) else { return Tri::Undefined };
    let anonymous = &classes[at];
    let name = &r.reference_name;
    let found = |hit: Option<PhpTypeMethod>| hit.and_then(|h| h.method).map(|m| ResolvedRef::new(r, m.id.clone(), 0.9, ResolvedBy::ExactMatch));
    if via == PhpVia::SelfVia {
        if anonymous.own.contains(&name.to_lowercase()) {
            return Tri::Null;
        }
        for t in &anonymous.traits {
            if let Some(hit) = found(php_type_method(t, name, ctx)) {
                return Tri::Value(hit);
            }
        }
    }
    let Some(parent) = &anonymous.parent else {
        return if via == PhpVia::Parent || anonymous.traits.iter().all(|t| php_type_method(t, name, ctx).is_some()) { Tri::Null } else { Tri::Undefined };
    };
    let on_parent = php_type_method(parent, name, ctx);
    let declared = on_parent.is_some();
    if let Some(hit) = found(on_parent) {
        return Tri::Value(hit);
    }
    // A parent the project declares, through ancestors it declares too, lacks it.
    if declared && !php_ancestry(std::slice::from_ref(parent), ctx).leaves_repo {
        Tri::Null
    } else {
        Tri::Undefined
    }
}

/// A PHP call on a freshly built object, `(new SettingClient())->getSet(1)` (upstream adad3152,
/// their #3244): the method of the class the written name means where the call is written,
/// through the file's namespace and `use` imports, or the class around the call for `new self` /
/// `new static` / `new parent`, its own or one it inherits, as for a variable holding that object.
/// A class the project doesn't declare has no project method to link:
/// `(new \ReflectionFunction($f))->getParameters()`. Undefined for any other shape, and for
/// `self` / `static` / `parent` inside an anonymous class.
pub fn match_php_new_receiver_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    let Some((written, method)) = php_new_receiver_shape(&r.reference_name) else { return Tri::Undefined };
    let qn = if ["self", "static", "parent"].iter().any(|k| written.eq_ignore_ascii_case(k)) {
        if php_in_anonymous_class(r, ctx) {
            return Tri::Undefined;
        }
        let enclosing = ctx
            .get_nodes_in_file(&r.file_path)
            .iter()
            .filter(|n| is_php_type_kind(n.kind) && n.start_line <= r.line && n.end_line >= r.line)
            .max_by_key(|n| n.start_line)
            .cloned();
        let Some(enclosing) = enclosing else { return Tri::Null };
        if written.eq_ignore_ascii_case("parent") {
            // The class it extends: its supertypes past the traits it uses.
            let parent = php_supertype_qns(&enclosing, ctx)
                .iter()
                .find(|qn| ctx.get_nodes_by_qualified_name(qn).iter().any(|d| d.language == Language::Php && d.kind == NodeKind::Class))
                .cloned();
            let Some(parent) = parent else { return Tri::Null };
            parent
        } else {
            enclosing.qualified_name.clone()
        }
    } else {
        php_type_qn(&written, &r.file_path, ctx)
    };
    match php_type_method(&qn, &method, ctx).and_then(|m| m.method) {
        Some(m) => Tri::Value(ResolvedRef::new(r, m.id.clone(), 0.9, ResolvedBy::InstanceMethod)),
        None => Tri::Null,
    }
}

pub fn php_type_method(qn: &str, name: &str, ctx: &Ctx) -> Option<PhpTypeMethod> {
    memoized::<PhpTypeMethodMemo>(ctx, format!("{qn}\0{name}"), || {
        let decls: Vec<NodeRef> = ctx.get_nodes_by_qualified_name(qn).iter().filter(|n| n.language == Language::Php && is_php_type_kind(n.kind)).cloned().collect();
        if decls.is_empty() {
            return None;
        }
        for decl in &decls {
            if let Some(method) = php_class_method(decl, name, ctx) {
                return Some(PhpTypeMethod { method: Some(method) });
            }
        }
        Some(PhpTypeMethod { method: None })
    })
}

/// What a declared PHP type does with a call: the method it reaches, a closed type with no such
/// method, a type that still may name a method past an outside parent or `__call`, or no such type.
pub enum PhpDeclaredCall {
    Found(NodeRef),
    Whole,
    Open,
    Unknown,
}

pub fn php_declared_call(ty: &str, method: &str, file: &str, ctx: &Ctx) -> PhpDeclaredCall {
    let qn = php_type_qn(ty, file, ctx);
    match php_type_method(&qn, method, ctx) {
        Some(PhpTypeMethod { method: Some(found) }) => PhpDeclaredCall::Found(found),
        Some(PhpTypeMethod { method: None }) => {
            let leaves = php_ancestry(std::slice::from_ref(&qn), ctx).leaves_repo;
            let magic = php_type_method(&qn, "__call", ctx).and_then(|hit| hit.method).is_some();
            if !leaves && !magic { PhpDeclaredCall::Whole } else { PhpDeclaredCall::Open }
        }
        None => PhpDeclaredCall::Unknown,
    }
}

/// Eloquent's static methods that hand back a model of the class they are called on, through
/// Laravel's `tap(…)`, which hands back what it is given.
fn eloquent_factory_call() -> &'static Re {
    re!(r"^\s*(?:(?:\$\w+\s*=\s*)*)(?:tap\s*\(\s*)?(\\?[A-Z][\w\\]*)::(?:query\(\)\s*->\s*)?(?:create|createQuietly|forceCreate|forceCreateQuietly|createOrFirst|firstOrCreate|firstOrNew|updateOrCreate|incrementOrCreate|find|findOrFail|findOrNew|findSole|firstOrFail|sole)\s*\(")
}

/// The model a local holds when the nearest assignment above the call is an Eloquent factory.
/// @param receiver: the receiver as written; @param r: the reference; @param ctx: the resolver's context.
pub fn php_model_factory_local_type(receiver: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if !re!(r"^\w+$").is_match(receiver) {
        return None;
    }
    let lines = lines_of(ctx, &r.file_path);
    if lines.is_empty() {
        return None;
    }
    let from = enclosing_scope_start_line(r, ctx).saturating_sub(1) as usize;
    let variable = format!("${receiver}");
    let last = (r.line as usize).saturating_sub(1).min(lines.len() - 1);
    for i in (from..=last).rev() {
        let line = &lines[i];
        let Some(at) = line.find(&variable) else { continue };
        if !line[..at].trim().is_empty() {
            continue;
        }
        let Some(value) = re!(r"^\s*=(?!=)\s*(.*)$").captures(&line[at + variable.len()..]).and_then(|c| c.text(1).map(String::from)) else {
            continue;
        };
        let named = eloquent_factory_call().captures(&value).and_then(|c| c.text(1).map(String::from))?;
        let qn = php_type_qn(&named, &r.file_path, ctx);
        let decls: Vec<NodeRef> = ctx.get_nodes_by_qualified_name(&qn).iter().filter(|n| n.language == Language::Php && n.kind == NodeKind::Class).cloned().collect();
        let model = decls.iter().any(|d| php_ancestry(std::slice::from_ref(&d.qualified_name), ctx).qns.iter().any(|one| one.ends_with("::Model")));
        return if model { Some(named) } else { None };
    }
    None
}

/// A bare PHP class name is its namespace's class, or the one a `use` names.
pub fn is_php_class_visible(candidate: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Php || candidate.language != Language::Php || !is_php_type_kind(candidate.kind) {
        return true;
    }
    let name = &r.reference_name;
    if !re!(r"^[A-Za-z_]\w*$").is_match(name) || re!(r"^(?:self|static|parent)$", "i").is_match(name) {
        return true;
    }
    let fqn = candidate.qualified_name.replace("::", "\\");
    let scope = php_file_scope(&r.file_path, ctx);
    if let Some(imported) = scope.uses.get(name.as_str()) {
        return imported.to_lowercase() == fqn.to_lowercase();
    }
    let expected = if scope.namespace.is_empty() { name.clone() } else { format!("{}\\{name}", scope.namespace) };
    fqn.to_lowercase() == expected.to_lowercase()
}

/// The PHP contribution to [`super::lang_shape::LangShape`]: `$this->m()` / `self::m()` / `parent::m()`.
pub struct PhpShape(PhpVia);

impl PhpShape {
    pub fn of(r: &UnresolvedRef, ctx: &Ctx) -> Option<PhpShape> {
        php_self_receiver(r, ctx).map(PhpShape)
    }
}

impl RefShape for PhpShape {
    fn excludes(&self, n: &NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
        n.kind != NodeKind::Method || !is_php_method_in_scope(n, r, self.0, ctx)
    }
}
