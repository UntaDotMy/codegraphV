//! EventEmitter channels: `x.on('e', handler)` ↔ `y.emit('e')`. Port of upstream's
//! `src/resolution/event-emitter-synthesizer.ts` (ddac1222, their #3362).
//!
//! An emitter calls each listener from inside `emit`, so the function holding an `emit('e')`
//! reaches every handler registered for `'e'` on the same object. Static parsing sees neither half
//! of that hop; this pass synthesizes `dispatcher → handler` (heuristic, `synthesizedBy:
//! event-emitter`, the event, the registration site, and the line of the `emit`).
//!
//! The event name alone pairs too much: two modules that each keep their own emitter and both use
//! `'save'` are two channels, not one (#2973). So a pair needs three things:
//!
//!  - The handler is the function the registration names IN ITS OWN SCOPE: the function reference
//!    the resolver already resolved at that argument, else a function of the registering file,
//!    else the one it imports under that name. Never a namesake elsewhere in the project.
//!  - The `emit` and the `on` are made on what can be the same object. Each receiver gets the
//!    identities the code gives it (see [`receiver_keys`]): the module binding it is, the import it
//!    came from, the class whose instance `this` is or `new C()` made (or a TypeScript or JSDoc type
//!    names), a field of such an instance, a local of one function, or a global like `process`. Two
//!    receivers that both have identities pair when one is shared — classes related by `extends`
//!    count as shared, since a method of the base runs on the subclass's instances. A receiver the
//!    code doesn't tie to anything (an untyped parameter, a call's result) pairs only with another
//!    such receiver in the same file, and never with one that has an identity.
//!  - The event is specific enough: more than `EVENT_FANOUT_CAP` handlers or dispatchers for one
//!    event name project-wide skips it.
//!
//! See docs/design/callback-edge-synthesis.md.

use super::common::*;
use crate::ctx::Ctx;
use crate::import_resolver::resolve_import_path;
use crate::meta;
use crate::synth_utils::is_fn_kind;
use crate::types::{NodeList, NodeRef, ReExport, Tri};
use codegraph_jsre::{escape_regex, re, Caps, Re};
use codegraph_types::{Edge, EdgeKind, Language, Node, NodeKind};
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

/// The languages whose receivers this pass reads: JavaScript's `this`, bindings and imports.
fn is_receiver_language(l: Language) -> bool {
    matches!(l, Language::JavaScript | Language::Jsx | Language::TypeScript | Language::Tsx | Language::Vue | Language::Svelte)
}

/// One object wherever the code runs.
const GLOBAL_OBJECTS: [&str; 5] = ["process", "window", "document", "globalThis", "global"];

/// Types that say nothing about which object a parameter holds.
const GENERIC_TYPES: [&str; 5] = ["EventEmitter", "Emitter", "EventTarget", "Object", "Function"];

/// Words a bare handler name cannot be; `on('e', function (x) {})` reads as `function`.
const NOT_A_NAME: [&str; 9] = ["function", "class", "new", "typeof", "void", "delete", "null", "true", "false"];

/// Node kinds a class-typed receiver can name.
fn is_class_kind(k: NodeKind) -> bool {
    matches!(k, NodeKind::Class | NodeKind::Struct | NodeKind::Component)
}

fn end_of(n: &Node) -> u32 {
    n.end_line.max(n.start_line)
}

fn spans(n: &Node, line: u32) -> bool {
    n.start_line <= line && end_of(n) >= line
}

/// The largest char boundary of `s` at or below `i`.
fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// A pattern with `@N@` standing for the escaped `name`.
fn named(pattern: &str, name: &str, flags: &str) -> std::sync::Arc<Re> {
    Re::cached(&pattern.replace("@N@", &escape_regex(name)), flags)
}

/// A handler, and how it was found.
type Handler = (NodeRef, &'static str);
/// The handlers found on a line by the names they are written with.
type HandlersByName = HashMap<String, Option<Handler>>;
/// The lines of a function, and a name in it.
type NameAt = (u32, u32, String);
/// The lines of a function, a name in it, and the function's comment.
type DocumentedNameAt = (u32, u32, String, String);
/// A line, whether the name there is one of `this`, and the name.
type HandlerKey = (u32, bool, String);

struct FileFacts {
    file: String,
    language: Language,
    content: Rc<str>,
    nodes: NodeList,
    /// Offset of each line's first byte: line n starts at `line_starts[n - 1]`.
    line_starts: Vec<usize>,
    /// name → the offsets of the file's `const|let|var` declarations of it.
    declarations: RefCell<HashMap<String, Rc<Vec<usize>>>>,
    chains: RefCell<HashMap<u32, Rc<Vec<NodeRef>>>>,
    declared: RefCell<HashMap<NameAt, HandlerDeclaration>>,
    bindings: RefCell<HashMap<DocumentedNameAt, Option<LocalBinding>>>,
    handlers: RefCell<HashMap<HandlerKey, Option<Handler>>>,
    sources: RefCell<HashMap<u32, Rc<Vec<String>>>>,
    resolved_at_line: RefCell<HashMap<u32, Rc<HandlersByName>>>,
    resolved_any: RefCell<HashMap<u32, Rc<HandlersByName>>>,
}

struct Site {
    file: String,
    /// Offset of the `.` before `on` / `emit`.
    index: usize,
    line: u32,
    /// The function nodes around the call, innermost first.
    chain: Rc<Vec<NodeRef>>,
    /// The receiver's identities (see [`receiver_keys`]); `None` when the code ties it to nothing.
    keys: Option<Vec<String>>,
}

struct EmitSite {
    site: Site,
    dispatcher: NodeRef,
}

struct OnSite {
    site: Site,
    handler: NodeRef,
    identity: String,
}

/// What one run reads more than once.
#[derive(Default)]
struct Env {
    /// source id → its function references by name (`refName` → edges).
    fn_refs: HashMap<String, Rc<HashMap<String, Vec<Edge>>>>,
    /// method id → the class it belongs to (or none).
    owners: HashMap<String, Option<NodeRef>>,
    /// class id → the classes it extends, transitively.
    ancestors: HashMap<String, Rc<HashSet<String>>>,
    /// `file#name` → the names a module exports that binding under.
    export_names: HashMap<String, Rc<Vec<String>>>,
    /// `class id#field` → the class of what the class stores in that field.
    fields: HashMap<String, Option<NodeRef>>,
    /// node id → its `instantiates` and type `references` edges.
    type_edges: HashMap<String, Rc<Vec<Edge>>>,
}

/// @param ctx: resolution context.
pub fn event_emitter_edges(ctx: &Ctx) -> Vec<Edge> {
    let mut env = Env::default();
    let mut emits_by_event: IndexMap<String, Vec<EmitSite>> = IndexMap::new();
    let mut ons_by_event: IndexMap<String, Vec<OnSite>> = IndexMap::new();

    for file in ctx.get_all_files() {
        let Some(content) = ctx.read_file(&file) else { continue };
        if content.is_empty() {
            continue;
        }
        let has_emit = content.contains(".emit(") || content.contains(".fire(") || content.contains(".dispatchEvent(");
        let has_on = content.contains(".on(") || content.contains(".once(") || content.contains(".addListener(");
        if !has_emit && !has_on {
            continue;
        }
        let facts = file_facts(ctx, &file, content);
        let text = Rc::clone(&facts.content);

        if has_emit {
            for m in re!(r##"\.(?:emit|fire|dispatchEvent)\(\s*['"]([^'"]+)['"]"##, "g").captures_iter(&text) {
                let index = m.get(0).map_or(0, |w| w.start());
                let line = line_at(&facts, index);
                let chain = fn_chain(&facts, line);
                let Some(dispatcher) = chain.first().cloned() else { continue };
                let event = m.text(1).unwrap_or("").to_string();
                emits_by_event.entry(event).or_default().push(EmitSite {
                    site: Site { file: file.clone(), index, line, chain, keys: None },
                    dispatcher,
                });
            }
        }
        if has_on {
            // 1 the event; 2 an inline `function name`, or 3 `this.` and 4 a name.
            let on_re = re!(r##"\.(?:on|once|addListener)\(\s*['"]([^'"]+)['"]\s*,\s*(?:function\s+(\w+)|(this\.)?(\w+))"##, "g");
            for m in on_re.captures_iter(&text) {
                let bare = match m.text(4) {
                    Some(name) if !name.is_empty() => Some(name),
                    _ => None,
                };
                let inline = match m.text(2) {
                    Some(name) if !name.is_empty() => Some(name),
                    _ => None,
                };
                if inline.is_none() && (bare.is_none() || (m.get(3).is_none() && NOT_A_NAME.contains(&bare.unwrap()))) {
                    continue;
                }
                let index = m.get(0).map_or(0, |w| w.start());
                let line = line_at(&facts, index);
                let chain = fn_chain(&facts, line);
                let Some((handler, identity)) = handler_at(ctx, &mut env, &facts, &m, line, &chain) else { continue };
                // A manual mock's function is a handler only test code registers (#2455).
                if crate::ctx::is_manual_mock_hidden_from(&handler.file_path, &file) {
                    continue;
                }
                let event = m.text(1).unwrap_or("").to_string();
                ons_by_event.entry(event).or_default().push(OnSite {
                    site: Site { file: file.clone(), index, line, chain, keys: None },
                    handler,
                    identity: identity.to_string(),
                });
            }
        }
    }

    // The events that can pair. Precision guard: a name with many handlers or dispatchers is a
    // generic one (`error`, `close`, `data`) — too common to pair on, receivers or not.
    let mut channels: Vec<(String, Vec<EmitSite>, Vec<OnSite>)> = Vec::new();
    for (event, emits) in emits_by_event {
        let Some(ons) = ons_by_event.shift_remove(&event) else { continue };
        let dispatchers: HashSet<&str> = emits.iter().map(|e| e.dispatcher.id.as_str()).collect();
        let handlers: HashSet<&str> = ons.iter().map(|o| o.handler.id.as_str()).collect();
        if dispatchers.len() > EVENT_FANOUT_CAP || handlers.len() > EVENT_FANOUT_CAP {
            continue;
        }
        channels.push((event, emits, ons));
    }
    // Each file's receivers, read with the file once.
    let mut facts_by_file: HashMap<String, Option<FileFacts>> = HashMap::new();
    for (_, emits, ons) in &mut channels {
        let sites = emits.iter_mut().map(|e| &mut e.site).chain(ons.iter_mut().map(|o| &mut o.site));
        for site in sites {
            let facts = facts_by_file
                .entry(site.file.clone())
                .or_insert_with(|| ctx.read_file(&site.file).filter(|c| !c.is_empty()).map(|c| file_facts(ctx, &site.file, c)));
            let keys = facts.as_ref().and_then(|f| receiver_keys(ctx, &mut env, f, site));
            site.keys = keys;
        }
    }

    let mut edges: Vec<Edge> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (event, channel_emits, channel_ons) in &channels {
        let emits = first_of_each(channel_emits, emit_key);
        let ons = first_of_each(channel_ons, on_key);
        for e in emits {
            for o in &ons {
                let d = &e.dispatcher.id;
                let h = &o.handler.id;
                if d == h {
                    continue;
                }
                let key = format!("{d}>{h}");
                if !same_object(ctx, &mut env, &e.site, &o.site) {
                    continue;
                }
                if let Some(&had) = seen.get(&key) {
                    if o.identity == "proven" && edges[had].metadata.as_ref().and_then(|m| m.get("fnRefIdentity")).and_then(Value::as_str) != Some("proven") {
                        edges[had].line = Some(e.site.line);
                        if let Some(metadata) = edges[had].metadata.as_mut() {
                            metadata.insert("fnRefIdentity".to_string(), o.identity.as_str().into());
                            metadata.insert("event".to_string(), event.as_str().into());
                            metadata.insert("registeredAt".to_string(), format!("{}:{}", o.site.file, o.site.line).into());
                        }
                    }
                    continue;
                }
                seen.insert(key, edges.len());
                edges.push(calls_edge(
                    d,
                    h,
                    Some(e.site.line),
                    meta! { "synthesizedBy" => "event-emitter", "event" => event.as_str(), "fnRef" => true, "fnRefIdentity" => o.identity.as_str(), "registeredAt" => format!("{}:{}", o.site.file, o.site.line) },
                ));
            }
        }
    }
    edges
}

/// @param items: sites in order; @param key: grouping key.
fn first_of_each<T>(items: &[T], key: fn(&T) -> String) -> Vec<&T> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut first = Vec::new();
    for item in items {
        if seen.insert(key(item)) {
            first.push(item);
        }
    }
    first
}

/// @param keys: receiver identities, or none.
fn keys_signature(keys: &Option<Vec<String>>) -> String {
    match keys {
        Some(keys) => keys.join("\u{1}"),
        None => "\u{0}".to_string(),
    }
}

/// @param e: emit site.
fn emit_key(e: &EmitSite) -> String {
    format!("{}\n{}\n{}", e.dispatcher.id, e.site.file, keys_signature(&e.site.keys))
}

/// @param o: registration site.
fn on_key(o: &OnSite) -> String {
    format!("{}\n{}\n{}\n{}", o.handler.id, o.site.file, keys_signature(&o.site.keys), o.identity)
}

/// @param ctx: resolution context; @param file: file path; @param content: file content.
fn file_facts(ctx: &Ctx, file: &str, content: Rc<str>) -> FileFacts {
    let nodes = ctx.get_nodes_in_file(file);
    let language = nodes.iter().find(|n| n.kind == NodeKind::File).map_or(Language::JavaScript, |n| n.language);
    let mut line_starts = vec![0usize];
    line_starts.extend(content.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    FileFacts {
        file: file.to_string(),
        language,
        content,
        nodes,
        line_starts,
        declarations: RefCell::new(HashMap::new()),
        chains: RefCell::new(HashMap::new()),
        declared: RefCell::new(HashMap::new()),
        bindings: RefCell::new(HashMap::new()),
        handlers: RefCell::new(HashMap::new()),
        sources: RefCell::new(HashMap::new()),
        resolved_at_line: RefCell::new(HashMap::new()),
        resolved_any: RefCell::new(HashMap::new()),
    }
}

/// The 1-based line of byte `index`.
fn line_at(facts: &FileFacts, index: usize) -> u32 {
    facts.line_starts.partition_point(|&s| s <= index).max(1) as u32
}

/// The source of lines `start_line..=end_line`, and the offset it starts at.
fn text_of(facts: &FileFacts, start_line: u32, end_line: u32) -> (&str, usize) {
    let len = facts.content.len();
    let start = (start_line as usize).checked_sub(1).and_then(|i| facts.line_starts.get(i)).copied().unwrap_or(0).min(len);
    let end = facts.line_starts.get(end_line as usize).copied().unwrap_or(len).max(start);
    (&facts.content[start..end], start)
}

fn node_text<'f>(facts: &'f FileFacts, n: &Node) -> (&'f str, usize) {
    text_of(facts, n.start_line, end_of(n))
}

/// The function/method nodes whose lines contain `line`, innermost first, kept by line.
/// @param facts: file facts; @param line: queried line.
fn fn_chain(facts: &FileFacts, line: u32) -> Rc<Vec<NodeRef>> {
    if let Some(chain) = facts.chains.borrow().get(&line) {
        return Rc::clone(chain);
    }
    let mut chain: Vec<NodeRef> = Vec::new();
    for n in facts.nodes.iter() {
        if is_fn_kind(n.kind) && spans(n, line) {
            chain.push(Rc::clone(n));
        }
    }
    chain.sort_by(|a, b| b.start_line.cmp(&a.start_line).then(end_of(a).cmp(&end_of(b))));
    let chain = Rc::new(chain);
    facts.chains.borrow_mut().insert(line, Rc::clone(&chain));
    chain
}

/// @param a: first node; @param b: second node.
fn same_lines(a: &Node, b: &Node) -> bool {
    a.start_line == b.start_line && end_of(a) == end_of(b)
}

/// @param ctx: resolution context; @param env: synthesis cache; @param facts: file facts; @param m: registration match; @param line: registration line; @param chain: enclosing functions.
fn handler_at(ctx: &Ctx, env: &mut Env, facts: &FileFacts, m: &Caps, line: u32, chain: &[NodeRef]) -> Option<Handler> {
    if let Some(inline) = m.text(2) {
        if !inline.is_empty() {
            let end = match m.get(0) {
                Some(w) => w.end(),
                None => 0,
            };
            let name_line = line_at(facts, end - inline.len());
            for n in facts.nodes.iter() {
                if is_fn_kind(n.kind) && n.name == inline && n.start_line == name_line {
                    return Some((Rc::clone(n), "unproven"));
                }
            }
            return None;
        }
    }
    let name = m.text(4)?;
    let via_this = m.get(3).is_some();
    let key = (line, via_this, name.to_string());
    if let Some(handler) = facts.handlers.borrow().get(&key) {
        return handler.clone();
    }
    let handler = named_handler_at(ctx, env, facts, name, via_this, line, chain);
    facts.handlers.borrow_mut().insert(key, handler.clone());
    handler
}

/// @param ctx: resolution context; @param env: synthesis cache; @param facts: file facts; @param name: handler name; @param via_this: written as `this.name`; @param line: registration line; @param chain: enclosing functions.
fn named_handler_at(ctx: &Ctx, env: &mut Env, facts: &FileFacts, name: &str, via_this: bool, line: u32, chain: &[NodeRef]) -> Option<Handler> {
    let ref_name = if via_this { format!("this.{name}") } else { name.to_string() };
    let sources = reference_sources(facts, line, chain);
    if !via_this {
        let mut i = 0;
        while i < chain.len() {
            let func = &chain[i];
            match handler_declaration(facts, func, name) {
                HandlerDeclaration::Bound(method) => return method_or_reference(ctx, env, facts, &method, line, &chain[i..], &sources),
                HandlerDeclaration::Function => {
                    let end = end_of(func);
                    for x in facts.nodes.iter() {
                        if x.kind == NodeKind::Function && x.name == name && x.start_line >= func.start_line && end_of(x) <= end {
                            return Some((Rc::clone(x), "unproven"));
                        }
                    }
                    return None;
                }
                HandlerDeclaration::Other(Some(LocalBinding::Import)) => break,
                HandlerDeclaration::Other(Some(LocalBinding::Field(field))) => {
                    return method_or_reference(ctx, env, facts, &field, line, &chain[i..], &sources)
                }
                HandlerDeclaration::Other(Some(_)) => return None,
                HandlerDeclaration::Other(None) => {
                    while i + 1 < chain.len() && same_lines(&chain[i + 1], func) {
                        i += 1;
                    }
                }
            }
            i += 1;
        }
    }
    if let Some(at_line) = resolved_on_line(ctx, env, facts, line, &sources, &ref_name, true) {
        return Some(at_line);
    }
    let own = if via_this { own_method(ctx, env, facts, name, chain) } else { own_function(facts, name, line, chain) };
    match own {
        Tri::Value(n) => return Some((n, "unproven")),
        Tri::Null => return None,
        Tri::Undefined => {}
    }
    if let Some((n, _)) = resolved_on_line(ctx, env, facts, line, &sources, &ref_name, false) {
        return Some((n, "unproven"));
    }
    if via_this {
        None
    } else {
        match imported_function(ctx, facts, name) {
            Some(n) => Some((n, "unproven")),
            None => None,
        }
    }
}

#[derive(Clone)]
enum HandlerDeclaration {
    Bound(String),
    Function,
    Other(Option<LocalBinding>),
}

/// @param facts: file facts; @param func: enclosing function; @param name: handler name.
fn handler_declaration(facts: &FileFacts, func: &Node, name: &str) -> HandlerDeclaration {
    let key = (func.start_line, end_of(func), name.to_string());
    if let Some(declared) = facts.declared.borrow().get(&key) {
        return declared.clone();
    }
    let (text, _) = node_text(facts, func);
    let bound = named(r"\b(?:const|let|var)\s+@N@\s*=\s*this\.([A-Za-z_$][\w$]*)\.bind\s*\(", name, "").captures(text);
    let declared = if let Some(bound) = bound {
        HandlerDeclaration::Bound(bound.text(1).unwrap_or("").to_string())
    } else if named(
        r"\b(?:const|let|var)\s+@N@\s*=\s*(?:async\s+)?(?:function\b|\([^()]*\)\s*(?::[^=]*)?=>|[\w$]+\s*=>)|\bfunction\s*\*?\s*@N@\s*\(",
        name,
        "",
    )
    .is_match(text)
    {
        HandlerDeclaration::Function
    } else {
        HandlerDeclaration::Other(local_binding_in(facts, func, name, ""))
    };
    facts.declared.borrow_mut().insert(key, declared.clone());
    declared
}

/// @param facts: file facts; @param func: enclosing function; @param name: binding name; @param js_doc: doc comment.
fn local_binding_in(facts: &FileFacts, func: &Node, name: &str, js_doc: &str) -> Option<LocalBinding> {
    let key = (func.start_line, end_of(func), name.to_string(), js_doc.to_string());
    if let Some(binding) = facts.bindings.borrow().get(&key) {
        return binding.clone();
    }
    let binding = local_binding(node_text(facts, func).0, name, js_doc);
    facts.bindings.borrow_mut().insert(key, binding.clone());
    binding
}

/// @param ctx: resolution context; @param env: synthesis cache; @param facts: file facts; @param method: method name; @param line: registration line; @param chain: enclosing functions; @param sources: reference source ids.
fn method_or_reference(ctx: &Ctx, env: &mut Env, facts: &FileFacts, method: &str, line: u32, chain: &[NodeRef], sources: &[String]) -> Option<Handler> {
    match own_method(ctx, env, facts, method, chain) {
        Tri::Value(n) => Some((n, "unproven")),
        _ => match resolved_on_line(ctx, env, facts, line, sources, &format!("this.{method}"), false) {
            Some((n, _)) => Some((n, "unproven")),
            None => None,
        },
    }
}

/// @param ctx: resolution context; @param env: synthesis cache; @param sources: reference source ids; @param ref_name: written reference name; @param only_line: required edge line, if any.
fn resolved_reference(ctx: &Ctx, env: &mut Env, sources: &[String], ref_name: &str, only_line: Option<u32>) -> Option<Handler> {
    let mut accepted = Vec::new();
    for source in sources {
        let refs = fn_refs_of(ctx, env, source);
        if let Some(list) = refs.get(ref_name) {
            for e in list {
                if only_line.is_none() || e.line == only_line {
                    accepted.push(e.clone());
                }
            }
        }
    }
    for r in &accepted {
        if let Some(target) = node(ctx, &r.target) {
            if matches!(target.kind, NodeKind::Function | NodeKind::Method) {
                let identity = if accepted.len() == 1 && r.metadata.as_ref().and_then(|m| m.get("fnRefIdentity")).and_then(Value::as_str) == Some("proven") {
                    "proven"
                } else {
                    "unproven"
                };
                return Some((target, identity));
            }
        }
    }
    None
}

const MANY_SOURCES: usize = 64;

/// @param ctx: resolution context; @param env: synthesis cache; @param facts: file facts; @param line: registration line; @param sources: reference source ids; @param ref_name: written reference name; @param at_line: only references on the line.
fn resolved_on_line(ctx: &Ctx, env: &mut Env, facts: &FileFacts, line: u32, sources: &[String], ref_name: &str, at_line: bool) -> Option<Handler> {
    if sources.len() <= MANY_SOURCES {
        return resolved_reference(ctx, env, sources, ref_name, if at_line { Some(line) } else { None });
    }
    let memo = if at_line { &facts.resolved_at_line } else { &facts.resolved_any };
    if let Some(by_name) = memo.borrow().get(&line) {
        return by_name.get(ref_name).cloned().flatten();
    }
    let mut found: HashMap<String, (usize, Option<(NodeRef, bool)>)> = HashMap::new();
    for source in sources {
        for (name, refs) in fn_refs_of(ctx, env, source).iter() {
            for r in refs.iter() {
                if at_line && r.line != Some(line) {
                    continue;
                }
                let entry = found.entry(name.clone()).or_default();
                entry.0 += 1;
                if entry.1.is_none() {
                    if let Some(target) = node(ctx, &r.target) {
                        if matches!(target.kind, NodeKind::Function | NodeKind::Method) {
                            let proven = match &r.metadata {
                                Some(metadata) => metadata.get("fnRefIdentity").and_then(Value::as_str) == Some("proven"),
                                None => false,
                            };
                            entry.1 = Some((target, proven));
                        }
                    }
                }
            }
        }
    }
    let mut by_name: HashMap<String, Option<Handler>> = HashMap::new();
    for (name, (count, first)) in found {
        let answer = match first {
            Some((target, proven)) => Some((target, if count == 1 && proven { "proven" } else { "unproven" })),
            None => None,
        };
        by_name.insert(name, answer);
    }
    let answer = by_name.get(ref_name).cloned().flatten();
    memo.borrow_mut().insert(line, Rc::new(by_name));
    answer
}

/// @param facts: file facts; @param line: queried line; @param chain: enclosing functions.
fn reference_sources(facts: &FileFacts, line: u32, chain: &[NodeRef]) -> Rc<Vec<String>> {
    if let Some(sources) = facts.sources.borrow().get(&line) {
        return Rc::clone(sources);
    }
    let mut ids: Vec<String> = chain.iter().map(|n| n.id.clone()).collect();
    for n in facts.nodes.iter() {
        if n.kind != NodeKind::File && !is_fn_kind(n.kind) && spans(n, line) {
            ids.push(n.id.clone());
        }
    }
    ids.push(format!("file:{}", facts.file));
    let sources = Rc::new(ids);
    facts.sources.borrow_mut().insert(line, Rc::clone(&sources));
    sources
}

fn fn_refs_of(ctx: &Ctx, env: &mut Env, source: &str) -> Rc<HashMap<String, Vec<Edge>>> {
    if let Some(hit) = env.fn_refs.get(source) {
        return Rc::clone(hit);
    }
    let mut by_name: HashMap<String, Vec<Edge>> = HashMap::new();
    for e in outgoing(ctx, source, &[EdgeKind::References]) {
        let meta = e.metadata.as_ref();
        if meta.and_then(|m| m.get("fnRef")) != Some(&Value::Bool(true)) {
            continue;
        }
        let Some(ref_name) = meta.and_then(|m| m.get("refName")).and_then(Value::as_str).map(String::from) else { continue };
        by_name.entry(ref_name).or_default().push(e);
    }
    let by_name = Rc::new(by_name);
    env.fn_refs.insert(source.to_string(), Rc::clone(&by_name));
    by_name
}

/// `this.name`: the method of that name of the class around the registration. `Undefined` when the
/// file has none (it may come from a class elsewhere), `Null` when it can't tell which.
fn own_method(ctx: &Ctx, env: &mut Env, facts: &FileFacts, name: &str, chain: &[NodeRef]) -> Tri<NodeRef> {
    let methods: Vec<NodeRef> = facts.nodes.iter().filter(|n| n.kind == NodeKind::Method && n.name == name).cloned().collect();
    if methods.is_empty() {
        return Tri::Undefined;
    }
    let owner = this_function(facts, chain);
    let cls = owner.and_then(|o| owner_class(ctx, env, &o));
    if let Some(cls) = cls {
        let own: Vec<&NodeRef> = methods.iter().filter(|n| owner_class(ctx, env, n).is_some_and(|c| c.id == cls.id)).collect();
        if own.len() == 1 {
            return Tri::Value(Rc::clone(own[0]));
        }
        // The class's own file has none: an inherited method, which the resolved reference finds.
        if own.is_empty() {
            return Tri::Undefined;
        }
    }
    if methods.len() == 1 {
        Tri::Value(Rc::clone(&methods[0]))
    } else {
        Tri::Null
    }
}

/// A bare name: the file's function of that name in the registration's scope, or `Undefined`.
/// @param facts: file facts; @param name: handler name; @param line: registration line; @param chain: enclosing functions.
fn own_function(facts: &FileFacts, name: &str, line: u32, chain: &[NodeRef]) -> Tri<NodeRef> {
    let local: Vec<&NodeRef> = facts.nodes.iter().filter(|n| n.kind == NodeKind::Function && n.name == name).collect();
    if local.len() <= 1 {
        return local.first().map_or(Tri::Undefined, |n| Tri::Value(Rc::clone(n)));
    }
    let scope = chain.first().map(|n| n.id.as_str());
    let mut in_scope: Vec<&NodeRef> = local
        .into_iter()
        .filter(|n| {
            let around = fn_chain(facts, n.start_line);
            around.iter().find(|f| f.id != n.id).map(|f| f.id.as_str()) == scope
        })
        .collect();
    in_scope.sort_by_key(|n| n.start_line);
    let before = in_scope.iter().rfind(|n| n.start_line <= line);
    match before.or(in_scope.first()) {
        Some(n) => Tri::Value(Rc::clone(n)),
        None => Tri::Null,
    }
}

/// A bare name the file imports: the function the module exports under it.
fn imported_function(ctx: &Ctx, facts: &FileFacts, name: &str) -> Option<NodeRef> {
    let imported = imported_module(ctx, facts, name)?;
    let module = imported.module?;
    let exported: Vec<NodeRef> = ctx
        .get_nodes_in_file(&module)
        .iter()
        .filter(|n| {
            n.kind == NodeKind::Function && if imported.exported == "default" { n.is_exported == Some(true) } else { n.name == imported.exported }
        })
        .cloned()
        .collect();
    (exported.len() == 1).then(|| Rc::clone(&exported[0]))
}

// =============================================================================
// Which object a receiver is
// =============================================================================

/// Can the `emit` and the `on` be made on the same object?
fn same_object(ctx: &Ctx, env: &mut Env, e: &Site, o: &Site) -> bool {
    match (&e.keys, &o.keys) {
        // Neither tied to anything: the old event-name pairing, kept to one file.
        (None, None) => e.file == o.file,
        (Some(ke), Some(ko)) => ke.iter().any(|a| ko.iter().any(|b| keys_match(ctx, env, a, b))),
        _ => false,
    }
}

fn keys_match(ctx: &Ctx, env: &mut Env, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if let (Some(ca), Some(cb)) = (a.strip_prefix("obj:"), b.strip_prefix("obj:")) {
        return related(ctx, env, ca, cb);
    }
    if let (Some(fa), Some(fb)) = (a.strip_prefix("field:"), b.strip_prefix("field:")) {
        let (Some(ia), Some(ib)) = (fa.rfind('#'), fb.rfind('#')) else { return false };
        return fa[ia..] == fb[ib..] && related(ctx, env, &fa[..ia], &fb[..ib]);
    }
    false
}

/// One class extends the other, or they are one class.
fn related(ctx: &Ctx, env: &mut Env, a: &str, b: &str) -> bool {
    a == b || ancestors_of(ctx, env, a).contains(b) || ancestors_of(ctx, env, b).contains(a)
}

fn ancestors_of(ctx: &Ctx, env: &mut Env, id: &str) -> Rc<HashSet<String>> {
    if let Some(hit) = env.ancestors.get(id) {
        return Rc::clone(hit);
    }
    let mut out: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::from([id.to_string()]);
    let mut depth = 0;
    while depth < 16 {
        let Some(next) = queue.pop_front() else { break };
        for p in ctx.get_superclass_nodes(&next).iter() {
            if out.contains(&p.id) || p.id == id {
                continue;
            }
            out.insert(p.id.clone());
            queue.push_back(p.id.clone());
        }
        depth += 1;
    }
    let out = Rc::new(out);
    env.ancestors.insert(id.to_string(), Rc::clone(&out));
    out
}

/// The identities of the receiver of the call at `site`, or `None` when the code ties it to nothing:
///  - `obj:<class id>` — `this` in a method of the class, or a binding made by `new C()` / typed `C`;
///  - `field:<class id>#<path>` — `this.<path>` in a method of the class, or the same path on a
///    `new C()` binding;
///  - `bind:<file>#<name>` — a module-level binding of the file;
///  - `mod:<file>#<export>` — what a module exports: the binding of its own that it exports, or an
///    import of it;
///  - `pkg:<specifier>#<export>` — an import from a package;
///  - `local:<scope>#<path>` — a local of one function (or anonymous callback) that no class types;
///  - `global:<path>` — `process`, `window`, …
///
/// A parameter typed with a class outside the project gets none (`[]`): it is a known object, but
/// no project emitter.
fn receiver_keys(ctx: &Ctx, env: &mut Env, facts: &FileFacts, site: &Site) -> Option<Vec<String>> {
    if !is_receiver_language(facts.language) {
        return None;
    }
    let path = receiver_path_at(&facts.content, site.index)?;
    let mut segs = path.split('.');
    let first = segs.next().unwrap_or("");
    let head = if first == "super" { "this" } else { first };
    let tail = segs.collect::<Vec<_>>().join(".");
    if head == "this" {
        return this_keys(ctx, env, facts, site.index, &site.chain, &tail, true);
    }
    binding_keys(ctx, env, facts, site, head, &tail)
}

/// The plain path a call is made on (`emitter`, `this.bus`, `server.events`), or `None` for anything
/// else.
fn receiver_path_at(src: &str, dot: usize) -> Option<String> {
    let bytes = src.as_bytes();
    let mut end = dot;
    if end > 0 && bytes[end - 1] == b'?' {
        end -= 1; // `emitter?.emit(`
    }
    let mut i = end;
    while i > 0 && matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r') {
        i -= 1; // `emitter\n  .on(`
    }
    let stop = i;
    while i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'_' | b'$' | b'#' | b'.' | b'?')) {
        i -= 1;
    }
    let path = src[i..stop].replace("?.", ".");
    // The tail of a call or an index (`make().on(`, `list[0].on(`) is no plain path.
    re!(r"^[A-Za-z_$#][\w$#]*(?:\.[A-Za-z_$#][\w$#]*)*$").is_match(&path).then_some(path)
}

/// The identities of `this` (`tail` empty) or `this.<tail>` in the innermost of `chain`.
/// `at_site`: the call itself is the one read, so an anonymous `function` around it — which
/// rebinds `this` — is looked for.
fn this_keys(ctx: &Ctx, env: &mut Env, facts: &FileFacts, index: usize, chain: &[NodeRef], tail: &str, at_site: bool) -> Option<Vec<String>> {
    let func = this_function(facts, chain)?;
    if at_site && inside_anonymous_function(facts, &func, index) {
        return None;
    }
    let owner = owner_class(ctx, env, &func)?;
    if tail.is_empty() {
        return Some(vec![format!("obj:{}", owner.id)]);
    }
    let mut keys = vec![format!("field:{}#{tail}", owner.id)];
    if !tail.contains('.') {
        if let Some(cls) = field_class(ctx, env, &owner, tail) {
            keys.push(format!("obj:{}", cls.id));
        }
    }
    Some(keys)
}

/// The function whose `this` code in the innermost of `chain` sees: an arrow function has none of
/// its own.
fn this_function(facts: &FileFacts, chain: &[NodeRef]) -> Option<NodeRef> {
    chain.iter().find(|f| f.kind != NodeKind::Function || !is_arrow_function(facts, f)).cloned()
}

/// `const f = (…) => …`: its head, up to the body, holds `=>` and no `function`.
fn is_arrow_function(facts: &FileFacts, func: &Node) -> bool {
    let (text, _) = text_of(facts, func.start_line, func.start_line);
    let head = text.find('{').map_or(text, |b| &text[..b]);
    head.contains("=>") && !re!(r"\bfunction\b").is_match(head)
}

/// The class `func` is a method of.
fn owner_class(ctx: &Ctx, env: &mut Env, func: &Node) -> Option<NodeRef> {
    if func.kind != NodeKind::Method {
        return None;
    }
    if let Some(hit) = env.owners.get(&func.id) {
        return hit.clone();
    }
    let owner = incoming(ctx, &func.id, &[EdgeKind::Contains])
        .into_iter()
        .filter_map(|e| node(ctx, &e.source))
        .find(|n| is_class_kind(n.kind));
    env.owners.insert(func.id.clone(), owner.clone());
    owner
}

/// Whether the call at `index` sits inside an anonymous `function () {…}` within `func` — a callback
/// whose `this` is whatever calls it, not `func`'s. Scans back from the call for the blocks that
/// enclose it; an arrow's block keeps `this`.
fn inside_anonymous_function(facts: &FileFacts, func: &Node, index: usize) -> bool {
    let (text, start) = node_text(facts, func);
    let Some(rel) = index.checked_sub(start) else { return false };
    let Some(body) = text.find('{') else { return false };
    if rel <= body {
        return false;
    }
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = rel.min(bytes.len());
    while i > body + 1 {
        i -= 1;
        match bytes[i] {
            b'}' => depth += 1,
            b'{' if depth > 0 => depth -= 1,
            b'{' => {
                // An unclosed `{` before the call: a block the call is in.
                let head = &text[floor_boundary(text, i.saturating_sub(160))..i];
                if re!(r"\bfunction\b\s*\*?\s*[\w$]*\s*\([^()]*(?:\([^()]*\)[^()]*)*\)\s*$").is_match(head) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// The class of what `owner` keeps in a field: the type its declaration names (`transport: Transport`, as the resolver bound it), else the class a constructor parameter property or a `this.field = new C(…)` names.
/// @param ctx: the resolver's context; @param env: what this pass has read so far; @param owner: the class that keeps it; @param field: the field's name.
fn field_class(ctx: &Ctx, env: &mut Env, owner: &Node, field: &str) -> Option<NodeRef> {
    let memo_key = format!("{}#{field}", owner.id);
    if let Some(hit) = env.fields.get(&memo_key) {
        return hit.clone();
    }
    let mut cls: Option<NodeRef> = None;
    if let Some(content) = ctx.read_file(&owner.file_path).filter(|c| !c.is_empty()) {
        let facts = file_facts(ctx, &owner.file_path, content);
        let declared = facts
            .nodes
            .iter()
            .find(|n| matches!(n.kind, NodeKind::Property | NodeKind::Field) && n.name == field && n.start_line >= owner.start_line && end_of(n) <= end_of(owner))
            .cloned();
        if let Some(declared) = declared {
            cls = class_referenced_at(ctx, env, &owner.file_path, std::slice::from_ref(&declared.id), declared.start_line, None);
        }
        if cls.is_none() {
            let (text, start) = node_text(&facts, owner);
            let m = named(r"\b(?:public|private|protected|readonly)\s+(?:readonly\s+)?@N@\s*[?!]?\s*:\s*([A-Z][\w$]*)", field, "")
                .captures(text)
                .or_else(|| named(r"\bthis\.@N@\s*=\s*[^;\n]*?\bnew\s+([A-Za-z_$][\w$]*)", field, "").captures(text));
            if let Some(m) = m {
                let at = start + m.get(0).map_or(0, |w| w.start());
                cls = class_named(ctx, env, &facts, m.text(1).unwrap_or(""), line_at(&facts, at));
            }
        }
    }
    env.fields.insert(memo_key, cls.clone());
    cls
}

/// The identities of a receiver whose path starts with the binding `name` (then `.tail`).
/// @param ctx: resolution context; @param env: synthesis cache; @param facts: file facts; @param site: call site; @param name: binding name; @param tail: receiver path tail.
fn binding_keys(ctx: &Ctx, env: &mut Env, facts: &FileFacts, site: &Site, name: &str, tail: &str) -> Option<Vec<String>> {
    let mut i = 0;
    while i < site.chain.len() {
        let func = &site.chain[i];
        if let Some(binding) = local_binding_in(facts, func, name, js_doc_before(facts, func)) {
            let start = node_text(facts, func).1;
            return binding_identity(ctx, env, facts, site.index, &site.chain[i..], &func.id, start, binding, name, tail);
        }
        while i + 1 < site.chain.len() && same_lines(&site.chain[i + 1], func) {
            i += 1;
        }
        i += 1;
    }
    if let Some(decl) = anonymous_local(facts, site, name) {
        let line_end = facts.content[decl..].find('\n').map_or(facts.content.len(), |p| decl + p);
        if let Some(binding) = local_binding(&facts.content[decl..line_end], name, "") {
            let scope = format!("{}:{decl}", facts.file);
            return binding_identity(ctx, env, facts, site.index, &[], &scope, decl, binding, name, tail);
        }
    }
    if let Some(keys) = module_keys(ctx, env, facts, name, tail) {
        return Some(keys);
    }
    GLOBAL_OBJECTS.contains(&name).then(|| vec![format!("global:{}", dotted(name, tail))])
}

fn dotted(name: &str, tail: &str) -> String {
    if tail.is_empty() {
        name.to_string()
    } else {
        format!("{name}.{tail}")
    }
}

#[derive(Clone)]
enum LocalBinding {
    This,
    Field(String),
    Import,
    Typed { ty: String, index: usize, param: bool },
    Param,
    Local,
}

/// How `text` (one function's source, `js_doc` its doc comment) binds `name`, when it declares it at
/// all: `const self = this`, `const con = this.connection`, a `require`, a binding made by `new C(…)`
/// or typed `C` (TypeScript, or a JSDoc `@param {C} name`), any other parameter (of the function or
/// of a callback in it) or local.
fn local_binding(text: &str, name: &str, js_doc: &str) -> Option<LocalBinding> {
    if named(r"(?:\b(?:const|let|var)\s+|[,(]\s*)@N@\s*=\s*this\b(?!\s*[.\[])", name, "").is_match(text) {
        return Some(LocalBinding::This);
    }
    if let Some(alias) = named(r"\b(?:const|let|var)\s+@N@\s*=\s*this\.([A-Za-z_$][\w$]*)\s*(?:[;,)\n]|$)", name, "").captures(text) {
        return Some(LocalBinding::Field(alias.text(1).unwrap_or("").to_string()));
    }
    if named(r"\b(?:const|let|var)\s+(?:@N@\b|\{[^}]*\b@N@\b[^}]*\})\s*=\s*require\s*\(", name, "").is_match(text) {
        return Some(LocalBinding::Import);
    }
    if let Some(made) = named(r"(?<![\w$.])@N@\s*(?::\s*[\w$.<>, ]+)?=\s*(?:await\s+)?new\s+([A-Za-z_$][\w$]*)", name, "").captures(text) {
        let index = made.get(0).map_or(0, |w| w.start());
        return Some(LocalBinding::Typed { ty: made.text(1).unwrap_or("").to_string(), index, param: false });
    }
    if let Some(typed) = named(r"(\b(?:const|let|var)\s+|[(,]\s*)@N@\s*\??\s*:\s*([A-Z][\w$]*)\b(?!\s*[.\[])", name, "").captures(text) {
        let index = typed.get(0).map_or(0, |w| w.start());
        let param = !re!(r"^(?:const|let|var)").is_match(typed.text(1).unwrap_or(""));
        return Some(LocalBinding::Typed { ty: typed.text(2).unwrap_or("").to_string(), index, param });
    }
    if named(r"^[^(]*\([^()]*\b@N@\b[^()]*\)", name, "").is_match(text) {
        // A parameter of the function itself: its doc comment may type it.
        return Some(match named(r"@param\s*\{\s*([A-Z][\w$]*)\s*\}\s*\[?@N@\b", name, "").captures(js_doc) {
            Some(doc) => LocalBinding::Typed { ty: doc.text(1).unwrap_or("").to_string(), index: 0, param: true },
            None => LocalBinding::Param,
        });
    }
    if named(r"(?:\bfunction\b[^(]*|=>\s*|[=(,:]\s*(?:async\s*)?)\([^()]*\b@N@\b[^()]*\)|\b@N@\s*=>", name, "").is_match(text) {
        return Some(LocalBinding::Param);
    }
    if named(r"\b(?:const|let|var)\s+(?:@N@\b|[{\[][^}\]]*\b@N@\b)", name, "").is_match(text) {
        return Some(LocalBinding::Local);
    }
    None
}

/// What a binding a function (`scope`, its source starting at `start`) declares is: `this` or a
/// field of it, an import, an instance of a project class, or a local of that scope. An untyped
/// parameter is tied to nothing; one typed with a class outside the project is a known object no
/// project class makes.
#[allow(clippy::too_many_arguments)]
fn binding_identity(
    ctx: &Ctx,
    env: &mut Env,
    facts: &FileFacts,
    index: usize,
    chain: &[NodeRef],
    scope: &str,
    start: usize,
    binding: LocalBinding,
    name: &str,
    tail: &str,
) -> Option<Vec<String>> {
    match binding {
        LocalBinding::This => this_keys(ctx, env, facts, index, chain, tail, false),
        LocalBinding::Field(field) => {
            let path = if tail.is_empty() { field } else { format!("{field}.{tail}") };
            this_keys(ctx, env, facts, index, chain, &path, false)
        }
        LocalBinding::Import => module_keys(ctx, env, facts, name, tail),
        LocalBinding::Typed { ty, index: at, param } => {
            if let Some(cls) = class_named(ctx, env, facts, &ty, line_at(facts, start + at)) {
                return Some(object_keys(&cls, tail));
            }
            if !param {
                return Some(vec![format!("local:{scope}#{}", dotted(name, tail))]);
            }
            if GENERIC_TYPES.contains(&ty.as_str()) {
                None
            } else {
                Some(Vec::new())
            }
        }
        LocalBinding::Param => None,
        LocalBinding::Local => Some(vec![format!("local:{scope}#{}", dotted(name, tail))]),
    }
}

/// The doc comment right above `func`, or empty.
fn js_doc_before<'f>(facts: &'f FileFacts, func: &Node) -> &'f str {
    let content = &facts.content;
    let start = (func.start_line as usize).checked_sub(1).and_then(|i| facts.line_starts.get(i)).copied().unwrap_or(0).min(content.len());
    let from = floor_boundary(content, start.saturating_sub(4000));
    let before = content[from..start].trim_end();
    if !before.ends_with("*/") {
        return "";
    }
    match before.rfind("/*") {
        Some(open) if before[open..].starts_with("/**") => &before[open..],
        _ => "",
    }
}

/// The offset of the declaration of `name` nearest before the call, when it is a local of an
/// anonymous callback: not a module binding (a node of its own), not inside a named function around
/// something else.
fn anonymous_local(facts: &FileFacts, site: &Site, name: &str) -> Option<usize> {
    let offsets = {
        let mut memo = facts.declarations.borrow_mut();
        Rc::clone(memo.entry(name.to_string()).or_insert_with(|| {
            Rc::new(
                named(r"\b(?:const|let|var)\s+(?:@N@\b|[{\[][^}\]]*\b@N@\b)", name, "g")
                    .captures_iter(&facts.content)
                    .filter_map(|m| m.get(0).map(|w| w.start()))
                    .collect(),
            )
        }))
    };
    let mut found: Option<usize> = None;
    for &offset in offsets.iter() {
        if offset >= site.index {
            break;
        }
        let line = line_at(facts, offset);
        let in_other = facts.nodes.iter().any(|f| is_fn_kind(f.kind) && spans(f, line) && !site.chain.iter().any(|c| c.id == f.id));
        if !in_other {
            found = Some(offset);
        }
    }
    let found = found?;
    let line = line_at(facts, found);
    let module_level = facts.nodes.iter().any(|x| matches!(x.kind, NodeKind::Constant | NodeKind::Variable) && x.name == name && x.start_line == line);
    (!module_level).then_some(found)
}

fn object_keys(cls: &Node, tail: &str) -> Vec<String> {
    if tail.is_empty() {
        vec![format!("obj:{}", cls.id)]
    } else {
        vec![format!("field:{}#{tail}", cls.id)]
    }
}

/// A module-level binding of the file: what it is imported from, or the file's own (and what it
/// exports it as).
fn module_keys(ctx: &Ctx, env: &mut Env, facts: &FileFacts, name: &str, tail: &str) -> Option<Vec<String>> {
    let suffix = if tail.is_empty() { String::new() } else { format!(".{tail}") };
    if let Some(imported) = imported_module(ctx, facts, name) {
        let place = match &imported.module {
            Some(module) => format!("mod:{module}"),
            None => format!("pkg:{}", imported.source),
        };
        return Some(vec![format!("{place}#{}{suffix}", imported.exported)]);
    }
    let decl = facts.nodes.iter().find(|n| {
        matches!(n.kind, NodeKind::Constant | NodeKind::Variable)
            && n.name == name
            && !facts.nodes.iter().any(|f| is_fn_kind(f.kind) && f.start_line < n.start_line && end_of(f) >= n.start_line)
    })?;
    let mut keys = vec![format!("bind:{}#{name}{suffix}", facts.file)];
    for exported in export_names_of(env, facts, name).iter() {
        keys.push(format!("mod:{}#{exported}{suffix}", facts.file));
    }
    let (text, start) = node_text(facts, decl);
    if let Some(made) = named(r"(?<![\w$.])@N@\s*(?::\s*[\w$.<>, ]+)?=\s*(?:await\s+)?new\s+([A-Za-z_$][\w$]*)", name, "").captures(text) {
        let at = start + made.get(0).map_or(0, |w| w.start());
        if let Some(cls) = class_named(ctx, env, facts, made.text(1).unwrap_or(""), line_at(facts, at)) {
            keys.extend(object_keys(&cls, tail));
        }
    }
    Some(keys)
}

struct Imported {
    /// The project file the import names; `None` for a package.
    module: Option<String>,
    source: String,
    exported: String,
}

/// The module `name` is imported from in `facts.file`, and the export the import names.
fn imported_module(ctx: &Ctx, facts: &FileFacts, name: &str) -> Option<Imported> {
    let mappings = ctx.get_import_mappings(&facts.file, facts.language);
    let binding = mappings.iter().find(|m| m.local_name == name)?;
    let module = binding.resolved_path.clone().or_else(|| resolve_import_path(&binding.source, &facts.file, facts.language, ctx));
    let exported = if binding.is_namespace {
        "*".to_string()
    } else if binding.is_default || binding.exported_name == "default" {
        "default".to_string()
    } else {
        binding.exported_name.clone()
    };
    Some(Imported { module, source: binding.source.clone(), exported })
}

/// The names `facts.file` exports its module-level binding `name` under (`default` for
/// `module.exports = name`).
fn export_names_of(env: &mut Env, facts: &FileFacts, name: &str) -> Rc<Vec<String>> {
    let memo_key = format!("{}#{name}", facts.file);
    if let Some(hit) = env.export_names.get(&memo_key) {
        return Rc::clone(hit);
    }
    let src: &str = &facts.content;
    let mut out: IndexSet<String> = IndexSet::new();
    if named(r"\bexport\s+(?:const|let|var)\s+@N@\b", name, "").is_match(src) {
        out.insert(name.to_string());
    }
    if named(r"(?:\bexport\s+default|\bmodule\.exports\s*=)\s*@N@\s*;?\s*$", name, "m").is_match(src) {
        out.insert("default".to_string());
    }
    if named(r"\b@N@\s*=\s*(?:exports\s*=\s*)?module\.exports\s*=", name, "").is_match(src) {
        out.insert("default".to_string());
    }
    for m in named(r"\b(?:module\.)?exports\.([A-Za-z_$][\w$]*)\s*=\s*@N@\s*;?\s*$", name, "gm").captures_iter(src) {
        out.insert(m.text(1).unwrap_or("").to_string());
    }
    for m in re!(r"\bexport\s*\{([^}]*)\}(?!\s*from)|\bmodule\.exports\s*=\s*\{([^}]*)\}", "g").captures_iter(src) {
        let esm = m.get(1).is_some();
        let list = m.text(1).or(m.text(2)).unwrap_or("");
        for part in list.split(',') {
            let spec = part.trim();
            if esm {
                let Some(c) = re!(r"^([\w$]+)(?:\s+as\s+([\w$]+))?$").captures(spec) else { continue };
                if c.text(1) == Some(name) {
                    out.insert(c.text(2).unwrap_or(name).to_string());
                }
            } else {
                let Some(c) = re!(r"^(?:([\w$]+)\s*:\s*)?([\w$]+)$").captures(spec) else { continue };
                if c.text(2) == Some(name) {
                    out.insert(c.text(1).unwrap_or(name).to_string());
                }
            }
        }
    }
    let names = Rc::new(out.into_iter().collect::<Vec<_>>());
    env.export_names.insert(memo_key, Rc::clone(&names));
    names
}

/// The class `name` names in `facts.file` at `line`: the one the resolver bound a `new name(…)`
/// there to, else the file's own, else the one it imports — declared in the module it names, or,
/// behind an index that hands it on (`const { WebSocket } = require('..')`), the project's only
/// class of that name.
fn class_named(ctx: &Ctx, env: &mut Env, facts: &FileFacts, name: &str, line: u32) -> Option<NodeRef> {
    let spanning: Vec<String> = facts.nodes.iter().filter(|n| spans(n, line)).map(|n| n.id.clone()).collect();
    if let Some(bound) = class_referenced_at(ctx, env, &facts.file, &spanning, line, Some(name)) {
        return Some(bound);
    }
    let own: Vec<&NodeRef> = facts.nodes.iter().filter(|n| is_class_kind(n.kind) && n.name == name).collect();
    if !own.is_empty() {
        return (own.len() == 1).then(|| Rc::clone(own[0]));
    }
    let imported = imported_module(ctx, facts, name)?;
    let module = imported.module?;
    match exported_class(ctx, &module, &imported.exported, 0) {
        Tri::Value(n) => return Some(n),
        Tri::Null => return None,
        Tri::Undefined => {}
    }
    // Behind an entry point no source declares (`require('..')`, a workspace package's built
    // `main`): the only class of that name in its package.
    let wanted = if imported.exported == "default" || imported.exported == "*" { name } else { imported.exported.as_str() };
    let pkg = package_dir_of(ctx, &module);
    let prefix = format!("{pkg}/");
    let named_classes: Vec<NodeRef> = ctx
        .get_nodes_by_name(wanted)
        .iter()
        .filter(|n| is_class_kind(n.kind) && is_receiver_language(n.language) && (pkg.is_empty() || n.file_path.starts_with(&prefix)))
        .cloned()
        .collect();
    (named_classes.len() == 1).then(|| Rc::clone(&named_classes[0]))
}

/// The directory of the package.json nearest above `file` (empty for the project root).
fn package_dir_of(ctx: &Ctx, file: &str) -> String {
    let mut dir = &file[..file.rfind('/').unwrap_or(0)];
    while !dir.is_empty() {
        if ctx.file_exists(&format!("{dir}/package.json")) {
            return dir.to_string();
        }
        dir = &dir[..dir.rfind('/').unwrap_or(0)];
    }
    String::new()
}

/// The class `module` exports as `exported`: declared there, or handed on — `export { Server } from
/// './server'`, or imported and exported again (`import { Server } from './server'; export {
/// Server }`). `Undefined` when the trail ends without one, `Null` when it finds several.
fn exported_class(ctx: &Ctx, module: &str, exported: &str, depth: u32) -> Tri<NodeRef> {
    let nodes = ctx.get_nodes_in_file(module);
    let classes: Vec<&NodeRef> = nodes
        .iter()
        .filter(|n| is_class_kind(n.kind) && if exported == "default" { n.is_exported == Some(true) } else { n.name == exported })
        .collect();
    if !classes.is_empty() {
        return if classes.len() == 1 { Tri::Value(Rc::clone(classes[0])) } else { Tri::Null };
    }
    if depth >= 4 || exported == "default" {
        return Tri::Undefined;
    }
    let language = nodes.iter().find(|n| n.kind == NodeKind::File).map_or(Language::TypeScript, |n| n.language);
    let next = |source: &str, name: &str| -> Tri<NodeRef> {
        match resolve_import_path(source, module, language, ctx) {
            Some(file) => exported_class(ctx, &file, name, depth + 1),
            None => Tri::Undefined,
        }
    };
    for re_export in ctx.get_re_exports(module, language).iter() {
        if let ReExport::Named { exported_name, original_name, source } = re_export {
            if exported_name == exported {
                return next(source.as_str(), original_name.as_str());
            }
        }
    }
    let mappings = ctx.get_import_mappings(module, language);
    if let Some(binding) = mappings.iter().find(|m| m.local_name == exported && !m.is_namespace) {
        let name = if binding.is_default { "default" } else { binding.exported_name.as_str() };
        return next(&binding.source, name);
    }
    Tri::Undefined
}

/// The class an `instantiates` or type `references` edge of one of `sources` at `line` of `file`
/// binds (named `name`, when given). Only an edge the resolver bound through an import or to the
/// file's own class: a project-wide guess at a common class name (`Socket`) would tie unrelated
/// objects.
fn class_referenced_at(ctx: &Ctx, env: &mut Env, file: &str, sources: &[String], line: u32, name: Option<&str>) -> Option<NodeRef> {
    for id in sources {
        let edges = match env.type_edges.get(id) {
            Some(hit) => Rc::clone(hit),
            None => {
                let list: Vec<Edge> = outgoing(ctx, id, &[EdgeKind::Instantiates, EdgeKind::References])
                    .into_iter()
                    .filter(|e| e.metadata.as_ref().and_then(|m| m.get("fnRef")) != Some(&Value::Bool(true)))
                    .collect();
                let list = Rc::new(list);
                env.type_edges.insert(id.clone(), Rc::clone(&list));
                list
            }
        };
        for e in edges.iter() {
            if e.line != Some(line) {
                continue;
            }
            let Some(target) = node(ctx, &e.target) else { continue };
            if !is_class_kind(target.kind) || name.is_some_and(|n| target.name != n) {
                continue;
            }
            let by_import = e.metadata.as_ref().and_then(|m| m.get("resolvedBy")).and_then(Value::as_str) == Some("import");
            if by_import || target.file_path == file {
                return Some(target);
            }
        }
    }
    None
}

/// The project files this pass reads for `file` beyond the file itself, so a sync that changes one
/// of them runs it again: the modules the file's imports name, where an imported handler is
/// declared (any language), and, in a JavaScript-family file, the modules those hand an imported
/// class or emitter on from (the trail [`exported_class`] follows). A `package.json` the package
/// fallback of [`class_named`] probes is no indexed file and is not recorded.
pub fn input_modules(ctx: &Ctx, file: &str, content: &str) -> Vec<String> {
    if !re!(r"\.(?:on|once|addListener|emit|fire|dispatchEvent)\(").is_match(content) {
        return Vec::new();
    }
    let Some(language) = language_of(ctx, file) else { return Vec::new() };
    // Only JavaScript-family receivers are read, so only there is a class looked up down a trail.
    let trail = is_receiver_language(language);
    let resolve = |source: &str, from: &str, language: Language| resolve_import_path(source, from, language, ctx);
    let mut found: IndexSet<String> = IndexSet::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    // (module, the name looked up there, depth)
    let mut queue: Vec<(String, String, u32)> = Vec::new();
    for m in ctx.get_import_mappings(file, language).iter() {
        let Some(module) = m.resolved_path.clone().or_else(|| resolve(&m.source, file, language)) else { continue };
        if module == file {
            continue;
        }
        found.insert(module.clone());
        if trail && !m.is_namespace && !m.is_default && m.exported_name != "default" && seen.insert((module.clone(), m.exported_name.clone())) {
            queue.push((module, m.exported_name.clone(), 0));
        }
    }
    // The trail `exported_class` walks for each name: a re-export of it, or an import of it that the
    // module exports again (`import { Server } from './server'; export { Server }`).
    while let Some((module, name, depth)) = queue.pop() {
        if depth >= 4 {
            continue;
        }
        let Some(language) = language_of(ctx, &module) else { continue };
        let mut next: Vec<(String, String)> = Vec::new();
        for r in ctx.get_re_exports(&module, language).iter() {
            let original = match r {
                ReExport::Named { exported_name, original_name, .. } if *exported_name == name => original_name.clone(),
                ReExport::Wildcard { .. } => name.clone(),
                _ => continue,
            };
            if let Some(source) = resolve(r.source(), &module, language) {
                next.push((source, original));
            }
        }
        for m in ctx.get_import_mappings(&module, language).iter() {
            if m.local_name != name || m.is_namespace {
                continue;
            }
            let original = if m.is_default { "default".to_string() } else { m.exported_name.clone() };
            if let Some(source) = m.resolved_path.clone().or_else(|| resolve(&m.source, &module, language)) {
                next.push((source, original));
            }
        }
        for (source, original) in next {
            if source == file {
                continue;
            }
            found.insert(source.clone());
            if original != "default" && seen.insert((source.clone(), original.clone())) {
                queue.push((source, original, depth + 1));
            }
        }
    }
    found.into_iter().collect()
}

fn language_of(ctx: &Ctx, file: &str) -> Option<Language> {
    ctx.get_nodes_in_file(file).iter().find(|n| n.kind == NodeKind::File).map(|n| n.language)
}
