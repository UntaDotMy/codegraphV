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
use codegraph_graph::{
    go_package::GoPackageReader,
    named_symbol_flow::{resolve_named_symbol_flow, NamedSymbolFlowOptions},
};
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

/// `explore --exact`: the named-symbol flow as `P` + node `S` + explicit `E`,
/// with `~src` pointers instead of source bodies. No chain: the named
/// definitions and any direct edges among them, plus `~no-path`.
pub fn explore(cg: &CodeGraph, query: &str) -> Result<String> {
    let reader = GoPackageReader::new(cg.project_root());
    let go = |file: &str| reader.package_of(file);
    let flow = resolve_named_symbol_flow(
        cg.store().as_ref(),
        cg.store().as_ref(),
        query,
        &NamedSymbolFlowOptions::default(),
        Some(&go),
    )?;
    let mut body = String::new();
    let mut n_facts = 0usize;
    let mut seen_s: HashSet<String> = HashSet::new();
    let mut src_ranges: Vec<(String, u32, u32)> = Vec::new();
    let mut note_src = |n: &Node| {
        if let Some(r) = src_ranges.iter_mut().find(|(f, _, _)| *f == n.file_path) {
            r.1 = r.1.min(n.start_line);
            r.2 = r.2.max(n.end_line.max(n.start_line));
        } else {
            src_ranges.push((n.file_path.clone(), n.start_line, n.end_line.max(n.start_line)));
        }
    };
    if flow.chains.is_empty() {
        let named: Vec<&Node> = flow.named.values().collect();
        for n in &named {
            if seen_s.insert(n.id.clone()) {
                body.push_str(&node_s(n));
                body.push('\n');
                n_facts += 1;
                note_src(n);
            }
        }
        let named_ids: HashSet<&str> = named.iter().map(|n| n.id.as_str()).collect();
        let name_of: HashMap<&str, &str> = named.iter().map(|n| (n.id.as_str(), n.name.as_str())).collect();
        for n in &named {
            for e in cg.get_outgoing_edges(&n.id)? {
                if named_ids.contains(e.target.as_str()) && e.target != n.id {
                    let line = format!("E {} -{}-> {}", n.name, e.kind, name_of[e.target.as_str()]);
                    if is_call_kind(e.kind.as_str()) {
                        body.push_str(&line);
                        body.push('\n');
                        n_facts += 1;
                    } else {
                        body.push_str(&format!("~other {line}\n"));
                    }
                }
            }
        }
        body.push_str("~no-path (no call chain among the named symbols)\n");
    } else {
        for chain in &flow.chains {
            let kinds: HashSet<&str> = chain.steps.iter().filter_map(|s| s.edge.as_ref().map(|e| e.kind.as_str())).collect();
            let label = if kinds.len() == 1 { kinds.into_iter().next().unwrap() } else { "mixed" };
            let path: Vec<&str> = chain.steps.iter().map(|s| s.node.name.as_str()).collect();
            body.push_str(&format!("P[{label}] {}\n", path.join(" -> ")));
            n_facts += 1;
            for step in &chain.steps {
                if seen_s.insert(step.node.id.clone()) {
                    body.push_str(&node_s(&step.node));
                    body.push('\n');
                    n_facts += 1;
                    note_src(&step.node);
                }
            }
            for pair in chain.steps.windows(2) {
                if let Some(e) = &pair[1].edge {
                    // Edge direction is the recorded one; the P line is the path order.
                    let (from, to) = if e.source == pair[0].node.id {
                        (&pair[0].node.name, &pair[1].node.name)
                    } else {
                        (&pair[1].node.name, &pair[0].node.name)
                    };
                    body.push_str(&format!("E {from} -{}-> {to}\n", e.kind));
                    n_facts += 1;
                }
            }
        }
    }
    for (file, start, end) in &src_ranges {
        body.push_str(&format!("~src {file}:{start}-{end}\n"));
    }
    Ok(format!("!exact explore n={n_facts}\n{body}"))
}
