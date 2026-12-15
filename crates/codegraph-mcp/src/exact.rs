//! P2 exact surface (0.0.17): candidate-filtered, labelled facts for agents
//! and exact-fact evaluation. Only facts the graph already holds are printed;
//! nothing is inferred here. Grammar (DESIGN.md, edge-path-design):
//!
//! ```text
//! !exact <class> <symbol> n=<assertion facts> [truncated=<k>]
//! S <name> <kind> <path>:<line>     SymbolFact (assertion)
//! E <from> -<kind>-> <to>           EdgeFact (assertion, calls/instantiates)
//! P[calls] <a> -> <b> -> <c>        PathFact (assertion)
//! ~<label> ...                      context, NOT an assertion
//! ```
//!
//! Non-call relationships, targets, call sites, fuzzy hits and source
//! pointers are `~` context so an evaluator never counts them as facts,
//! while the agent still sees them. The default surfaces are unchanged.
use crate::render::{impact_data, lookup, relation_data};
use crate::tools::ToolResult;
use codegraph_core::CodeGraph;
use codegraph_types::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn s_line(name: &str, kind: &str, path: &str, line: u64) -> String {
    format!("S {name} {kind} {path}:{line}")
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
fn header(class: &str, symbol: &str, n: usize, truncated: usize) -> String {
    if truncated > 0 {
        format!("!exact {class} {symbol} n={n} truncated={truncated}\n")
    } else {
        format!("!exact {class} {symbol} n={n}\n")
    }
}
fn is_call_kind(kind: &str) -> bool {
    matches!(kind, "calls" | "instantiates")
}

/// `query --exact`: exact-name definitions first (all of them; the limit
/// applies after exact, never before), fuzzy hits only as a `~fuzzy` count.
pub fn query(cg: &CodeGraph, search: &str, limit: usize, kind: Option<NodeKind>) -> Result<String> {
    let mut exact: Vec<Node> = lookup(cg, search)?
        .into_iter()
        .filter(|n| n.name == search && kind.is_none_or(|k| n.kind == k))
        .collect();
    exact.sort_by(|a, b| (&a.file_path, a.start_line).cmp(&(&b.file_path, b.start_line)));
    exact.dedup_by(|a, b| a.id == b.id);
    let fuzzy = cg
        .search_nodes(
            search,
            &SearchOptions { limit: Some(limit.max(1)), kinds: kind.map(|k| vec![k]), ..Default::default() },
        )?
        .into_iter()
        .filter(|r| r.node.name != search)
        .count();
    let mut out = header("query", search, exact.len(), 0);
    for n in &exact {
        out.push_str(&node_s(n));
        out.push('\n');
    }
    if exact.is_empty() {
        out.push_str(&format!("~no-exact-definition {search}\n"));
    }
    if fuzzy > 0 {
        out.push_str(&format!("~fuzzy n={fuzzy}\n"));
    }
    Ok(out)
}

/// `callers|callees --exact`: caller/callee definition `S` (real definition
/// line, not the call site) plus labelled `E`; call sites are `~at`.
pub fn relations(cg: &CodeGraph, args: &Value, callers: bool) -> Result<ToolResult> {
    let symbol = args["symbol"].as_str().unwrap_or_default();
    let class = if callers { "callers" } else { "callees" };
    let data = relation_data(cg, args, callers)?;
    if data["targets"].as_array().is_none_or(|a| a.is_empty()) {
        return Ok(ToolResult::not_found(format!(
            "{}~no-symbol {symbol}\n",
            header(class, symbol, 0, 0)
        )));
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
    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut truncated = 0usize;
    let mut seen_s: HashSet<String> = HashSet::new();
    let mut seen_e: HashSet<String> = HashSet::new();
    for def in data["definitions"].as_array().unwrap() {
        body.push_str(&format!("~target {}\n", value_s(&def["definition"])));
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
                is_call_kind(e["kind"].as_str().unwrap_or_default())
                    && if callers { src == row_id && target_ids.contains(dst) } else { dst == row_id && target_ids.contains(src) }
            });
            if seen_s.insert(row_id.into()) {
                if call_linked {
                    body.push_str(&value_s(row));
                    n_facts += 1;
                } else {
                    body.push_str(&format!("~context {}", value_s(row)));
                }
                body.push('\n');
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
                let line = format!(
                    "E {} -{kind}-> {}",
                    names.get(src).map_or(src, String::as_str),
                    names.get(dst).map_or(dst, String::as_str)
                );
                if is_call_kind(kind) {
                    if seen_e.insert(line.clone()) {
                        body.push_str(&line);
                        body.push('\n');
                        n_facts += 1;
                    }
                } else if seen_e.insert(format!("~{line}")) {
                    body.push_str(&format!("~other {line}\n"));
                }
            }
            if callers {
                let lines: Vec<String> = row["lines"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|l| l.to_string()).collect();
                if !lines.is_empty() {
                    body.push_str(&format!("~at {}:{}\n", row["filePath"].as_str().unwrap_or_default(), lines.join(",")));
                }
            }
        }
    }
    Ok(ToolResult::text(format!("{}{body}", header(class, symbol, n_facts, truncated))))
}

/// `impact --exact`: affected symbols grouped by call-graph depth from the
/// target, each with its labelled edge; target, file nodes and non-call
/// relationships are `~` context, never assertions.
pub fn impact(cg: &CodeGraph, args: &Value) -> Result<ToolResult> {
    let symbol = args["symbol"].as_str().unwrap_or_default();
    let data = impact_data(cg, args)?;
    let targets: Vec<&Value> = data["targets"].as_array().into_iter().flatten().collect();
    if targets.is_empty() {
        return Ok(ToolResult::not_found(format!(
            "{}~no-symbol {symbol}\n",
            header("impact", symbol, 0, 0)
        )));
    }
    let target_ids: HashSet<&str> = targets.iter().filter_map(|n| n["id"].as_str()).collect();
    let affected: Vec<&Value> = data["affected"].as_array().into_iter().flatten().collect();
    let by_id: HashMap<&str, &Value> = affected.iter().filter_map(|n| n["id"].as_str().map(|id| (id, *n))).collect();
    let edges: Vec<&Value> = data["edges"].as_array().into_iter().flatten().collect();
    // Depth = shortest reverse-call distance from a target (caller depth).
    let mut depth: HashMap<&str, usize> = target_ids.iter().map(|id| (*id, 0)).collect();
    let mut queue: VecDeque<&str> = target_ids.iter().copied().collect();
    while let Some(id) = queue.pop_front() {
        let d = depth[id];
        for e in &edges {
            if e["target"].as_str() == Some(id) && is_call_kind(e["kind"].as_str().unwrap_or_default()) {
                if let Some(src) = e["source"].as_str() {
                    if by_id.contains_key(src) && !depth.contains_key(src) {
                        depth.insert(src, d + 1);
                        queue.push_back(src);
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
        body.push_str(&format!("~target {}\n", value_s(t)));
    }
    let mut n_facts = 0usize;
    let max_depth = depth.values().copied().max().unwrap_or(0);
    let mut asserted: HashSet<&str> = HashSet::new();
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
            if asserted.insert(id) {
                body.push_str(&value_s(row));
                body.push('\n');
                n_facts += 1;
            }
            // The edge(s) that place this node at this depth.
            let mut seen: HashSet<String> = HashSet::new();
            for e in &edges {
                let (src, dst, kind) = (
                    e["source"].as_str().unwrap_or_default(),
                    e["target"].as_str().unwrap_or_default(),
                    e["kind"].as_str().unwrap_or_default(),
                );
                if src == id && is_call_kind(kind) && depth.get(dst) == Some(&(d - 1)) {
                    let line = format!("E {} -{kind}-> {}", name_of(src), name_of(dst));
                    if seen.insert(line.clone()) {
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
        body.push_str(&format!("~context n={context} (file/contained/non-call blast radius; use default impact)\n"));
    }
    let truncated = usize::from(data["truncated"] == true);
    Ok(ToolResult::text(format!("{}{body}", header("impact", symbol, n_facts, truncated))))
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
    )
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

/// Shortest recorded calls/instantiates path from any source definition to
/// any target definition. Returns (node, edge kind into it) steps, source
/// first. Depth and visit caps keep a dense graph bounded; ties break by
/// definition location so the answer is deterministic.
fn shortest_call_path(
    cg: &CodeGraph,
    sources: &[Node],
    targets: &HashSet<String>,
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
            if !is_call_kind(edge.kind.as_str()) || parent.contains_key(&edge.target) {
                continue;
            }
            if let Some(node) = cg.get_node(&edge.target)? {
                next.push((node, edge.kind.as_str().to_string()));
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

/// `explore --exact`: the shortest call path between the two symbols the
/// question names, as `P` (only when it has an intermediate; a direct edge
/// is `S`+`E` alone) + node `S` + explicit `E`, with `~src` pointers
/// instead of source bodies. Unlike default explore's named flow there is
/// no unnamed-bridge limit and no small token cap, because an exact answer
/// must not silently drop intermediates or the second named symbol. No
/// path: the named definitions and any direct edges among them, plus
/// `~no-path`.
pub fn explore(cg: &CodeGraph, query: &str) -> Result<String> {
    let named = named_symbols(cg, query)?;
    // Candidate pairs in written direction, best tier first: both symbols
    // identifier-shaped, then both repeated in the question. The first
    // tier that connects wins; inside it the shortest path wins.
    let mut best: Option<Vec<(Node, Option<String>)>> = None;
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
                    if let Some(path) = shortest_call_path(cg, &a.nodes, &targets)? {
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

    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut truncated = 0usize;
    let mut src_ranges: Vec<(String, u32, u32)> = Vec::new();
    let mut note_src = |n: &Node| {
        if let Some(r) = src_ranges.iter_mut().find(|(f, _, _)| *f == n.file_path) {
            r.1 = r.1.min(n.start_line);
            r.2 = r.2.max(n.end_line.max(n.start_line));
        } else {
            src_ranges.push((n.file_path.clone(), n.start_line, n.end_line.max(n.start_line)));
        }
    };

    if let Some(path) = best {
        if path.len() >= 3 {
            let kinds: HashSet<&str> = path
                .iter()
                .filter_map(|(_, k)| k.as_deref())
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
            if seen_s.insert(node.id.clone()) {
                body.push_str(&node_s(node));
                body.push('\n');
                n_facts += 1;
                note_src(node);
            }
        }
        let mut seen_e: HashSet<String> = HashSet::new();
        for pair in path.windows(2) {
            if let Some(kind) = &pair[1].1 {
                let line = format!("E {} -{kind}-> {}", pair[0].0.name, pair[1].0.name);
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
        // Cap asserted definitions per named symbol: an overloaded name
        // (dozens of same-name definitions) would otherwise flood the
        // answer with S lines that answer nothing; the rest is counted
        // as truncated, and query --exact still lists every definition.
        const MAX_DEFS_PER_SYMBOL: usize = 4;
        let mut nodes: Vec<&Node> = Vec::new();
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
        for node in &nodes {
            body.push_str(&node_s(node));
            body.push('\n');
            n_facts += 1;
            note_src(node);
        }
        let shown_ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        let name_of: HashMap<&str, &str> =
            nodes.iter().map(|n| (n.id.as_str(), n.name.as_str())).collect();
        let mut seen_e: HashSet<String> = HashSet::new();
        for node in &nodes {
            for edge in cg.get_outgoing_edges(&node.id)? {
                if shown_ids.contains(edge.target.as_str()) && edge.target != node.id {
                    let line = format!(
                        "E {} -{}-> {}",
                        node.name,
                        edge.kind,
                        name_of[edge.target.as_str()]
                    );
                    if is_call_kind(edge.kind.as_str()) {
                        if seen_e.insert(line.clone()) {
                            body.push_str(&line);
                            body.push('\n');
                            n_facts += 1;
                        }
                    } else if seen_e.insert(format!("~{line}")) {
                        body.push_str(&format!("~other {line}\n"));
                    }
                }
            }
        }
        body.push_str("~no-path (no call chain among the named symbols)\n");
    }
    for (file, start, end) in &src_ranges {
        body.push_str(&format!("~src {file}:{start}-{end}\n"));
    }
    if truncated > 0 {
        Ok(format!("!exact explore n={n_facts} truncated={truncated}\n{body}"))
    } else {
        Ok(format!("!exact explore n={n_facts}\n{body}"))
    }
}
