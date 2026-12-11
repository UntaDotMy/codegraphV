//! C# scope rules: which same-named member a receiver-less call reaches (the enclosing types,
//! their bases, `using static`), which namespaces a file can name types from (its own, the
//! `using`s, the project's implicit and global usings), and which nested types are in reach.

use super::cpp_text::{cpp_paren_list_after, cpp_paren_list_in, cpp_without_comments, split_cpp_top_level};
use super::line_scope::{has_no_receiver_on_line, posix_dirname};
use super::lang_shape::RefShape;
use super::util::*;
use crate::ctx::Ctx;
use crate::types::{NodeRef, ResolvedBy, ResolvedRef, Tri, UnresolvedRef};
use codegraph_extract::strip_comments::strip_comments_for_regex;
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::{EdgeKind, Language, Node, NodeKind};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::rc::Rc;

pub(crate) fn is_csharp_type_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Class | NodeKind::Interface | NodeKind::Enum | NodeKind::Struct)
}

fn is_csharp_member_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Method | NodeKind::Property | NodeKind::Field | NodeKind::EnumMember | NodeKind::Constant)
}

const CSHARP_IMPLICIT_USINGS: &[&str] = &["System", "System.Collections.Generic", "System.IO", "System.Linq", "System.Net.Http", "System.Threading", "System.Threading.Tasks"];

/// The usings in effect for a file: its namespaces, `using X;` namespaces and `using A = B;` aliases.
pub struct CsharpNamespaceScope {
    pub namespaces: Vec<String>,
    pub usings: HashSet<String>,
    pub aliases: HashMap<String, String>,
}

#[derive(Clone)]
pub struct ProjectUsings {
    usings: HashSet<String>,
    project: bool,
}

memo_map!(CsharpSupersMemo, String, Rc<Vec<String>>);
memo_map!(CsharpStaticUsingsMemo, String, Rc<HashSet<String>>);
memo_map!(CsharpProjectStaticUsingsMemo, String, Rc<HashSet<String>>);
memo_map!(CsharpNamespaceScopeMemo, String, Rc<CsharpNamespaceScope>);
memo_map!(CsharpProjectUsingsMemo, String, Rc<ProjectUsings>);
memo_map!(CsharpGlobalUsingsMemo, String, Rc<HashSet<String>>);
memo_map!(CsharpAncestorsMemo, String, Rc<RefCell<HashSet<String>>>);
memo_map!(CsharpAliasesMemo, String, Rc<HashMap<String, String>>);

/// `using Alias = Some.Type;` → `Type`, when `name` is such an alias in the reference's file.
pub fn csharp_using_alias(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if !re!(r"^[A-Za-z_]\w*$").is_match(name) {
        return None;
    }
    let aliases = memoized::<CsharpAliasesMemo>(ctx, r.file_path.clone(), || {
        let source = ctx.read_file(&r.file_path).map(|s| s.to_string()).unwrap_or_default();
        let mut aliases = HashMap::new();
        for m in re!(r"^\s*(?:global\s+)?using\s+([A-Za-z_]\w*)\s*=\s*(?:global::)?([\w.]+)\s*(?:<[^;>]*>)?\s*;", "gm").captures_iter(&source) {
            aliases.insert(m.text(1).unwrap_or("").to_string(), m.text(2).unwrap_or("").rsplit('.').next().unwrap_or("").to_string());
        }
        Rc::new(aliases)
    });
    aliases.get(name).cloned()
}

/// Is the same-named member `n` one a receiver-less call can reach: through `using static`, or an
/// enclosing type or one of its bases?
pub fn is_csharp_member_in_scope(n: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if !is_csharp_member_kind(n.kind) {
        return true;
    }
    let Some(cut) = n.qualified_name.rfind("::") else { return true };
    if !has_no_receiver_on_line(r, ctx) {
        return true;
    }
    let owner = last_owner_segment(&n.qualified_name[..cut]);
    if csharp_static_usings(&r.file_path, ctx).contains(owner) {
        return true;
    }
    // Top-level statements have no enclosing type to hold the member.
    csharp_types_around(r, ctx, owner) != Some(false)
}

/// Whether the C# type named `owner` is one written around `r` (an enclosing type, outer ones
/// included) or a base of theirs: the types whose members a bare name, or one after `this.` /
/// `base.`, reaches. `None` when no type declaration around the reference was recovered, so there
/// is nothing to judge by.
pub(super) fn csharp_types_around(r: &UnresolvedRef, ctx: &Ctx, owner: &str) -> Option<bool> {
    let around: Vec<NodeRef> = ctx.get_nodes_in_file(&r.file_path).iter().filter(|t| is_csharp_type_kind(t.kind) && t.start_line <= r.line && t.end_line >= r.line).cloned().collect();
    if around.is_empty() {
        return None;
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = around.iter().map(|t| t.name.clone()).collect();
    while let Some(name) = queue.pop_front() {
        if seen.len() >= 40 {
            break;
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        if name == owner {
            return Some(true);
        }
        queue.extend(csharp_supertypes_of(&name, ctx).iter().cloned());
    }
    Some(false)
}

/// The last `::` / `.` separated segment of an owner path.
pub(super) fn last_owner_segment(path: &str) -> &str {
    let by_colons = path.rfind("::").map(|i| i + 2);
    let by_dot = path.rfind('.').map(|i| i + 1);
    &path[by_colons.into_iter().chain(by_dot).max().unwrap_or(0)..]
}

/// The base types a C# type's head names after its `:`.
fn csharp_supertypes_of(type_name: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    memoized::<CsharpSupersMemo>(ctx, type_name.to_string(), || {
        let mut names: Vec<String> = Vec::new();
        for decl in ctx.get_nodes_by_name(type_name).iter() {
            if decl.language != Language::CSharp || !is_csharp_type_kind(decl.kind) {
                continue;
            }
            let lines = lines_of(ctx, &decl.file_path);
            let mut head = js_slice(&lines, decl.start_line as i64 - 1, decl.start_line as i64 + 8).join(" ");
            if let Some(brace) = head.find('{') {
                head.truncate(brace);
            }
            let mut depth = 0i32;
            let mut flat = String::new();
            for ch in head.chars() {
                if ch == '<' || ch == '(' {
                    depth += 1;
                } else if ch == '>' || ch == ')' {
                    depth = (depth - 1).max(0);
                } else if depth == 0 {
                    flat.push(ch);
                }
            }
            let bases = Re::cached(&format!(r"\b{}\s*:\s*(.*?)(?:\bwhere\b|$)", escape_regex(type_name)), "").captures(&flat).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
            for m in re!(r"([A-Za-z_][\w.]*)", "g").captures_iter(&bases) {
                names.push(m.text(1).unwrap_or("").rsplit('.').next().unwrap_or("").to_string());
            }
        }
        Rc::new(names)
    })
}

fn csproj_entries(ctx: &Ctx, dir: &str) -> Vec<(String, String)> {
    let base = if dir == "." || dir.is_empty() || dir == "/" { Path::new(ctx.project_root()).to_path_buf() } else { Path::new(ctx.project_root()).join(dir) };
    let Ok(read) = std::fs::read_dir(&base) else { return Vec::new() };
    let mut names: Vec<String> = read.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    names
        .into_iter()
        .filter(|entry| re!(r"\.(?:csproj|props)$", "i").is_match(entry))
        .filter_map(|entry| std::fs::read_to_string(base.join(&entry)).ok().map(|text| (entry, text)))
        .collect()
}

/// The types a file can call statically without a qualifier: its own `using static`s plus the
/// project's `global using static` and `<Using Static="true">` ones above it.
pub(super) fn csharp_static_usings(file: &str, ctx: &Ctx) -> Rc<HashSet<String>> {
    memoized::<CsharpStaticUsingsMemo>(ctx, file.to_string(), || {
        let mut owners: HashSet<String> = csharp_project_static_usings(&posix_dirname(file), ctx).iter().cloned().collect();
        let text = ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default();
        for m in re!(r"^\s*(?:global\s+)?using\s+static\s+([\w.]+)\s*;", "gm").captures_iter(&text) {
            owners.insert(m.text(1).unwrap_or("").rsplit('.').next().unwrap_or("").to_string());
        }
        Rc::new(owners)
    })
}

fn csharp_project_static_usings(dir: &str, ctx: &Ctx) -> Rc<HashSet<String>> {
    memoized::<CsharpProjectStaticUsingsMemo>(ctx, dir.to_string(), || {
        let mut owners: HashSet<String>;
        if dir == "." || dir.is_empty() || dir == "/" {
            owners = HashSet::new();
            for f in ctx.get_all_files() {
                if !f.ends_with(".cs") {
                    continue;
                }
                let text = ctx.read_file(&f).map(|s| s.to_string()).unwrap_or_default();
                if !text.contains("global using static") {
                    continue;
                }
                for m in re!(r"^\s*global\s+using\s+static\s+([\w.]+)\s*;", "gm").captures_iter(&text) {
                    owners.insert(m.text(1).unwrap_or("").rsplit('.').next().unwrap_or("").to_string());
                }
            }
        } else {
            owners = csharp_project_static_usings(&posix_dirname(dir), ctx).iter().cloned().collect();
        }
        for (_, text) in csproj_entries(ctx, dir) {
            for m in re!(r#"<Using\s+Include\s*=\s*"([\w.]+)"[^>]*\bStatic\s*=\s*"true""#, "gi").captures_iter(&text) {
                owners.insert(m.text(1).unwrap_or("").rsplit('.').next().unwrap_or("").to_string());
            }
        }
        Rc::new(owners)
    })
}

/// A file's namespaces, the namespaces it imports (explicitly, through `global using`s and
/// through `<Using>` / implicit usings of its project) and its `using Alias = …` aliases.
pub fn csharp_namespace_scope(file: &str, ctx: &Ctx) -> Rc<CsharpNamespaceScope> {
    memoized::<CsharpNamespaceScopeMemo>(ctx, file.to_string(), || {
        let text = strip_comments_for_regex(&ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default(), "java");
        let namespaces: Vec<String> = re!(r"^\s*namespace\s+([\w.]+)", "gm").captures_iter(&text).filter_map(|m| m.text(1).map(String::from)).collect();
        let project = csharp_project_usings(&posix_dirname(file), ctx);
        let mut usings: HashSet<String> = project.usings.clone();
        if !project.project {
            usings.extend(csharp_global_usings(".", ctx).iter().cloned());
        }
        let mut aliases = HashMap::new();
        for m in re!(r"^\s*(?:global\s+)?using\s+(?!static\b)(?:([A-Za-z_]\w*)\s*=\s*)?([\w.]+)\s*;", "gm").captures_iter(&text) {
            let target = m.text(2).unwrap_or("").to_string();
            match m.text(1).filter(|a| !a.is_empty()) {
                Some(alias) => {
                    aliases.insert(alias.to_string(), target);
                }
                None => {
                    usings.insert(target);
                }
            }
        }
        Rc::new(CsharpNamespaceScope { namespaces, usings, aliases })
    })
}

/// The `<Using>` items and implicit usings of a directory's project files and of those above it.
fn csharp_project_usings(dir: &str, ctx: &Ctx) -> Rc<ProjectUsings> {
    memoized::<CsharpProjectUsingsMemo>(ctx, dir.to_string(), || {
        let root = dir == "." || dir.is_empty() || dir == "/";
        let parent = if root { None } else { Some(csharp_project_usings(&posix_dirname(dir), ctx)) };
        let mut usings: HashSet<String> = parent.as_ref().map(|p| p.usings.clone()).unwrap_or_default();
        let mut project = parent.as_ref().is_some_and(|p| p.project);
        for (entry, text) in csproj_entries(ctx, dir) {
            if re!(r"\.csproj$", "i").is_match(&entry) && !project {
                project = true;
                usings.extend(csharp_global_usings(if root { "." } else { dir }, ctx).iter().cloned());
            }
            for m in re!(r#"<Using\s+Include\s*=\s*"([\w.]+)"(?![^>]*\bStatic\s*=\s*"true")[^>]*>"#, "gi").captures_iter(&text) {
                usings.insert(m.text(1).unwrap_or("").to_string());
            }
            if re!(r"<ImplicitUsings>\s*(?:enable|true)\s*</ImplicitUsings>", "i").is_match(&text) {
                usings.extend(CSHARP_IMPLICIT_USINGS.iter().map(|s| s.to_string()));
            }
        }
        Rc::new(ProjectUsings { usings, project })
    })
}

/// The `global using X;` namespaces declared in the files under a directory.
fn csharp_global_usings(dir: &str, ctx: &Ctx) -> Rc<HashSet<String>> {
    memoized::<CsharpGlobalUsingsMemo>(ctx, dir.to_string(), || {
        let mut usings = HashSet::new();
        let prefix = if dir == "." { String::new() } else { format!("{dir}/") };
        for f in ctx.get_all_files() {
            if !f.ends_with(".cs") || !f.starts_with(&prefix) || !ctx.file_contains(&f, "global using") {
                continue;
            }
            let text = ctx.read_file(&f).map(|s| s.to_string()).unwrap_or_default();
            for m in re!(r"^\s*global\s+using\s+(?!static\b)([\w.]+)\s*;", "gm").captures_iter(&text) {
                usings.insert(m.text(1).unwrap_or("").to_string());
            }
        }
        Rc::new(usings)
    })
}

/// Where `text` goes on past the C# attribute lists that open at `from`.
fn csharp_past_attributes(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut at = from;
    loop {
        loop {
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            if at + 1 < bytes.len() && bytes[at] == b'/' && bytes[at + 1] == b'/' {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
                continue;
            }
            if at + 1 < bytes.len() && bytes[at] == b'/' && bytes[at + 1] == b'*' {
                at += 2;
                while at + 1 < bytes.len() && !(bytes[at] == b'*' && bytes[at + 1] == b'/') {
                    at += 1;
                }
                at = (at + 2).min(bytes.len());
                continue;
            }
            if at < bytes.len() && bytes[at] == b'#' {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
                continue;
            }
            break;
        }
        if at >= bytes.len() || bytes[at] != b'[' {
            return at;
        }
        let mut depth = 0i32;
        while at < bytes.len() {
            let c = bytes[at];
            if c == b'"' || c == b'\'' {
                let quote = c;
                at += 1;
                while at < bytes.len() {
                    if bytes[at] == b'\\' && quote == b'"' {
                        at += 2;
                        continue;
                    }
                    if bytes[at] == quote {
                        if quote == b'"' && bytes.get(at + 1) == Some(&b'"') {
                            at += 2;
                            continue;
                        }
                        at += 1;
                        break;
                    }
                    at += 1;
                }
                continue;
            }
            if c == b'[' {
                depth += 1;
            } else if c == b']' {
                depth -= 1;
                if depth == 0 {
                    at += 1;
                    break;
                }
            }
            at += 1;
        }
        if depth > 0 {
            return at;
        }
    }
}

/// A C# declaration's source from past its attributes: its node starts at them, so its first
/// line may be `[MethodImpl(…)]`, and more of them may follow.
fn csharp_declaration_source(node: &Node, ctx: &Ctx) -> String {
    let lines = lines_of(ctx, &node.file_path);
    let source = js_slice(&lines, node.start_line as i64 - 1, node.end_line as i64).join("\n");
    let at = csharp_past_attributes(&source, 0);
    source[at..].to_string()
}

memo_map!(CsharpTypeArityMemo, String, usize);

/// How many type parameters a C# type declares: `class Cache<K, V>` 2, `class List` 0.
fn csharp_declared_arity(t: &Node, ctx: &Ctx) -> usize {
    memoized::<CsharpTypeArityMemo>(ctx, t.id.clone(), || {
        if t.kind == NodeKind::Component {
            return lines_of(ctx, &t.file_path).iter().filter(|l| re!(r"^\s*@typeparam\b").is_match(l)).count();
        }
        // The first `class Name` is the declaration; a later one is a comment or a string.
        let pattern = format!(
            r"\b(?:class|struct|interface|record|enum)\s+(?:(?:class|struct)\s+)?{}\b(?:\s*<([^<>]*)>)?",
            escape_regex(&t.name)
        );
        let source = csharp_declaration_source(t, ctx);
        let params = Re::cached(&pattern, "").captures(&source).and_then(|c| c.text(1));
        params.map_or(0, |p| p.split(',').count())
    })
}

/// How many type arguments the C# type named at `r` is written with: 2 for
/// `Cache<string, List<int>>`, 0 for none, `None` when the list doesn't close on its line.
fn csharp_written_arity(r: &UnresolvedRef, ctx: &Ctx) -> Option<usize> {
    let name = r.reference_name.rsplit('.').next().unwrap_or("");
    let lines = lines_of(ctx, &r.file_path);
    let line = lines.get(r.line as usize - 1).cloned().unwrap_or_default();
    let chars: Vec<char> = line.chars().collect();
    let name_chars: Vec<char> = name.chars().collect();
    let start = (r.column as usize).min(chars.len());
    if name_chars.is_empty() {
        return Some(0);
    }
    let at = (start..=chars.len().saturating_sub(name_chars.len()))
        .find(|&i| chars[i..i + name_chars.len()] == name_chars[..]);
    let Some(at) = at else { return Some(0) };
    let mut i = at + name_chars.len();
    while chars.get(i) == Some(&' ') {
        i += 1;
    }
    if chars.get(i) != Some(&'<') {
        return Some(0);
    }
    let mut depth = 0i32;
    let mut args = 1usize;
    while i < chars.len() {
        match chars[i] {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(args);
                }
            }
            ',' if depth == 1 => args += 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether a C# type can be what `r` names, by type arguments: a name written with them means a
/// type declaring as many. `new List<CatalogBrand>()` is the BCL's `List<T>`, not the Blazor page
/// `List` around it, whose namespace would win for a bare `List`.
pub fn csharp_type_arity_fits(t: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if !(r.is_kind(EdgeKind::References) || r.is_kind(EdgeKind::Instantiates)) {
        return true;
    }
    if !(is_csharp_type_kind(t.kind) || (t.kind == NodeKind::Component && t.language == Language::Razor)) {
        return true;
    }
    let written = csharp_written_arity(r, ctx);
    match written {
        Some(n) if n > 0 => n == csharp_declared_arity(t, ctx),
        _ => true,
    }
}

/// A first parameter past its attributes, written `this`: `this T x`, `ref this int x`.
const CSHARP_THIS_PARAMETER: &str = r"^(?:(?:ref|in|scoped|readonly)\s+)*this\s";

memo_map!(CsharpExtensionMethodsMemo, String, bool);

/// Whether a C# method is an extension method: its first parameter is written `this T x`. The
/// list is found from the method's name, since attributes may stand above the name, the return
/// type may be a tuple, and the list may wrap.
pub fn is_csharp_extension_method(method: &Node, ctx: &Ctx) -> bool {
    if method.language != Language::CSharp {
        return false;
    }
    memoized::<CsharpExtensionMethodsMemo>(ctx, method.id.clone(), || {
        let source = csharp_declaration_source(method, ctx);
        let pattern = format!(r"\b{}\s*(?:<[^()]*>\s*)?\(", escape_regex(&method.name));
        let Some(list) = Re::cached(&pattern, "").captures(&source).and_then(|c| c.get(0)) else { return false };
        let at = csharp_past_attributes(&source, list.start() + list.as_str().len());
        Re::cached(CSHARP_THIS_PARAMETER, "").is_match(&source[at..])
    })
}

/// A C# parameter as a call binds to it: its name, how an argument is passed (`out`, `ref`, `in`,
/// `ref readonly`, empty by value), whether it has a default, whether it is `params`.
#[derive(Clone)]
pub struct CsharpParameter {
    name: String,
    passing: String,
    optional: bool,
    variadic: bool,
}

memo_map!(CsharpParametersMemo, String, Option<Rc<Vec<CsharpParameter>>>);

/// A C# method's parameters, `this` among them, read past their attributes; `None` when the list
/// can't be read.
fn csharp_parameters(method: &Node, ctx: &Ctx) -> Option<Rc<Vec<CsharpParameter>>> {
    memoized::<CsharpParametersMemo>(ctx, method.id.clone(), || {
        let source = csharp_declaration_source(method, ctx);
        let list = cpp_paren_list_in(&source, 0, &method.name)?;
        if list.trim().is_empty() {
            return Some(Rc::new(Vec::new()));
        }
        let params = split_cpp_top_level(&cpp_without_comments(&list))
            .iter()
            .map(|p| {
                let past = &p[csharp_past_attributes(p, 0)..];
                let lead = re!(r"^(?:this\s+)?(?:scoped\s+)?").find(past).map_or(0, |m| m.end());
                let written = &past[lead..];
                let passing = re!(r"^(ref\s+readonly|out|ref|in)\s")
                    .captures(written)
                    .and_then(|c| c.text(1).map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")))
                    .unwrap_or_default();
                let head = written.split('=').next().unwrap_or("").trim();
                let name = re!(r"([A-Za-z_]\w*)$").captures(head).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
                CsharpParameter { name, passing, optional: written.contains('='), variadic: re!(r"^params\s").is_match(written) }
            })
            .collect();
        Some(Rc::new(params))
    })
}

/// How a C# argument is passed, as written at the call site: `out var x` → out, `ref x` → ref,
/// `in x` → in, empty by value.
fn csharp_argument_passing(arg: &str) -> &str {
    re!(r"^(out|ref|in)\s").captures(arg).and_then(|c| c.text(1)).unwrap_or("")
}

/// Whether a C# call's arguments can bind to `params`: as many as it takes (defaults and a `params`
/// array aside), each passed the way its parameter declares (`out` to `out`, `ref` to `ref`, a plain
/// value to neither). A named argument (`separator: out var s`) binds by its name.
fn csharp_arguments_fit(params: &[CsharpParameter], args: &[String]) -> bool {
    let variadic = params.last().is_some_and(|p| p.variadic);
    let required = params.iter().filter(|p| !p.optional && !p.variadic).count();
    if args.len() < required || (!variadic && args.len() > params.len()) {
        return false;
    }
    args.iter().enumerate().all(|(i, arg)| {
        let named = re!(r"^([A-Za-z_]\w*)\s*:(?!:)\s*").captures(arg);
        let (param, value) = match &named {
            Some(c) => {
                let label = c.text(1).unwrap_or("");
                let skip = c.get(0).map_or(0, |m| m.end());
                (params.iter().find(|p| p.name == label), &arg[skip..])
            }
            None => (params.get(i.min(params.len().saturating_sub(1))), arg.as_str()),
        };
        let Some(param) = param else { return false };
        let passing = if param.variadic { "" } else { param.passing.as_str() };
        match csharp_argument_passing(value) {
            "out" => passing == "out",
            "ref" => passing == "ref" || passing == "ref readonly",
            "in" => passing == "in" || passing == "ref readonly",
            _ => passing != "out" && passing != "ref",
        }
    })
}

/// Of a C# extension method's overloads — its class's methods of its name — the one a call can bind
/// to. The `this` parameter is the receiver of `path.NormalizePath('/')`, not an argument, so that
/// call takes the overload with one parameter past it; through the class or bare inside it
/// (`PathExtensions.NormalizePath(path, '/')`) the receiver is the first argument. Then an `out` or
/// `ref` at the call site picks the overload that declares it. `Undefined` when `picked` is no such
/// method or the call can't be read; `Null` when no overload fits, or several do and `picked` is
/// none of them. Of several that fit, `picked` stays: the arguments say nothing more.
pub fn csharp_extension_overload(picked: &Node, r: &UnresolvedRef, ctx: &Ctx) -> Tri<NodeRef> {
    if picked.language != Language::CSharp || picked.kind != NodeKind::Method || !r.is_kind(EdgeKind::Calls) {
        return Tri::Undefined;
    }
    let owner = picked.qualified_name.rfind("::").map_or("", |i| &picked.qualified_name[..i]);
    let overloads: Vec<NodeRef> = ctx
        .get_nodes_in_file_named(&picked.file_path, &picked.name)
        .into_iter()
        .filter(|n| n.kind == NodeKind::Method && n.qualified_name == picked.qualified_name)
        .collect();
    if overloads.len() < 2 || !is_csharp_extension_method(picked, ctx) {
        return Tri::Undefined;
    }
    // The receiver is written before the name, unless it is the class itself.
    let owner_last = owner.rsplit([':', '.']).next().unwrap_or("");
    let through_value = match r.reference_name.rfind('.') {
        Some(cut) if cut > 0 => r.reference_name[..cut].rsplit('.').next().unwrap_or("") != owner_last,
        _ => false,
    };
    let pool: Vec<&NodeRef> = overloads.iter().filter(|n| !through_value || is_csharp_extension_method(n, ctx)).collect();
    let Some(list) = cpp_paren_list_after(&r.file_path, r.line, r.column, &picked.name, ctx) else { return Tri::Undefined };
    let args: Vec<String> = if list.trim().is_empty() { Vec::new() } else { split_cpp_top_level(&cpp_without_comments(&list)) };
    let mut fitting: Vec<&NodeRef> = Vec::new();
    for n in pool {
        let Some(params) = csharp_parameters(n, ctx) else { return Tri::Undefined };
        let own = if through_value { &params[params.len().min(1)..] } else { &params[..] };
        if csharp_arguments_fit(own, &args) {
            fitting.push(n);
        }
    }
    if fitting.len() == 1 {
        return Tri::Value(Rc::clone(fitting[0]));
    }
    match fitting.into_iter().find(|n| n.id == picked.id) {
        Some(n) => Tri::Value(Rc::clone(n)),
        None => Tri::Null,
    }
}

/// Whether a C# extension method calls itself on an element a lambda of its body receives:
/// serilog's `sequence.Elements.Select(e => e.LiteralValue())` inside
/// `LiteralValue(this LogEventPropertyValue @this)` walks a value's children.
pub fn is_csharp_extension_element_call(method: &Node, receiver: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if !is_csharp_extension_method(method, ctx) {
        return false;
    }
    let lines = lines_of(ctx, &r.file_path);
    let start = (method.start_line as usize).saturating_sub(1).min(lines.len());
    let end = (r.line as usize).saturating_sub(1).min(lines.len());
    let mut parts: Vec<String> = lines[start.min(end)..end].to_vec();
    if let Some(line) = lines.get(end) {
        parts.push(before_col(line, r.column).to_string());
    }
    let before = parts.join("\n");
    let pattern = format!(r"(?:^|[^\w.])\(?{}\)?\s*=>", escape_regex(receiver));
    Re::cached(&pattern, "").is_match(&before)
}

/// A C# type is nameable from a file in its namespace (or below it), or one that `using`s the
/// namespace; an alias names exactly its target.
pub fn is_csharp_type_visible(n: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(cut) = n.qualified_name.find("::") else { return true };
    let ns = &n.qualified_name[..cut];
    let scope = csharp_namespace_scope(&r.file_path, ctx);
    if let Some(aliased) = scope.aliases.get(&r.reference_name) {
        return *aliased == format!("{ns}.{}", n.qualified_name[cut + 2..].replace("::", "."));
    }
    if scope.namespaces.iter().any(|own| own == ns || own.starts_with(&format!("{ns}."))) {
        return true;
    }
    scope.usings.contains(ns)
}

/// A nested type is named bare only inside its owner, a type nested in it, or a subtype of it.
pub fn is_csharp_nested_type_in_scope(n: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(cut) = n.qualified_name.rfind("::") else { return true };
    let owner = &n.qualified_name[..cut];
    let Some(owner_type) = ctx.get_nodes_in_file(&n.file_path).iter().find(|p| is_csharp_type_kind(p.kind) && p.qualified_name == owner).cloned() else { return true };
    let enclosing: Vec<NodeRef> = ctx.get_nodes_in_file(&r.file_path).iter().filter(|p| is_csharp_type_kind(p.kind) && p.start_line <= r.line && p.end_line >= r.line).cloned().collect();
    if enclosing.iter().any(|p| p.qualified_name == owner || p.qualified_name.starts_with(&format!("{owner}::"))) {
        return true;
    }
    enclosing.iter().any(|p| csharp_ancestor_names(&p.qualified_name, ctx).borrow().contains(&owner_type.name))
}

/// C#'s keyword types and the .NET type each one names.
const CSHARP_KEYWORD_TYPES: [(&str, &str); 17] = [
    ("string", "String"),
    ("object", "Object"),
    ("bool", "Boolean"),
    ("char", "Char"),
    ("byte", "Byte"),
    ("sbyte", "SByte"),
    ("short", "Int16"),
    ("ushort", "UInt16"),
    ("int", "Int32"),
    ("uint", "UInt32"),
    ("long", "Int64"),
    ("ulong", "UInt64"),
    ("nint", "IntPtr"),
    ("nuint", "UIntPtr"),
    ("float", "Single"),
    ("double", "Double"),
    ("decimal", "Decimal"),
];

fn csharp_keyword_type(keyword: &str) -> Option<&'static str> {
    CSHARP_KEYWORD_TYPES.iter().find(|(k, _)| *k == keyword).map(|(_, v)| *v)
}

/// The keyword type of a C# literal: `"hi"` string, `'c'` char, `21` int, `21L` long, `2.5`
/// double, `2.5f` float, `2.5m` decimal, `true` bool.
fn csharp_literal_type(literal: &str) -> Option<&'static str> {
    if literal.starts_with('"') || literal.starts_with('@') {
        return Some("string");
    }
    if literal.starts_with('\'') {
        return Some("char");
    }
    if literal == "true" || literal == "false" {
        return Some("bool");
    }
    let number = literal.to_lowercase().replace('_', "");
    if re!(r"^0x[\da-f]+(?:ul|lu|u|l)?$").is_match(&number) || re!(r"^0b[01]+(?:ul|lu|u|l)?$").is_match(&number) || re!(r"^\d+(?:ul|lu|u|l)?$").is_match(&number) {
        return Some(if number.ends_with("ul") || number.ends_with("lu") {
            "ulong"
        } else if number.ends_with('l') {
            "long"
        } else if number.ends_with('u') {
            "uint"
        } else {
            "int"
        });
    }
    if re!(r"^(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?[fdm]?$").is_match(&number) {
        return Some(if number.ends_with('f') {
            "float"
        } else if number.ends_with('m') {
            "decimal"
        } else {
            "double"
        });
    }
    None
}

/// The type a C# extension method's `this` parameter declares, as its last name without generic
/// arguments, nullability or namespace (`IEnumerable`, `Mailer`, `string`), and whether it is one of
/// the method's own type parameters (`Each<T>(this T item)`). None for an array or a type that
/// can't be read.
/// Public only because its memo type (`memo_map!`) is; the fields stay private.
#[derive(Clone)]
pub struct CsharpExtensionThis {
    ty: String,
    generic: bool,
}

memo_map!(CsharpExtensionThisMemo, String, Option<CsharpExtensionThis>);
memo_map!(CsharpFileBasenamesMemo, (), Rc<HashSet<String>>);

fn csharp_extension_this_type(method: &Node, ctx: &Ctx) -> Option<CsharpExtensionThis> {
    memoized::<CsharpExtensionThisMemo>(ctx, method.id.clone(), || {
        let source = csharp_declaration_source(method, ctx);
        let pattern = format!(r"\b{}\s*(?:<([^()]*)>\s*)?\(", escape_regex(&method.name));
        let head = Re::cached(&pattern, "").captures(&source)?;
        let whole = head.get(0)?;
        let at = csharp_past_attributes(&source, whole.start() + whole.as_str().len());
        let param = re!(r"^(?:(?:ref|in|scoped|readonly)\s+)*this\s+(?:(?:ref|in|scoped|readonly)\s+)*((?:global::)?[A-Za-z_][\w.]*)\s*(<[^()]*?>)?\s*(\[[\s,]*\])?\s*\??\s+@?[A-Za-z_]\w*")
            .captures(&source[at..])?;
        if param.text(3).is_some() {
            return None;
        }
        let ty = param.text(1)?.rsplit(['.', ':']).next()?.to_string();
        let generic = param.text(2).is_none() && head.text(1).unwrap_or("").split(',').any(|t| t.trim() == ty);
        Some(CsharpExtensionThis { ty, generic })
    })
}

/// Whether the C# extension method `n` is one a call in `file` can see: its static class's
/// namespace is the global one, one the file is in (or a namespace around that), or one a `using`
/// brings in.
fn is_csharp_extension_visible(n: &Node, file: &str, ctx: &Ctx) -> bool {
    let segments: Vec<&str> = n.qualified_name.split("::").collect();
    if segments.len() < 3 {
        return true;
    }
    let namespace = segments[..segments.len() - 2].join(".");
    let scope = csharp_namespace_scope(file, ctx);
    if scope.usings.contains(&namespace) {
        return true;
    }
    scope.namespaces.iter().any(|ns| *ns == namespace || ns.starts_with(&format!("{namespace}.")))
}

/// The names of the project's `.cs` files, `ILogger.cs`.
fn csharp_file_basenames(ctx: &Ctx) -> Rc<HashSet<String>> {
    memoized::<CsharpFileBasenamesMemo>(ctx, (), || {
        Rc::new(ctx.get_all_files().iter().filter(|f| f.ends_with(".cs")).map(|f| f.rsplit('/').next().unwrap_or_default().to_string()).collect())
    })
}

/// A C# call of a method its receiver's type doesn't declare, on a receiver of known type — a
/// literal (`"hi".Shout()`), or a value its declaration types (`_mailer.Shout()`, `string s;
/// s.Shout()`) — is a call of the extension method whose `this` parameter takes that type
/// (upstream #2906): the type itself first, then a base type or interface the project declares it
/// to derive from, then `object` or a type parameter of the method's own. Of several in the first
/// such group, the one the call's arguments fit. `Null` when the receiver's type is a C# keyword
/// type and no project extension takes it: its methods are .NET's. `Undefined` otherwise, which
/// leaves the call to the strategies after it.
pub fn match_csharp_extension_call(receiver_type: &str, method_name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    let without_args = re!(r"<[\s\S]*>$").replace_first(receiver_type, |_| String::new());
    let bare = without_args.strip_suffix('?').unwrap_or(&without_args).rsplit(['.', ':']).next().unwrap_or("").to_string();
    let keyword = csharp_keyword_type(&bare);
    let mut names: HashSet<String> = HashSet::from([bare.clone(), keyword.map_or_else(|| bare.clone(), str::to_string)]);
    for (k, v) in CSHARP_KEYWORD_TYPES {
        if v == bare {
            names.insert(k.to_string());
        }
    }
    // (An extension calling itself through its own receiver is far rarer than one handing the call
    // to an overload outside the project: jellyfin's `WaitForExitAsync(this Process, TimeSpan)`
    // awaits Process's own.)
    let candidates: Vec<NodeRef> = ctx
        .get_nodes_by_name(method_name)
        .iter()
        .filter(|n| {
            n.language == Language::CSharp
                && n.kind == NodeKind::Method
                && n.id != r.from_node_id
                && is_csharp_extension_method(n, ctx)
                && is_csharp_extension_visible(n, &r.file_path, ctx)
        })
        .cloned()
        .collect();
    let outside = keyword.is_some() || csharp_keyword_type(&bare.to_lowercase()).is_some();
    let none = if outside { Tri::Null } else { Tri::Undefined };
    if candidates.is_empty() {
        return none;
    }
    // A project type the index couldn't read (serilog's `#if`-split ILogger.cs) may declare the
    // method itself, and C# calls a type's own method first.
    let types: Vec<NodeRef> = ctx.get_nodes_by_name(&bare).iter().filter(|t| t.language == Language::CSharp && is_csharp_type_kind(t.kind)).cloned().collect();
    if !outside && types.is_empty() && csharp_file_basenames(ctx).contains(&format!("{bare}.cs")) {
        return Tri::Undefined;
    }
    // The types the receiver's own type derives from, as the project declares them.
    let mut ancestors: HashSet<String> = HashSet::new();
    for t in &types {
        ancestors.extend(csharp_ancestor_names(&t.qualified_name, ctx).borrow().iter().cloned());
    }
    let mut tiers: [Vec<NodeRef>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for n in candidates {
        let Some(this) = csharp_extension_this_type(&n, ctx) else { continue };
        if !this.generic && names.contains(&this.ty) {
            tiers[0].push(n);
        } else if !this.generic && ancestors.contains(&this.ty) {
            tiers[1].push(n);
        } else if this.generic || this.ty == "object" || this.ty == "Object" {
            tiers[2].push(n);
        }
    }
    // The ones the call's arguments fit, past the `this` receiver.
    let args: Option<Vec<String>> = cpp_paren_list_after(&r.file_path, r.line, r.column, method_name, ctx)
        .map(|list| if list.trim().is_empty() { Vec::new() } else { split_cpp_top_level(&cpp_without_comments(&list)) });
    let fits = |n: &NodeRef| match &args {
        None => true,
        Some(args) => csharp_parameters(n, ctx).is_some_and(|params| csharp_arguments_fit(params.get(1..).unwrap_or(&[]), args)),
    };
    let Some(mut tier) = tiers.into_iter().map(|t| t.into_iter().filter(|n| fits(n)).collect::<Vec<_>>()).find(|t| !t.is_empty()) else {
        return none;
    };
    // C# prefers an overload the arguments fill without defaults.
    if let Some(args) = &args {
        if tier.len() > 1 {
            let exact = |n: &NodeRef| {
                csharp_parameters(n, ctx).map_or(0, |p| p.get(1..).unwrap_or(&[]).iter().filter(|p| !p.optional && !p.variadic).count()) == args.len()
            };
            tier.sort_by_key(|n| !exact(n));
        }
    }
    // Overloads of one class are told apart after this (csharp_extension_overload). Copies of one
    // class in several projects share its qualified name (ardalis's three ServiceDefaults
    // `Extensions`): take the caller's own project's, the copy whose directory the calling file
    // shares most of.
    if !tier.iter().all(|n| n.qualified_name == tier[0].qualified_name) {
        return Tri::Undefined;
    }
    let mut pick = &tier[0];
    let mut nearest: i64 = -1;
    for n in &tier {
        let shared = if n.file_path == r.file_path { i64::MAX } else { shared_dir_depth(&r.file_path, &n.file_path) as i64 };
        if shared > nearest {
            nearest = shared;
            pick = n;
        }
    }
    Tri::Value(ResolvedRef::new(r, pick.id.clone(), 0.85, ResolvedBy::InstanceMethod))
}

/// A C# call on a literal — `"hi".Shout()`, `21.Twice()` — is to an extension method that takes the
/// literal's type, or to none of the project's (upstream #2906). `Undefined` for any other ref.
pub fn match_csharp_literal_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if r.language != Language::CSharp || !r.is_kind(EdgeKind::Calls) {
        return Tri::Undefined;
    }
    let Some(m) = re!(r#"^(@?"(?:[^"\\]|\\.|"")*"|'(?:[^'\\]|\\.)+'|\d[\w.]*?|true|false)\.([A-Za-z_]\w*)$"#).captures(&r.reference_name) else {
        return Tri::Undefined;
    };
    let Some(ty) = csharp_literal_type(m.text(1).unwrap_or("")) else { return Tri::Undefined };
    match match_csharp_extension_call(ty, m.text(2).unwrap_or(""), r, ctx) {
        Tri::Value(v) => Tri::Value(v),
        _ => Tri::Null,
    }
}

/// The simple names of everything the type `qn` derives from, transitively (to a depth).
fn csharp_ancestor_names(qn: &str, ctx: &Ctx) -> Rc<RefCell<HashSet<String>>> {
    let memo = ctx.memo::<CsharpAncestorsMemo>();
    if let Some(hit) = memo.lookup(&qn.to_string()) {
        return hit;
    }
    // A walk of its own for every type, memoized only when finished (upstream fab65e9d).
    let mut names: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::from([qn.to_string()]);
    let mut level = vec![qn.to_string()];
    while !level.is_empty() {
        let mut bases: Vec<String> = Vec::new();
        for ty in &level {
            for decl in ctx.get_nodes_by_qualified_name(ty).iter() {
                if decl.language != Language::CSharp || !is_csharp_type_kind(decl.kind) {
                    continue;
                }
                let lines = lines_of(ctx, &decl.file_path);
                let mut header = String::new();
                let mut i = (decl.start_line as usize).saturating_sub(1);
                while i < lines.len().min(decl.start_line as usize + 6) && !header.contains('{') {
                    header.push_str(&lines[i]);
                    header.push(' ');
                    i += 1;
                }
                let before_brace = header.split('{').next().unwrap_or("");
                let before_brace = re!(r"\bwhere\b[\s\S]*$").replace_first(before_brace, |_| String::new());
                let list = re!(r":\s*([^{;]*)").captures(&before_brace).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
                for base in split_cpp_top_level(&list) {
                    if let Some(name) = re!(r"([A-Za-z_]\w*)\s*(?:<.*)?$").captures(base.trim_matches(codegraph_types::jscompat::is_js_space)).and_then(|c| c.text(1).map(String::from)) {
                        if !bases.contains(&name) {
                            bases.push(name);
                        }
                    }
                }
            }
        }
        let mut next: Vec<String> = Vec::new();
        for base in bases {
            for t in ctx.get_nodes_by_name(&base).iter() {
                if t.language != Language::CSharp || !is_csharp_type_kind(t.kind) || !seen.insert(t.qualified_name.clone()) {
                    continue;
                }
                next.push(t.qualified_name.clone());
            }
            names.insert(base);
        }
        level = next;
    }
    let names = Rc::new(RefCell::new(names));
    memo.store(qn.to_string(), Rc::clone(&names));
    names
}

/// The C# contribution to [`super::lang_shape::LangShape`]: a bare call or reference.
pub struct CsharpShape;

impl CsharpShape {
    pub fn of(r: &UnresolvedRef) -> Option<CsharpShape> {
        (r.language == Language::CSharp && (is_calls(r) || is_kind(r, codegraph_types::EdgeKind::References)) && re!(r"^[A-Za-z_]\w*$").is_match(&r.reference_name)).then_some(CsharpShape)
    }
}

impl RefShape for CsharpShape {
    fn excludes(&self, n: &NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
        !is_csharp_member_in_scope(n, r, ctx)
    }
}
