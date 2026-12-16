//! P2 exact surface (0.0.17): candidate-filtered, labelled facts for agents
//! and exact-fact evaluation. Only facts the graph already holds are printed;
//! nothing is inferred here. Grammar v3 (compact: the queried symbol is
//! never repeated back, it is in the command the agent just ran):
//!
//! ```text
//! query --exact:  n=0                          absent (status minimum)
//!                 <kind> <path>:<line>         one exact-name definition
//! !exact <class> n=<assertion facts> [truncated=<k>]
//! S <name> <kind> <path>:<line>     SymbolFact (assertion)
//! E <from> -<kind>-> <to>           EdgeFact (assertion)
//! P[<kind>] <a> -> <b> -> <c>       PathFact (assertion)
//! ~<label> ...                      context, NOT an assertion
//! ```
//!
//! Kinds are canonical: class/struct/interface/trait/protocol/enum/
//! type_alias/union assert as `type`, component/route as `function`;
//! non-definition kinds (variable/constant/property/field/...) are
//! `~context`, never assertions. Relations/impact assert one
//! representative `S` per name (non-test definition first, then
//! path/line); other same-name definitions are counted in `~also n=<k>`
//! and remain listable via `query --exact`. `instantiates` asserts as
//! `calls` (a constructor invocation is a call). `~at` lists call-site
//! lines only, never import/reference lines.
//!
//! Non-call relationships, targets and call sites are `~` context so an
//! evaluator never counts them as facts, while the agent still sees them.
//! The default surfaces are unchanged. One exception: a `references`
//! edge the resolver marked `fnRef` with `fnRefIdentity: "proven"` (a
//! function handed on as a value, identity pinned there) is dispatch
//! for this surface only — exact callers/callees/impact/explore follow
//! it and assert it as `calls`. The graph itself is not changed and no
//! `calls` edge is synthesized; an unproven reference stays context.
use crate::render::{impact_data, lookup, relation_data};
use crate::tools::ToolResult;
use codegraph_core::CodeGraph;
use codegraph_types::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn s_line(name: &str, kind: &str, path: &str, line: u64) -> String {
    format!("S {name} {} {path}:{line}", canonical_kind(kind))
}
fn node_s(n: &Node) -> String {
    s_line(&n.name, n.kind.as_str(), &n.file_path, n.start_line as u64)
}
fn value_s(v: &Value) -> String {
    s_line(
        v["name"].as_str().unwrap_or_default(),
        v["kind"].as_str().unwrap_or_default(),
        v["filePath"].as_str().unwrap_or_default(),
        v["startLine"].as_u64().unwrap_or_default(),
    )
}
fn header(class: &str, n: usize, truncated: usize) -> String {
    if truncated > 0 {
        format!("!exact {class} n={n} truncated={truncated}\n")
    } else {
        format!("!exact {class} n={n}\n")
    }
}
/// `~target <kind> <path>:<line>`: the target name is the queried symbol.
fn value_target(v: &Value) -> String {
    format!(
        "~target {} {}:{}",
        canonical_kind(v["kind"].as_str().unwrap_or_default()),
        v["filePath"].as_str().unwrap_or_default(),
        v["startLine"].as_u64().unwrap_or_default()
    )
}
/// `~context <name> <kind> <path>:<line>`: context, not an assertion.
fn value_context(v: &Value) -> String {
    format!(
        "~context {} {} {}:{}",
        v["name"].as_str().unwrap_or_default(),
        canonical_kind(v["kind"].as_str().unwrap_or_default()),
        v["filePath"].as_str().unwrap_or_default(),
        v["startLine"].as_u64().unwrap_or_default()
    )
}
fn is_call_kind(kind: &str) -> bool {
    matches!(kind, "calls" | "instantiates")
}
/// A function handed on as a value with a proven identity: the resolver
/// recorded a `references` edge and marked it `fnRef` plus
/// `fnRefIdentity: "proven"`. Exact traversal follows that existing
/// edge as dispatch; nothing is synthesized.
fn is_fnref_edge(e: &Value) -> bool {
    e["kind"].as_str() == Some("references")
        && e["metadata"]["fnRef"].as_bool() == Some(true)
        && e["metadata"]["fnRefIdentity"].as_str() == Some("proven")
}
fn is_proven_fnref_metadata(metadata: Option<&Metadata>) -> bool {
    metadata.is_some_and(|m| {
        m.get("fnRef").and_then(Value::as_bool) == Some(true)
            && m.get("fnRefIdentity").and_then(Value::as_str) == Some("proven")
    })
}
fn is_dispatch_edge(e: &Value) -> bool {
    is_call_kind(e["kind"].as_str().unwrap_or_default()) || is_fnref_edge(e)
}
/// Container kinds whose contained children share the container's
/// impact depth. Mirrors `is_impact_container` in the graph traversal
/// (`get_impact_radius_bounded`): a class target's methods sit at
/// depth 0, so their callers are depth 1.
fn is_impact_container_kind(kind: &str) -> bool {
    matches!(
        kind,
        "class" | "interface" | "struct" | "union" | "trait" | "protocol" | "module" | "enum"
    )
}
/// Canonical exact kind taxonomy: function / method / type / macro.
fn canonical_kind(kind: &str) -> &str {
    match kind {
        "class" | "struct" | "interface" | "trait" | "protocol" | "enum" | "type_alias"
        | "union" => "type",
        "component" | "route" => "function",
        other => other,
    }
}
fn is_assertion_kind(kind: &str) -> bool {
    matches!(canonical_kind(kind), "function" | "method" | "type" | "macro")
}
/// Edge label asserted in exact facts: instantiating a type is a call.
fn edge_label(kind: &str) -> &str {
    if kind == "instantiates" { "calls" } else { kind }
}
fn is_test_path(path: &str) -> bool {
    path.split('/').any(|seg| {
        matches!(seg, "test" | "tests" | "__tests__" | "spec" | "fixture" | "fixtures")
            || seg.starts_with("test_")
            || seg.contains("_test.")
            || seg.contains(".test.")
            || seg.contains(".spec.")
    })
}
/// Representative rank: non-test first, then path, then line.
fn rep_rank(path: &str, line: u64) -> (bool, &str, u64) {
    (is_test_path(path), path, line)
}

/// `query --exact`: status-minimum exact-name definitions. Absent is the
/// single line `n=0`; present is one `<kind> <path>:<line>` per definition
/// (the name is the queried exact name). No fuzzy search runs at all, so a
/// status check costs one lookup and a handful of tokens.
pub fn query(cg: &CodeGraph, search: &str, _limit: usize, kind: Option<NodeKind>) -> Result<String> {
    let mut exact: Vec<Node> = lookup(cg, search)?
        .into_iter()
        .filter(|n| n.name == search && kind.is_none_or(|k| n.kind == k))
        .collect();
    exact.sort_by(|a, b| (&a.file_path, a.start_line).cmp(&(&b.file_path, b.start_line)));
    exact.dedup_by(|a, b| a.id == b.id);
    if exact.is_empty() {
        return Ok("n=0\n".to_string());
    }
    let mut out = String::new();
    let mut seen: HashSet<String> = HashSet::new();
    for n in &exact {
        // Non-definition kinds are present but not asserted definitions.
        let line = if is_assertion_kind(n.kind.as_str()) {
            format!("{} {}:{}", canonical_kind(n.kind.as_str()), n.file_path, n.start_line)
        } else {
            format!(
                "~context {} {}:{}",
                n.kind.as_str(),
                n.file_path,
                n.start_line
            )
        };
        if seen.insert(line.clone()) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    Ok(out)
}

/// `callers|callees --exact`: caller/callee definition `S` (real definition
/// line, not the call site) plus labelled `E`; call sites are `~at`.
pub fn relations(cg: &CodeGraph, args: &Value, callers: bool) -> Result<ToolResult> {
    let class = if callers { "callers" } else { "callees" };
    let data = relation_data(cg, args, callers)?;
    if data["targets"].as_array().is_none_or(|a| a.is_empty()) {
        return Ok(ToolResult::not_found(header(class, 0, 0).trim_end().to_string()));
    }
    // id -> name, for edge endpoints.
    let mut names: HashMap<String, String> = HashMap::new();
    for def in data["definitions"].as_array().unwrap() {
        for n in def["overloads"].as_array().into_iter().flatten() {
            names.insert(n["id"].as_str().unwrap_or_default().into(), n["name"].as_str().unwrap_or_default().into());
        }
        let rows_key = if callers { "callers" } else { "callees" };
        for row in def[rows_key].as_array().into_iter().flatten() {
            names.insert(row["id"].as_str().unwrap_or_default().into(), row["name"].as_str().unwrap_or_default().into());
        }
    }
    let edges: Vec<&Value> = data["edges"].as_array().into_iter().flatten().collect();
    // Representative definition per asserted name: non-test first, then
    // path/line. Other same-name call-linked definitions are counted in
    // ~also, not asserted as extra S facts.
    let rows_key0 = if callers { "callers" } else { "callees" };
    let mut rep_id: HashMap<String, String> = HashMap::new();
    let mut rep_best: HashMap<String, (bool, String, u64)> = HashMap::new();
    let mut also_ids: HashSet<String> = HashSet::new();
    for def in data["definitions"].as_array().unwrap() {
        let target_ids: HashSet<&str> = def["overloads"].as_array().into_iter().flatten().filter_map(|n| n["id"].as_str()).collect();
        for row in def[rows_key0].as_array().into_iter().flatten() {
            let row_id = row["id"].as_str().unwrap_or_default();
            let call_linked = edges.iter().any(|e| {
                let (src, dst) = (e["source"].as_str().unwrap_or_default(), e["target"].as_str().unwrap_or_default());
                is_dispatch_edge(e)
                    && if callers { src == row_id && target_ids.contains(dst) } else { dst == row_id && target_ids.contains(src) }
            });
            if !call_linked || !is_assertion_kind(row["kind"].as_str().unwrap_or_default()) {
                continue;
            }
            let name = row["name"].as_str().unwrap_or_default().to_string();
            let rank = rep_rank(
                row["filePath"].as_str().unwrap_or_default(),
                row["startLine"].as_u64().unwrap_or_default(),
            );
            let rank = (rank.0, rank.1.to_string(), rank.2);
            match rep_best.get(&name) {
                Some(best) if *best <= rank => {
                    also_ids.insert(row_id.to_string());
                }
                _ => {
                    if let Some(old) = rep_id.insert(name.clone(), row_id.to_string()) {
                        also_ids.insert(old);
                    }
                    also_ids.remove(row_id);
                    rep_best.insert(name, rank);
                }
            }
        }
    }
    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut truncated = 0usize;
    let mut seen_s: HashSet<String> = HashSet::new();
    let mut seen_s_line: HashSet<String> = HashSet::new();
    let mut seen_e: HashSet<String> = HashSet::new();
    for def in data["definitions"].as_array().unwrap() {
        body.push_str(&value_target(&def["definition"]));
        body.push('\n');
        if def["truncated"] == true {
            truncated += (def["total"].as_u64().unwrap_or_default() as usize)
                .saturating_sub(def[if callers { "callers" } else { "callees" }].as_array().map_or(0, |a| a.len()));
        }
        let target_ids: HashSet<&str> = def["overloads"].as_array().into_iter().flatten().filter_map(|n| n["id"].as_str()).collect();
        let rows_key = if callers { "callers" } else { "callees" };
        for row in def[rows_key].as_array().into_iter().flatten() {
            let row_id = row["id"].as_str().unwrap_or_default();
            // Candidate-filtered: a row linked only by imports/references is
            // context, not an asserted caller/callee symbol.
            let call_linked = edges.iter().any(|e| {
                let (src, dst) = (e["source"].as_str().unwrap_or_default(), e["target"].as_str().unwrap_or_default());
                is_dispatch_edge(e)
                    && if callers { src == row_id && target_ids.contains(dst) } else { dst == row_id && target_ids.contains(src) }
            });
            if seen_s.insert(row_id.into()) {
                if call_linked
                    && is_assertion_kind(row["kind"].as_str().unwrap_or_default())
                    && rep_id.get(row["name"].as_str().unwrap_or_default()).map(String::as_str)
                        == Some(row_id)
                {
                    let line = value_s(row);
                    if seen_s_line.insert(line.clone()) {
                        body.push_str(&line);
                        body.push('\n');
                        n_facts += 1;
                    }
                } else if !also_ids.contains(row_id) {
                    // Non-representative same-name definitions are counted
                    // in ~also, not listed again as context.
                    body.push_str(&value_context(row));
                    body.push('\n');
                }
            }
            // Edges between this row and any overload of the target.
            for e in &edges {
                let (src, dst, kind) = (
                    e["source"].as_str().unwrap_or_default(),
                    e["target"].as_str().unwrap_or_default(),
                    e["kind"].as_str().unwrap_or_default(),
                );
                let linked = if callers {
                    src == row_id && target_ids.contains(dst)
                } else {
                    dst == row_id && target_ids.contains(src)
                };
                if !linked {
                    continue;
                }
                let dispatch = is_dispatch_edge(e);
                let line = format!(
                    "E {} -{}-> {}",
                    names.get(src).map_or(src, String::as_str),
                    if dispatch { "calls" } else { edge_label(kind) },
                    names.get(dst).map_or(dst, String::as_str)
                );
                if dispatch {
                    if seen_e.insert(line.clone()) {
                        body.push_str(&line);
                        body.push('\n');
                        n_facts += 1;
                    }
                } else if seen_e.insert(format!("~{line}")) {
                    body.push_str(&format!("~other {}", line.trim_start_matches("E ")));
                    body.push('\n');
                }
            }
            if callers && call_linked {
                let lines: Vec<String> = row["callLines"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|l| l.to_string()).collect();
                if !lines.is_empty() {
                    body.push_str(&format!("~at {}:{}\n", row["filePath"].as_str().unwrap_or_default(), lines.join(",")));
                }
            }
        }
    }
    if !also_ids.is_empty() {
        body.push_str(&format!("~also n={}\n", also_ids.len()));
    }
    Ok(ToolResult::text(
        format!("{}{body}", header(class, n_facts, truncated)).trim_end().to_string(),
    ))
}

/// `impact --exact`: affected symbols grouped by call-graph depth from the
/// target, each with its labelled edge; target, file nodes and non-call
/// relationships are `~` context, never assertions. A container target
/// (class/interface/...) seeds its contained children transitively at
/// depth 0, matching the traversal, so a contained method's caller is
/// depth 1; the contained children themselves stay unasserted.
pub fn impact(cg: &CodeGraph, args: &Value) -> Result<ToolResult> {
    let data = impact_data(cg, args)?;
    let targets: Vec<&Value> = data["targets"].as_array().into_iter().flatten().collect();
    if targets.is_empty() {
        return Ok(ToolResult::not_found(header("impact", 0, 0).trim_end().to_string()));
    }
    let target_ids: HashSet<&str> = targets.iter().filter_map(|n| n["id"].as_str()).collect();
    let affected: Vec<&Value> = data["affected"].as_array().into_iter().flatten().collect();
    let by_id: HashMap<&str, &Value> = affected.iter().filter_map(|n| n["id"].as_str().map(|id| (id, *n))).collect();
    let edges: Vec<&Value> = data["edges"].as_array().into_iter().flatten().collect();
    // Depth = shortest reverse-call distance from a target (caller depth).
    let mut depth: HashMap<String, usize> =
        target_ids.iter().map(|id| (id.to_string(), 0)).collect();
    let mut queue: VecDeque<String> = target_ids.iter().map(|id| id.to_string()).collect();
    // Seed contained children of a container target at depth 0,
    // transitively through nested containers, exactly as the impact
    // traversal enters them. Without this a contained method has no
    // depth, so its callers (and theirs) drop out of the asserted
    // facts into ~context. Children are read from the graph, not the
    // impact edge list: that list can miss a contains edge when the
    // child was first discovered as another child's caller. Only
    // children already in the affected set seed, so a truncated
    // blast radius asserts nothing beyond what it holds; the
    // seen-set keeps contains cycles finite.
    let mut seed_queue: VecDeque<String> = targets
        .iter()
        .filter(|t| is_impact_container_kind(t["kind"].as_str().unwrap_or_default()))
        .filter_map(|t| t["id"].as_str().map(str::to_string))
        .collect();
    let mut seed_seen: HashSet<String> = seed_queue.iter().cloned().collect();
    while let Some(container) = seed_queue.pop_front() {
        for edge in cg.get_outgoing_edges(&container)? {
            if edge.kind.as_str() != "contains" || !by_id.contains_key(edge.target.as_str()) {
                continue;
            }
            if !depth.contains_key(&edge.target) {
                depth.insert(edge.target.clone(), 0);
                queue.push_back(edge.target.clone());
            }
            let child_kind = by_id[edge.target.as_str()]["kind"].as_str().unwrap_or_default();
            if is_impact_container_kind(child_kind) && seed_seen.insert(edge.target.clone()) {
                seed_queue.push_back(edge.target);
            }
        }
    }
    while let Some(id) = queue.pop_front() {
        let d = depth[&id];
        for e in &edges {
            if e["target"].as_str() == Some(id.as_str()) && is_dispatch_edge(e) {
                if let Some(src) = e["source"].as_str() {
                    if by_id.contains_key(src) && !depth.contains_key(src) {
                        depth.insert(src.to_string(), d + 1);
                        queue.push_back(src.to_string());
                    }
                }
            }
        }
    }
    let name_of = |id: &str| -> String {
        by_id.get(id).map_or_else(|| id.into(), |n| n["name"].as_str().unwrap_or_default().into())
    };
    let mut body = String::new();
    for t in &targets {
        body.push_str(&value_target(t));
        body.push('\n');
    }
    let mut n_facts = 0usize;
    let requested_depth = data["depth"].as_u64().unwrap_or(2) as usize;
    let max_depth = depth
        .values()
        .copied()
        .max()
        .unwrap_or(0)
        .min(requested_depth);
    // Representative definition per asserted name (non-test, path/line).
    let mut rep_id: HashMap<String, String> = HashMap::new();
    let mut rep_best: HashMap<String, (bool, String, u64)> = HashMap::new();
    let mut also_ids: HashSet<String> = HashSet::new();
    for n in &affected {
        let id = n["id"].as_str().unwrap_or_default();
        let Some(&d) = depth.get(id) else { continue };
        if d == 0 || d > max_depth || target_ids.contains(id) {
            continue;
        }
        if !is_assertion_kind(n["kind"].as_str().unwrap_or_default()) {
            continue;
        }
        let name = n["name"].as_str().unwrap_or_default().to_string();
        let rank = rep_rank(
            n["filePath"].as_str().unwrap_or_default(),
            n["startLine"].as_u64().unwrap_or_default(),
        );
        let rank = (rank.0, rank.1.to_string(), rank.2);
        match rep_best.get(&name) {
            Some(best) if *best <= rank => {
                also_ids.insert(id.to_string());
            }
            _ => {
                if let Some(old) = rep_id.insert(name.clone(), id.to_string()) {
                    also_ids.insert(old);
                }
                also_ids.remove(id);
                rep_best.insert(name, rank);
            }
        }
    }
    let mut asserted: HashSet<&str> = HashSet::new();
    let mut seen_s_line: HashSet<String> = HashSet::new();
    let mut seen_e: HashSet<String> = HashSet::new();
    for d in 1..=max_depth {
        let mut rows: Vec<&Value> = affected
            .iter()
            .copied()
            .filter(|n| n["id"].as_str().is_some_and(|id| depth.get(id) == Some(&d)) && n["kind"].as_str() != Some("file"))
            .collect();
        if rows.is_empty() {
            continue;
        }
        rows.sort_by(|a, b| (a["filePath"].as_str(), a["startLine"].as_u64()).cmp(&(b["filePath"].as_str(), b["startLine"].as_u64())));
        body.push_str(&format!("~depth {d}\n"));
        for row in rows {
            let id = row["id"].as_str().unwrap_or_default();
            if asserted.insert(id)
                && is_assertion_kind(row["kind"].as_str().unwrap_or_default())
                && rep_id.get(row["name"].as_str().unwrap_or_default()).map(String::as_str)
                    == Some(id)
            {
                let line = value_s(row);
                if seen_s_line.insert(line.clone()) {
                    body.push_str(&line);
                    body.push('\n');
                    n_facts += 1;
                }
            }
            // Every call edge from this node into the shallower part of
            // the impact set (depth <= requested-1), not only the edge
            // that placed it at its depth: a depth-1 caller that also
            // calls another depth-1 caller is part of the blast radius.
            for e in &edges {
                let (src, dst) = (
                    e["source"].as_str().unwrap_or_default(),
                    e["target"].as_str().unwrap_or_default(),
                );
                if src == id
                    && is_dispatch_edge(e)
                    && depth.get(dst).is_some_and(|&dd| dd + 1 <= requested_depth)
                    && name_of(src) != name_of(dst)
                {
                    let line = format!("E {} -calls-> {}", name_of(src), name_of(dst));
                    if seen_e.insert(line.clone()) {
                        body.push_str(&line);
                        body.push('\n');
                        n_facts += 1;
                    }
                }
            }
        }
    }
    // Everything else the blast radius holds: context, honestly labelled.
    let mut context = 0usize;
    for n in &affected {
        let id = n["id"].as_str().unwrap_or_default();
        if !target_ids.contains(id) && !asserted.contains(id) {
            context += 1;
        }
    }
    if context > 0 {
        body.push_str(&format!("~context n={context}\n"));
    }
    if !also_ids.is_empty() {
        body.push_str(&format!("~also n={}\n", also_ids.len()));
    }
    let truncated = usize::from(data["truncated"] == true);
    Ok(ToolResult::text(
        format!("{}{body}", header("impact", n_facts, truncated)).trim_end().to_string(),
    ))
}

/// One exact-name symbol mentioned in an explore question, with every
/// definition the graph holds for that name (overloads included).
struct NamedSymbol {
    name: String,
    nodes: Vec<Node>,
    precise: bool,
    occurrences: usize,
    first: usize,
}

fn is_endpoint_kind(kind: &str) -> bool {
    matches!(
        kind,
        "function"
            | "method"
            | "component"
            | "route"
            | "class"
            | "struct"
            | "interface"
            | "trait"
            | "protocol"
            | "enum"
            | "type_alias"
            | "union"
            | "macro"
            | "variable"
            | "constant"
            | "property"
            | "field"
            | "enum_member"
    )
}

/// How close two definition paths sit: same file first, then shared
/// directory prefix. Used only to break ties among same-name definitions.
fn proximity(path: &str, other: &str) -> usize {
    if path == other {
        return usize::MAX / 2;
    }
    path.split('/')
        .zip(other.split('/'))
        .take_while(|(a, b)| a == b)
        .count()
}
fn best_proximity(path: &str, others: &[Node]) -> usize {
    others.iter().map(|n| proximity(path, &n.file_path)).max().unwrap_or(0)
}

/// Identifier tokens in question order, qualified names kept whole and
/// their last segment added as its own token. No small token cap: a long
/// natural-language question names its second symbol late, and dropping
/// it was the Lane B long-query failure.
fn question_tokens(query: &str) -> Vec<String> {
    let chars: Vec<char> = query.chars().collect();
    let ident_start = |c: char| c.is_alphabetic() || c == '_' || c == '$';
    let ident_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() && tokens.len() < 512 {
        if !ident_start(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && ident_char(chars[i]) {
            i += 1;
        }
        // Qualified name: ident (::|.) ident ...
        loop {
            let sep = if i + 1 < chars.len() && chars[i] == ':' && chars[i + 1] == ':' {
                2
            } else if i < chars.len() && chars[i] == '.' {
                1
            } else {
                0
            };
            if sep > 0 && i + sep < chars.len() && ident_start(chars[i + sep]) {
                i += sep;
                while i < chars.len() && ident_char(chars[i]) {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let token: String = chars[start..i].iter().collect();
        if let Some(last) = token.rsplit(|c| c == '.' || c == ':').next() {
            if last != token && !last.is_empty() {
                tokens.push(token.clone());
                tokens.push(last.to_string());
                continue;
            }
        }
        tokens.push(token);
    }
    tokens
}

fn precise_token(token: &str) -> bool {
    token.contains('_')
        || token.contains('$')
        || token.contains("::")
        || token.contains('.')
        || token.chars().next().is_some_and(|c| c.is_uppercase())
        || token
            .chars()
            .zip(token.chars().skip(1))
            .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

fn named_symbols(cg: &CodeGraph, query: &str) -> Result<Vec<NamedSymbol>> {
    let tokens = question_tokens(query);
    let mut order: Vec<String> = Vec::new();
    let mut stats: HashMap<String, (usize, usize)> = HashMap::new(); // first, count
    for (i, token) in tokens.iter().enumerate() {
        let entry = stats.entry(token.clone()).or_insert_with(|| {
            order.push(token.clone());
            (i, 0)
        });
        entry.1 += 1;
    }
    let mut named = Vec::new();
    for token in order.into_iter().take(128) {
        let mut nodes: Vec<Node> = lookup(cg, &token)?
            .into_iter()
            .filter(|n| {
                (n.name == token || n.qualified_name == token)
                    && is_endpoint_kind(n.kind.as_str())
            })
            .collect();
        if nodes.is_empty() {
            continue;
        }
        nodes.sort_by(|a, b| {
            (&a.file_path, a.start_line, &a.id).cmp(&(&b.file_path, b.start_line, &b.id))
        });
        nodes.dedup_by(|a, b| a.id == b.id);
        nodes.truncate(16);
        let (first, occurrences) = stats[&token];
        named.push(NamedSymbol {
            precise: precise_token(&token),
            name: token,
            nodes,
            occurrences,
            first,
        });
    }
    // Bound pair search: identifier-shaped, repeated, early mentions first.
    if named.len() > 10 {
        named.sort_by_key(|s| (!s.precise, std::cmp::Reverse(s.occurrences), s.first));
        named.truncate(10);
        named.sort_by_key(|s| s.first);
    }
    Ok(named)
}

/// Shortest recorded path from any source definition to any target
/// definition. Returns (node, edge kind into it) steps, source first.
/// Narrow mode follows calls/instantiates only; wide mode is the fallback
/// when no call path exists and also follows reference/type/inheritance
/// edges (a callback or value reference is still how the code reaches the
/// named symbol), never contains/imports/exports hubs. Depth and visit
/// caps keep a dense graph bounded; ties break by definition location so
/// the answer is deterministic.
fn shortest_call_path(
    cg: &CodeGraph,
    sources: &[Node],
    targets: &HashSet<String>,
    wide: bool,
) -> Result<Option<Vec<(Node, Option<String>)>>> {
    const MAX_DEPTH: usize = 12;
    const VISIT_CAP: usize = 20_000;
    let mut parent: HashMap<String, (Option<String>, Option<String>, Node)> = HashMap::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for node in sources {
        if parent
            .insert(node.id.clone(), (None, None, node.clone()))
            .is_none()
        {
            queue.push_back((node.id.clone(), 0));
        }
    }
    while let Some((id, depth)) = queue.pop_front() {
        if depth > 0 && targets.contains(&id) {
            let mut steps = Vec::new();
            let mut current = Some(id);
            while let Some(at) = current {
                let (prev, kind, node) = &parent[&at];
                steps.push((node.clone(), kind.clone()));
                current = prev.clone();
            }
            steps.reverse();
            return Ok(Some(steps));
        }
        if depth >= MAX_DEPTH || parent.len() >= VISIT_CAP {
            continue;
        }
        let mut next: Vec<(Node, String)> = Vec::new();
        for edge in cg.get_outgoing_edges(&id)? {
            let kind = edge.kind.as_str();
            // A proven fnRef references edge is dispatch in both modes: the
            // function was handed on as a value at that site.
            let fnref = kind == "references" && is_proven_fnref_metadata(edge.metadata.as_ref());
            let follow = is_call_kind(kind)
                || fnref
                || (wide
                    && matches!(
                        kind,
                        "references"
                            | "type_of"
                            | "returns"
                            | "extends"
                            | "implements"
                            | "decorates"
                            | "navigates"
                    ));
            if !follow || parent.contains_key(&edge.target) {
                continue;
            }
            let kind = if fnref { "calls" } else { kind };
            if let Some(node) = cg.get_node(&edge.target)? {
                // Hub nodes are never intermediates; a named target is
                // still reachable whatever its kind.
                if !targets.contains(&node.id)
                    && matches!(node.kind.as_str(), "file" | "module" | "import" | "export" | "parameter")
                {
                    continue;
                }
                next.push((node, kind.to_string()));
            }
        }
        next.sort_by(|a, b| {
            (&a.0.name, &a.0.file_path, a.0.start_line, &a.0.id)
                .cmp(&(&b.0.name, &b.0.file_path, b.0.start_line, &b.0.id))
        });
        next.dedup_by(|a, b| a.0.id == b.0.id);
        for (node, kind) in next {
            if parent
                .insert(node.id.clone(), (Some(id.clone()), Some(kind), node.clone()))
                .is_none()
            {
                queue.push_back((node.id.clone(), depth + 1));
            }
        }
    }
    Ok(None)
}

/// `explore --exact`: the shortest path between the two symbols the
/// question names, as `P` (only when it has an intermediate; a direct edge
/// is `S`+`E` alone) + node `S` + explicit `E`. Call paths win first; only
/// when no call path connects the pair does the wide reference/type/
/// inheritance fallback run. Unlike default explore's named flow there is
/// no unnamed-bridge limit and no small token cap, because an exact answer
/// must not silently drop intermediates or the second named symbol. No
/// path: one proximate definition per named symbol (the same-file /
/// same-directory definition is the one the question means), any direct
/// edges among them, plus `~no-path`; omitted overloads count as
/// truncated, and query --exact still lists every definition.
pub fn explore(cg: &CodeGraph, query: &str) -> Result<String> {
    let named = named_symbols(cg, query)?;
    // Candidate pairs in written direction, best tier first: both symbols
    // identifier-shaped, then both repeated in the question. The first
    // tier that connects wins; inside it the shortest path wins.
    let mut best: Option<Vec<(Node, Option<String>)>> = None;
    for wide in [false, true] {
        if best.is_some() {
            break;
        }
        for reverse in [false, true] {
            if best.is_some() {
                break;
            }
            for tier in (0..=2).rev() {
                let mut tier_best: Option<Vec<(Node, Option<String>)>> = None;
                for a in &named {
                    for b in &named {
                        let written = a.first < b.first;
                        if a.name == b.name || written == reverse {
                            continue;
                        }
                        // Tier: precise-pair (2) above repeat-pair (1)
                        // above the rest (0).
                        let pair_rank = if a.precise && b.precise {
                            2
                        } else if a.occurrences >= 2 && b.occurrences >= 2 {
                            1
                        } else {
                            0
                        };
                        if pair_rank != tier {
                            continue;
                        }
                        let targets: HashSet<String> =
                            b.nodes.iter().map(|n| n.id.clone()).collect();
                        // Same-name source definitions nearest the target
                        // definitions go first, so an equal-length path
                        // starts at the definition the question means.
                        let mut sources = a.nodes.clone();
                        sources.sort_by(|x, y| {
                            best_proximity(&y.file_path, &b.nodes)
                                .cmp(&best_proximity(&x.file_path, &b.nodes))
                                .then_with(|| {
                                    (&x.file_path, x.start_line, &x.id)
                                        .cmp(&(&y.file_path, y.start_line, &y.id))
                                })
                        });
                        if let Some(path) = shortest_call_path(cg, &sources, &targets, wide)? {
                            if tier_best.as_ref().is_none_or(|p| path.len() < p.len()) {
                                tier_best = Some(path);
                            }
                        }
                    }
                }
                if tier_best.is_some() {
                    best = tier_best;
                    break;
                }
            }
        }
    }

    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut truncated = 0usize;

    if let Some(path) = best {
        if path.len() >= 3 {
            let kinds: HashSet<&str> = path
                .iter()
                .filter_map(|(_, k)| k.as_deref())
                .map(edge_label)
                .collect();
            let label = if kinds.len() == 1 {
                kinds.into_iter().next().unwrap()
            } else {
                "mixed"
            };
            let names: Vec<&str> = path.iter().map(|(n, _)| n.name.as_str()).collect();
            body.push_str(&format!("P[{label}] {}\n", names.join(" -> ")));
            n_facts += 1;
        }
        let mut seen_s: HashSet<String> = HashSet::new();
        for (node, _) in &path {
            let line = node_s(node);
            if seen_s.insert(line.clone()) {
                body.push_str(&line);
                body.push('\n');
                n_facts += 1;
            }
        }
        let mut seen_e: HashSet<String> = HashSet::new();
        for pair in path.windows(2) {
            if let Some(kind) = &pair[1].1 {
                let line = format!("E {} -{}-> {}", pair[0].0.name, edge_label(kind), pair[1].0.name);
                if seen_e.insert(line.clone()) {
                    body.push_str(&line);
                    body.push('\n');
                    n_facts += 1;
                }
            }
        }
    } else {
        // No connecting path: assert the named definitions (identifier-
        // shaped mentions when there are any, so question words that happen
        // to be symbol names stay context) and direct edges among them.
        let precise: Vec<&NamedSymbol> = named.iter().filter(|s| s.precise).collect();
        let shown: Vec<&NamedSymbol> = if precise.is_empty() {
            named.iter().collect()
        } else {
            precise
        };
        let mut nodes: Vec<&Node> = Vec::new();
        if shown.len() >= 2 {
            // One definition per named symbol: the one nearest the other
            // named symbols' definitions. Asserting every overload only
            // floods the answer with definitions the question does not
            // mean; the omitted ones are counted as truncated.
            for (i, symbol) in shown.iter().enumerate() {
                let others: Vec<Node> = shown
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .flat_map(|(_, s)| s.nodes.iter().cloned())
                    .collect();
                let mut defs: Vec<&Node> = symbol.nodes.iter().collect();
                defs.sort_by(|x, y| {
                    best_proximity(&y.file_path, &others)
                        .cmp(&best_proximity(&x.file_path, &others))
                        .then_with(|| {
                            (&x.file_path, x.start_line, &x.id)
                                .cmp(&(&y.file_path, y.start_line, &y.id))
                        })
                });
                if let Some(first) = defs.first() {
                    nodes.push(first);
                    truncated += defs.len() - 1;
                }
            }
        } else {
            // A single named symbol keeps the capped definition list: an
            // overloaded name would otherwise flood the answer.
            const MAX_DEFS_PER_SYMBOL: usize = 4;
            let mut seen_s: HashSet<String> = HashSet::new();
            for symbol in &shown {
                let mut kept = 0usize;
                for node in &symbol.nodes {
                    if seen_s.insert(node.id.clone()) {
                        if kept < MAX_DEFS_PER_SYMBOL {
                            nodes.push(node);
                            kept += 1;
                        } else {
                            truncated += 1;
                        }
                    }
                }
            }
            if nodes.len() > 20 {
                truncated += nodes.len() - 20;
                nodes.truncate(20);
            }
        }
        let mut seen_s_line: HashSet<String> = HashSet::new();
        for node in &nodes {
            let line = node_s(node);
            if seen_s_line.insert(line.clone()) {
                body.push_str(&line);
                body.push('\n');
                n_facts += 1;
            }
        }
        let shown_ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        let name_of: HashMap<&str, &str> =
            nodes.iter().map(|n| (n.id.as_str(), n.name.as_str())).collect();
        let mut seen_e: HashSet<String> = HashSet::new();
        for node in &nodes {
            for edge in cg.get_outgoing_edges(&node.id)? {
                if shown_ids.contains(edge.target.as_str()) && edge.target != node.id {
                    let fnref = edge.kind.as_str() == "references"
                        && is_proven_fnref_metadata(edge.metadata.as_ref());
                    let dispatch = is_call_kind(edge.kind.as_str()) || fnref;
                    let line = format!(
                        "E {} -{}-> {}",
                        node.name,
                        if dispatch { "calls" } else { edge_label(edge.kind.as_str()) },
                        name_of[edge.target.as_str()]
                    );
                    if dispatch {
                        if seen_e.insert(line.clone()) {
                            body.push_str(&line);
                            body.push('\n');
                            n_facts += 1;
                        }
                    } else if seen_e.insert(format!("~{line}")) {
                        body.push_str(&format!("~other {}\n", line.trim_start_matches("E ")));
                    }
                }
            }
        }
        body.push_str("~no-path\n");
    }
    if truncated > 0 {
        Ok(format!("!exact explore n={n_facts} truncated={truncated}\n{body}"))
    } else {
        Ok(format!("!exact explore n={n_facts}\n{body}"))
    }
}
