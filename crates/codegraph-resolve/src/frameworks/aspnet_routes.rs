//! ASP.NET attribute routing: the routes a controller's actions serve, read the way ASP.NET Core
//! builds them (upstream #2905; port of `src/resolution/frameworks/aspnet-routes.ts`).
//!
//!  - A controller's templates are its own `[Route]` attributes, each one a template of its own,
//!    or else those of the nearest base class that declares any. One in another file is read once
//!    the whole project is indexed (`inherited_controller_routes` in `csharp.rs`).
//!  - An action's routes come from its `[HttpGet]` … `[HttpOptions]`, `[AcceptVerbs]` and
//!    `[Route]` attributes, in one attribute list or several: a verb attribute with a template is
//!    a route of its own; a `[Route]` takes the verbs of the attributes that name no template (any
//!    verb when none does); verb attributes alone take the controller's template.
//!  - An action template starting with `/` or `~/` stands alone; any other is joined to each of
//!    the controller's templates, and `[controller]`, `[action]` and `[area]` are replaced by the
//!    controller's name without its `Controller` suffix, the action's name (`[ActionName]`, or the
//!    method's without an `Async` suffix) and the controller's `[Area]`.
//!
//! Read from text with comments blanked; a template that is not a string literal
//! (`[HttpGet(Routes.List)]`) gives no route, as before.

use codegraph_jsre::re;
use codegraph_types::jscompat::js_trim;
use std::collections::HashMap;

/// A route an action serves: its verb (`ANY` for every verb), path, and the line of the attribute
/// that declares it.
#[derive(Debug, Clone, PartialEq)]
pub struct AspnetRoute {
    pub method: String,
    pub path: String,
    pub line: u32,
    /// The source length (UTF-16 units) of the `[…]` section that declares it.
    pub length: u32,
    /// The action's method name, which the route references.
    pub handler: String,
    /// Set when the controller declares no template of its own but derives from a class: what the
    /// route needs to be named again once the base's templates are known.
    pub inherit: Option<AspnetInherit>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AspnetInherit {
    pub base: String,
    pub controller: String,
    pub action: String,
    /// The action's own template; None: the controller's.
    pub template: Option<String>,
}

fn verb_attribute(name: &str) -> Option<&'static str> {
    Some(match name {
        "HttpGet" => "GET",
        "HttpPost" => "POST",
        "HttpPut" => "PUT",
        "HttpPatch" => "PATCH",
        "HttpDelete" => "DELETE",
        "HttpHead" => "HEAD",
        "HttpOptions" => "OPTIONS",
        _ => return None,
    })
}

struct CsAttribute {
    /// The attribute's last name segment without an `Attribute` suffix: `HttpGet`, `Route`.
    name: String,
    /// Positional string-literal arguments, unquoted; None for a positional argument that is not one.
    positional: Vec<Option<String>>,
    /// Named arguments (`Name = …`, `template: …`), string literals unquoted, other values as written.
    named: HashMap<String, String>,
    line: u32,
    /// The source length of the `[…]` section it is written in.
    length: u32,
}

struct CsClass {
    name: String,
    /// The first type its base list names, generic arguments and namespace dropped.
    base: Option<String>,
    attributes: Vec<CsAttribute>,
    /// The `{` and `}` of its body.
    open: usize,
    close: usize,
}

struct CsAction {
    method: String,
    attributes: Vec<CsAttribute>,
    /// Where its attributes start.
    at: usize,
}

/// What a C# source declares that attribute routing reads: its classes, and the attributed
/// methods in them.
struct CsScan {
    classes: Vec<CsClass>,
    actions: Vec<CsAction>,
}

/// A template an attribute gives: a literal, none (the controller's), or one that is not a
/// literal and gives no route.
#[derive(Clone, PartialEq)]
enum Template {
    Literal(String),
    Controllers,
    NotLiteral,
}

fn starts_at(s: &[char], at: usize, pat: &str) -> bool {
    pat.chars().enumerate().all(|(k, c)| s.get(at + k) == Some(&c))
}

fn text(s: &[char], from: usize, to: usize) -> String {
    s[from.min(s.len())..to.min(s.len())].iter().collect()
}

fn utf16_units(s: &[char]) -> u32 {
    s.iter().map(|c| c.len_utf16() as u32).sum()
}

/// The index just past the string or char literal that starts at `i` — `"…"`, `@"…"`, `$"…"`,
/// `$@"…"`, a raw `"""…"""`, `'x'` — or `i` when none does.
fn literal_end(s: &[char], i: usize) -> usize {
    let at = |k: usize| s.get(k).copied();
    let mut j = i;
    let mut verbatim = false;
    while matches!(at(j), Some('$' | '@')) {
        if at(j) == Some('@') {
            verbatim = true;
        }
        j += 1;
    }
    if j == i && at(i) == Some('\'') {
        let mut k = i + 1;
        while k < s.len() && s[k] != '\'' && s[k] != '\n' {
            k += if s[k] == '\\' { 2 } else { 1 };
        }
        return if k < s.len() && s[k] == '\'' { k + 1 } else { i + 1 };
    }
    if at(j) != Some('"') {
        return i;
    }
    if starts_at(s, j, "\"\"\"") {
        let mut quotes = 0;
        while at(j + quotes) == Some('"') {
            quotes += 1;
        }
        let close = "\"".repeat(quotes);
        return (j + quotes..s.len()).find(|&p| starts_at(s, p, &close)).map_or(s.len(), |end| end + quotes);
    }
    let mut k = j + 1;
    while k < s.len() {
        let c = s[k];
        if verbatim {
            if c == '"' {
                if at(k + 1) == Some('"') {
                    k += 1;
                } else {
                    return k + 1;
                }
            }
        } else if c == '\\' {
            k += 1;
        } else if c == '"' {
            return k + 1;
        } else if c == '\n' {
            return k;
        }
        k += 1;
    }
    s.len()
}

/// The value of a C# string literal written as `raw`, or None when `raw` is no plain or verbatim
/// literal.
fn string_value(raw: &str) -> Option<String> {
    let t = js_trim(raw);
    if let Some(v) = re!(r#"^@"([\s\S]*)"$"#).captures(t) {
        return Some(v.text(1).unwrap_or("").replace("\"\"", "\""));
    }
    let plain = re!(r#"^"((?:[^"\\\n]|\\.)*)"$"#).captures(t)?;
    let mut out = String::new();
    let mut chars = plain.text(1).unwrap_or("").chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// `s` split at its top-level commas — none inside brackets, parentheses, braces or literals —
/// as the char ranges of its trimmed, non-empty parts.
fn split_top_level(s: &[char]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        let end = literal_end(s, i);
        if end != i {
            i = end;
            continue;
        }
        match s[i] {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push((start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push((start, s.len()));
    parts
        .into_iter()
        .filter_map(|(a, b)| {
            let raw = text(s, a, b);
            let trimmed = js_trim(&raw);
            if trimmed.is_empty() {
                return None;
            }
            let lead = raw[..raw.find(trimmed).unwrap_or(0)].chars().count();
            let from = a + lead;
            Some((from, from + trimmed.chars().count()))
        })
        .collect()
}

/// The attributes of one `[…]` section's inside, `offset` being where the inside starts.
fn parse_section(inside: &[char], line_of: &dyn Fn(usize) -> u32, offset: usize) -> Vec<CsAttribute> {
    let length = utf16_units(inside) + 2;
    // An attribute target (`[return: Foo]`, `[method: Foo]`) is no attribute.
    let inside_text: String = inside.iter().collect();
    let target = re!(r"^\s*[A-Za-z_]\w*\s*:(?!:)").find(&inside_text).map_or(0, |m| m.as_str().chars().count());
    let body = &inside[target..];
    let at = offset + target;
    let mut out = Vec::new();
    for (from, to) in split_top_level(body) {
        let part = text(body, from, to);
        let Some(head) = re!(r"^((?:[A-Za-z_]\w*\s*\.\s*)*[A-Za-z_]\w*)\s*(?:<[^<>()]*>)?\s*(\(([\s\S]*)\))?\s*$").captures(&part) else {
            continue;
        };
        let full: String = head.text(1).unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
        let last = full.rsplit('.').next().unwrap_or("");
        let name = last.strip_suffix("Attribute").filter(|n| !n.is_empty()).unwrap_or(last).to_string();
        let mut positional = Vec::new();
        let mut named = HashMap::new();
        if let Some(args) = head.text(3) {
            let args: Vec<char> = args.chars().collect();
            for (a, b) in split_top_level(&args) {
                let arg = text(&args, a, b);
                if let Some(assigned) = re!(r"^([A-Za-z_]\w*)\s*(?:=(?![=>])|:(?!:))\s*([\s\S]*)$").captures(&arg) {
                    let value = assigned.text(2).unwrap_or("");
                    named.insert(assigned.text(1).unwrap_or("").to_string(), string_value(value).unwrap_or_else(|| js_trim(value).to_string()));
                } else {
                    positional.push(string_value(&arg));
                };
            }
        }
        out.push(CsAttribute { name, positional, named, line: line_of(at + from), length });
    }
    out
}

/// A stack entry for a namespace's `{`, whose members are declarations, as a class body's are.
const NAMESPACE: i64 = -2;
/// Words `class` is followed by in a generic constraint (`where T : class where U : struct`),
/// never a class's name.
const NOT_A_CLASS_NAME: [&str; 7] = ["where", "new", "struct", "class", "unmanaged", "notnull", "default"];

fn class_head(text: &str) -> Option<(String, usize)> {
    let m = re!(r"^\s*(?:(?:public|internal|private|protected|static|sealed|abstract|partial|unsafe|new|file|readonly)\s+)*(?:record\s+)?class\s+([A-Za-z_]\w*)").captures(text)?;
    Some((m.text(1)?.to_string(), m.get(0)?.as_str().chars().count()))
}

/// `class X<T> : Base<T>, IFoo where T : …`: the first type of the base list, read from what
/// follows the class's name up to its `{` or `;`.
fn base_of(s: &[char], from: usize) -> Option<String> {
    let rest = text(s, from, from + 600);
    let list = rest.find(['{', ';']).map_or(rest.as_str(), |brace| &rest[..brace]);
    let base = re!(r"^\s*(?:<[^{};]*?>)?\s*(?:\([^)]*\))?\s*:\s*((?:global::)?[A-Za-z_][\w.]*)").captures(list)?;
    base.text(1)?.rsplit(['.', ':']).next().map(str::to_string)
}

/// One pass over a C# source with its comments blanked: every class with its attributes, base and
/// body, and every method declared directly in a class body (or at the top level) with the
/// attributes written on it.
fn scan_declarations(source: &str) -> CsScan {
    // A preprocessor line can sit between an attribute and what it is on (`#region Actions` before
    // `[HttpGet]`, `#endif` after it) and is neither: blank it, keeping every offset.
    let mut safe: Vec<char> = source.chars().collect();
    let mut line_start = 0;
    while line_start <= safe.len() {
        let end = (line_start..safe.len()).find(|&k| safe[k] == '\n').unwrap_or(safe.len());
        let first = (line_start..end).find(|&k| safe[k] != ' ' && safe[k] != '\t');
        if first.is_some_and(|k| safe[k] == '#') {
            for c in &mut safe[line_start..end] {
                *c = ' ';
            }
        }
        line_start = end + 1;
    }
    let safe = safe;
    let mut line_starts = vec![0usize];
    line_starts.extend(safe.iter().enumerate().filter(|(_, c)| **c == '\n').map(|(i, _)| i + 1));
    let line_of = |offset: usize| -> u32 { line_starts.partition_point(|&s| s <= offset) as u32 };

    let mut classes: Vec<CsClass> = Vec::new();
    let mut actions: Vec<CsAction> = Vec::new();
    // For each open `{`: the class whose body it opens, NAMESPACE for a namespace's, or -1.
    let mut stack: Vec<i64> = Vec::new();
    // A `namespace` keyword read, waiting for its `{` (or the `;` of a file-scoped one).
    let mut namespace_head = false;
    let mut pending: Vec<CsAttribute> = Vec::new();
    let mut pending_at = 0usize;
    // A class head read, waiting for its body's `{`.
    let mut head: Option<(String, Option<String>, Vec<CsAttribute>)> = None;
    // The last non-space character before the current one ('\0': none yet).
    let mut prev = '\0';
    let n = safe.len();
    let mut i = 0;
    while i < n {
        let end = literal_end(&safe, i);
        if end != i {
            prev = '"';
            i = end;
            continue;
        }
        let c = safe[i];
        if matches!(c, ' ' | '\t' | '\r' | '\n') {
            i += 1;
            continue;
        }
        let in_class_body = stack.last().is_none_or(|&top| top >= 0 || top == NAMESPACE);
        if c == '[' && matches!(prev, '\0' | ';' | '{' | '}' | ']') && in_class_body && head.is_none() {
            // An attribute section: read to its `]`.
            let mut depth = 0;
            let mut j = i;
            while j < n {
                let e = literal_end(&safe, j);
                if e != j {
                    j = e;
                    continue;
                }
                if safe[j] == '[' {
                    depth += 1;
                } else if safe[j] == ']' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if j >= n {
                break;
            }
            if pending.is_empty() {
                pending_at = i;
            }
            pending.extend(parse_section(&safe[i + 1..j], &line_of, i + 1));
            prev = ']';
            i = j + 1;
            // What the attributes are on: a class, a method, or something else.
            let after = text(&safe, i, i + 600);
            if let Some((name, len)) = class_head(&after) {
                let base = base_of(&safe, i + len);
                head = Some((name, base, std::mem::take(&mut pending)));
                i += len;
                prev = 'w';
                continue;
            }
            if re!(r"^\s*\[").is_match(&after) {
                continue;
            }
            let method = re!(r"^\s*((?:(?:public|protected|internal|private|static|virtual|override|abstract|sealed|async|new|extern|unsafe|partial|required)\s+)*)[\w<>,\s\[\]?.():]+?\s+([A-Za-z_]\w*)\s*(?:<[^<>(){};=]*(?:<[^<>(){};=]*>[^<>(){};=]*)*>\s*)?\(")
                .captures(&after);
            let attributes = std::mem::take(&mut pending);
            if let Some(m) = method {
                if re!(r"\bpublic\b").is_match(m.text(1).unwrap_or("")) {
                    actions.push(CsAction { method: m.text(2).unwrap_or("").to_string(), attributes, at: pending_at });
                }
            }
            continue;
        }
        let word_start = (c.is_ascii_alphabetic() || c == '_') && !i.checked_sub(1).is_some_and(|p| safe[p].is_ascii_alphanumeric() || safe[p] == '_' || safe[p] == '$');
        if word_start {
            let len = safe[i..(i + 64).min(n)].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').count();
            let word = text(&safe, i, i + len);
            if word == "namespace" {
                namespace_head = true;
            }
            if word == "class" && head.is_none() {
                if let Some((name, clen)) = class_head(&text(&safe, i, i + 200)) {
                    if !NOT_A_CLASS_NAME.contains(&name.as_str()) {
                        let base = base_of(&safe, i + clen);
                        head = Some((name, base, Vec::new()));
                        i += clen;
                        prev = 'w';
                        continue;
                    }
                }
            }
            pending.clear();
            prev = 'w';
            i += len;
            continue;
        }
        if c == '{' {
            if let Some((name, base, attributes)) = head.take() {
                classes.push(CsClass { name, base, attributes, open: i, close: n });
                stack.push(classes.len() as i64 - 1);
            } else {
                stack.push(if namespace_head { NAMESPACE } else { -1 });
            }
            namespace_head = false;
        } else if c == '}' {
            if let Some(top) = stack.pop().filter(|&t| t >= 0) {
                classes[top as usize].close = i;
            }
        } else if c == ';' {
            // `record class X(int A);`: no body. `namespace X;`: the file is its body.
            head = None;
            namespace_head = false;
        }
        if c != ']' {
            pending.clear();
        }
        prev = c;
        i += 1;
    }
    CsScan { classes, actions }
}

/// A string attribute argument that is a template: the first positional one, or the one named
/// `template`.
fn template_of(a: &CsAttribute) -> Template {
    if let Some(t) = a.named.get("template") {
        return Template::Literal(t.clone());
    }
    match a.positional.first() {
        Some(Some(t)) => Template::Literal(t.clone()),
        Some(None) => Template::NotLiteral,
        None => Template::Controllers,
    }
}

struct Selector {
    verbs: Vec<String>,
    template: Template,
    line: u32,
    length: u32,
}

/// The selectors ASP.NET Core makes of an action's attributes
/// (DefaultApplicationModelProvider.CreateSelectors): each its verbs and its template.
fn selectors_of(attributes: &[CsAttribute]) -> Vec<Selector> {
    struct Provider {
        http: bool,
        verbs: Vec<String>,
        template: Template,
        silent: bool,
        line: u32,
        length: u32,
    }
    let unnamed = |a: &CsAttribute| !a.named.contains_key("Name") && !a.named.contains_key("Order");
    let mut providers = Vec::new();
    for a in attributes {
        if let Some(verb) = verb_attribute(&a.name) {
            let template = template_of(a);
            let silent = template == Template::Controllers && unnamed(a);
            providers.push(Provider { http: true, verbs: vec![verb.to_string()], template, silent, line: a.line, length: a.length });
        } else if a.name == "AcceptVerbs" {
            let verbs = a.positional.iter().flatten().filter(|v| !v.is_empty()).map(|v| v.to_uppercase()).collect();
            let template = a.named.get("Route").map_or(Template::Controllers, |r| Template::Literal(r.clone()));
            let silent = template == Template::Controllers && unnamed(a);
            providers.push(Provider { http: true, verbs, template, silent, line: a.line, length: a.length });
        } else if a.name == "Route" {
            providers.push(Provider { http: false, verbs: Vec::new(), template: template_of(a), silent: false, line: a.line, length: a.length });
        }
    }
    let mut silent_verbs: Vec<String> = Vec::new();
    for v in providers.iter().filter(|p| p.silent).flat_map(|p| p.verbs.iter()) {
        if !silent_verbs.contains(v) {
            silent_verbs.push(v.clone());
        }
    }
    let or_any = |verbs: Vec<String>| if verbs.is_empty() { vec!["ANY".to_string()] } else { verbs };
    let mut selectors = Vec::new();
    for p in providers.iter().filter(|p| !p.silent) {
        let verbs = if p.http { p.verbs.clone() } else { silent_verbs.clone() };
        selectors.push(Selector { verbs: or_any(verbs), template: p.template.clone(), line: p.line, length: p.length });
    }
    // Verb attributes with no template take the controller's — unless a `[Route]` took them.
    if let Some(first) = providers.iter().find(|p| p.silent) {
        if providers.iter().filter(|p| !p.silent).all(|p| p.http) {
            selectors.push(Selector { verbs: or_any(silent_verbs), template: Template::Controllers, line: first.line, length: first.length });
        }
    }
    selectors
}

fn trim_slashes(s: &str) -> &str {
    s.trim_start_matches('/').trim_end_matches('/')
}

/// Join two template parts with one `/`.
fn join_template(prefix: &str, sub: &str) -> String {
    [trim_slashes(prefix), trim_slashes(sub)].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}

/// The path an action template and a controller template make: the action's alone when it starts
/// with `/` or `~/`, else the two joined, with the route tokens replaced. Always one leading `/`,
/// no trailing one.
pub fn aspnet_route_path(controller_template: Option<&str>, action_template: Option<&str>, controller: &str, action: &str, area: Option<&str>) -> String {
    let template = match action_template {
        Some(t) if t.starts_with('/') || t.starts_with("~/") => t.strip_prefix('~').unwrap_or(t).to_string(),
        _ => {
            let ct = controller_template.unwrap_or("");
            join_template(ct.strip_prefix('~').unwrap_or(ct), action_template.unwrap_or(""))
        }
    };
    let replaced = re!(r"\[(controller|action|area)\]", "gi").replace_all(&template, |c| {
        Some(match c.text(1).unwrap_or("").to_ascii_lowercase().as_str() {
            "controller" => controller.to_string(),
            "action" => action.to_string(),
            _ => area.map_or_else(|| c.text(0).unwrap_or("").to_string(), str::to_string),
        })
    });
    format!("/{}", trim_slashes(&replaced))
}

/// A controller's name as `[controller]` reads it: its class name without a `Controller` suffix.
fn controller_name(class_name: &str) -> &str {
    class_name.strip_suffix("Controller").filter(|n| !n.is_empty()).unwrap_or(class_name)
}

/// The `[Route]` templates a class declares itself; None entries are templates that are not
/// literals.
fn own_templates(cls: &CsClass) -> Vec<Option<String>> {
    cls.attributes
        .iter()
        .filter(|a| a.name == "Route")
        .map(|a| match template_of(a) {
            Template::Literal(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// The class a position sits in, innermost first; None at the top level.
fn class_at(scan: &CsScan, at: usize) -> Option<&CsClass> {
    let mut found: Option<&CsClass> = None;
    for c in &scan.classes {
        if c.open < at && at < c.close && found.is_none_or(|f| c.open > f.open) {
            found = Some(c);
        }
    }
    found
}

/// The templates a class's routes start from: its own, or the nearest base's in the same file;
/// empty when neither declares any, with the base declared elsewhere to inherit from.
fn class_templates(cls: &CsClass, scan: &CsScan) -> (Vec<Option<String>>, Option<String>) {
    let mut current = Some(cls);
    let mut seen: Vec<&str> = Vec::new();
    while let Some(c) = current {
        if seen.contains(&c.name.as_str()) {
            break;
        }
        seen.push(&c.name);
        let own = own_templates(c);
        if !own.is_empty() {
            return (own, None);
        }
        let Some(base) = &c.base else { return (Vec::new(), None) };
        current = scan.classes.iter().find(|k| &k.name == base);
        if current.is_none() {
            return (Vec::new(), Some(base.clone()));
        }
    }
    (Vec::new(), None)
}

/// The routes ASP.NET attribute routing gives the actions a C# source declares (`safe`: comments
/// blanked).
pub fn aspnet_attribute_routes(safe: &str) -> Vec<AspnetRoute> {
    if !re!(r"\[\s*(?:[A-Za-z_][\w.]*\.)?(?:Http(?:Get|Post|Put|Patch|Delete|Head|Options)|Route|AcceptVerbs)\b").is_match(safe) {
        return Vec::new();
    }
    let scan = scan_declarations(safe);
    let mut routes = Vec::new();
    for action in &scan.actions {
        if action.attributes.iter().any(|a| a.name == "NonAction") {
            continue;
        }
        let selectors = selectors_of(&action.attributes);
        if selectors.is_empty() {
            continue;
        }
        let cls = class_at(&scan, action.at);
        let controller = cls.map_or("", |c| controller_name(&c.name));
        let action_name = action
            .attributes
            .iter()
            .find(|a| a.name == "ActionName")
            .and_then(|a| a.positional.first().cloned().flatten())
            .unwrap_or_else(|| action.method.strip_suffix("Async").filter(|m| !m.is_empty()).unwrap_or(&action.method).to_string());
        let area = cls.and_then(|c| c.attributes.iter().find(|a| a.name == "Area")).and_then(|a| a.positional.first().cloned().flatten());
        let (templates, inherit_from) = cls.map_or((Vec::new(), None), |c| class_templates(c, &scan));
        // Each controller template, or none; a template that is not a literal gives no route.
        let controller_templates: Vec<Option<&str>> = if templates.is_empty() { vec![None] } else { templates.iter().flatten().map(|t| Some(t.as_str())).collect() };
        for selector in &selectors {
            let action_template = match &selector.template {
                Template::NotLiteral => continue,
                Template::Literal(t) => Some(t.as_str()),
                Template::Controllers => None,
            };
            for &ct in &controller_templates {
                let path = aspnet_route_path(ct, action_template, controller, &action_name, area.as_deref());
                for method in &selector.verbs {
                    let inherit = inherit_from.as_ref().filter(|_| templates.is_empty()).map(|base| AspnetInherit {
                        base: base.clone(),
                        controller: controller.to_string(),
                        action: action_name.clone(),
                        template: action_template.map(str::to_string),
                    });
                    routes.push(AspnetRoute { method: method.clone(), path: path.clone(), line: selector.line, length: selector.length, handler: action.method.clone(), inherit });
                }
            }
        }
    }
    routes
}

/// The `[Route]` templates the C# class `name` passes to its subclasses, in a source with comments
/// blanked: its own, or its nearest base's in that file (the second value names a base declared
/// elsewhere). None when the source declares no such class.
pub fn aspnet_declared_templates(safe: &str, name: &str) -> Option<(Vec<String>, Option<String>)> {
    let scan = scan_declarations(safe);
    let cls = scan.classes.iter().find(|c| c.name == name)?;
    let (templates, inherit_from) = class_templates(cls, &scan);
    Some((templates.into_iter().flatten().collect(), inherit_from))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routes(src: &str) -> Vec<String> {
        aspnet_attribute_routes(src).iter().map(|r| format!("{} {} -> {}", r.method, r.path, r.handler)).collect()
    }

    #[test]
    fn tokens_verbs_and_absolute_templates() {
        let src = "[Area(\"Admin\")]\n[Route(\"api/[area]/[controller]\")]\npublic class ItemsController : ControllerBase\n{\n    [HttpGet(\"{id}\")]\n    public IActionResult GetAsync(int id) => Ok();\n\n    [HttpPost]\n    [ActionName(\"Make\")]\n    public IActionResult Create() => Ok();\n\n    [Route(\"~/ping/[action]\")]\n    [HttpGet]\n    [HttpHead]\n    public IActionResult Ping() => Ok();\n\n    [AcceptVerbs(\"get\", \"put\", Route = \"both\")]\n    public IActionResult Both() => Ok();\n\n    [HttpGet(Routes.List)]\n    public IActionResult Listed() => Ok();\n}\n";
        assert_eq!(
            routes(src),
            vec![
                "GET /api/Admin/Items/{id} -> GetAsync",
                "POST /api/Admin/Items -> Create",
                "GET /ping/Ping -> Ping",
                "HEAD /ping/Ping -> Ping",
                "GET /api/Admin/Items/both -> Both",
                "PUT /api/Admin/Items/both -> Both",
            ]
        );
    }

    #[test]
    fn a_base_class_template_is_inherited_or_left_for_post_extract() {
        let src = "[Route(\"[controller]\")]\npublic abstract class BaseApi : ControllerBase { }\n\npublic class AudioController : BaseApi\n{\n    #region Actions\n    [HttpGet(\"{id}/stream\")]\n    public IActionResult Stream(int id) => Ok();\n    #endregion\n}\n\npublic class VideoController : ElsewhereBase\n{\n    [HttpGet]\n    public IActionResult Play() => Ok();\n}\n";
        let all = aspnet_attribute_routes(src);
        assert_eq!(all[0].path, "/Audio/{id}/stream");
        assert_eq!(all[0].inherit, None);
        assert_eq!(all[1].path, "/");
        assert_eq!(
            all[1].inherit,
            Some(AspnetInherit { base: "ElsewhereBase".into(), controller: "Video".into(), action: "Play".into(), template: None })
        );
        assert_eq!(aspnet_declared_templates(src, "AudioController"), Some((vec!["[controller]".to_string()], None)));
    }

    #[test]
    fn paths_and_string_literals() {
        assert_eq!(aspnet_route_path(Some("~/api/"), Some("x/"), "C", "A", None), "/api/x");
        assert_eq!(aspnet_route_path(None, Some("[area]/y"), "C", "A", None), "/[area]/y");
        assert_eq!(string_value(r#"@"a""b""#), Some("a\"b".to_string()));
        assert_eq!(string_value(r#""a\"b""#), Some("a\"b".to_string()));
        assert_eq!(string_value("Routes.List"), None);
    }
}
