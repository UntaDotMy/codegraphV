//! Retrieval presentation shared by the native CLI and MCP server.
use crate::owning_package::count_of;
use crate::tools::{boolean, number, required, ToolResult};
use codegraph_core::{
    utils::{validate_path_within_root, ValidateOptions, CONFIG_LEAF_LANGUAGES},
    CodeGraph,
};
use codegraph_graph::{
    go_package::GoPackageReader,
    named_symbol_flow::{resolve_named_symbol_flow, NamedSymbolFlowOptions},
    symbol_lookup::{group_definitions, lookup_symbol_nodes},
    synthesized_hop::describe_synthesized_hop,
};
use codegraph_types::*;
use serde_json::{json, Value};
use crate::explore::sections::{build_blast_radius_section, is_file_stale_on_disk, is_record_stale_under};
use std::collections::{HashMap, HashSet};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn lookup(cg: &CodeGraph, symbol: &str) -> Result<Vec<Node>> {
    let reader = GoPackageReader::new(cg.project_root());
    let go = |file: &str| reader.package_of(file);
    Ok(lookup_symbol_nodes(cg.store().as_ref(), symbol, Some(&go))?.nodes)
}
/// @param cg: indexed graph; @param args: query, kind, limit and offset arguments.
pub fn search(cg: &CodeGraph, args: &Value) -> Result<String> {
    let query = match required(args, "query") {
        Ok(s) => s,
        Err(e) => return Ok(e.message()),
    };
    let kinds = args["kind"]
        .as_str()
        .and_then(|s| NodeKind::parse(if s == "type" { "type_alias" } else { s }))
        .map(|k| vec![k]);
    let limit = number(args, "limit", 10, 1, 100);
    let offset = number(args, "offset", 0, 0, usize::MAX);
    let mut results = cg.search_nodes(
        query,
        &SearchOptions {
            limit: Some(limit + 1),
            offset: Some(offset),
            kinds,
            ..Default::default()
        },
    )?;
    let more = results.len() > limit;
    results.truncate(limit);
    if results.is_empty() {
        return Ok(if offset > 0 {
            format!("No results at offset {offset} for \"{query}\"; lower the offset.")
        } else {
            format!("No results found for \"{query}\"")
        });
    }
    let shown = results.len();
    let mut out = format!("**Search Results ({shown} found)**\n\n");
    for r in results {
        out.push_str(&format!(
            "**{}** ({})\n{}:{}\n",
            r.node.name, r.node.kind, r.node.file_path, r.node.start_line
        ));
        if let Some(sig) = r.node.signature {
            out.push_str(&format!("`{sig}`\n"));
        }
        out.push('\n');
    }
    if more {
        out.push_str(&format!(
            "Showing {}-{}; pass offset {} for the next page.\n",
            offset + 1,
            offset + shown,
            offset + shown
        ));
    } else if offset > 0 {
        out.push_str(&format!("Showing {}-{}.\n", offset + 1, offset + shown));
    }
    Ok(out)
}
fn location(n: &Node) -> String {
    format!("{} ({}) — {}:{}", n.name, n.kind, n.file_path, n.start_line)
}
/// @param edge: candidate graph edge.
fn is_proven_fnref(edge: &Edge) -> bool {
    edge.kind == EdgeKind::References
        && edge.metadata.as_ref().is_some_and(|m| {
            m.get("fnRef").and_then(Value::as_bool) == Some(true)
                && m.get("fnRefIdentity").and_then(Value::as_str) == Some("proven")
        })
}
/// @param edge: candidate graph edge.
fn is_direct_call_edge(edge: &Edge) -> bool {
    matches!(edge.kind, EdgeKind::Calls | EdgeKind::Instantiates)
        && !edge.metadata.as_ref().is_some_and(|m| {
            m.get("fnRef").and_then(Value::as_bool) == Some(true)
        })
}
/// @param edge: candidate graph edge.
fn edge_priority(edge: &Edge) -> u8 {
    let marked = edge.metadata.as_ref().is_some_and(|m| {
        m.get("fnRef").and_then(Value::as_bool) == Some(true)
    });
    let proven = marked
        && edge.metadata.as_ref().is_some_and(|m| {
            m.get("fnRefIdentity").and_then(Value::as_str) == Some("proven")
        });
    if is_direct_call_edge(edge) {
        0
    } else if proven {
        1
    } else if marked {
        3
    } else {
        2
    }
}
/// @param edge: traversal edge being labelled.
fn hop(edge: &Edge) -> String {
    describe_synthesized_hop(Some(edge))
        .map(|h| format!(" — {}", h.summary))
        .unwrap_or_else(|| {
            if edge.kind == EdgeKind::Calls {
                String::new()
            } else if is_proven_fnref(edge) {
                " — via callback registration".into()
            } else {
                format!(" — via {}", edge.kind)
            }
        })
}
/// @param items: ordered rows; @param offset: rows to skip; @param limit: page size.
fn page<T>(items: Vec<T>, offset: usize, limit: usize) -> Vec<T> {
    items.into_iter().skip(offset).take(limit).collect()
}
/// @param total: full row count; @param offset: rows skipped; @param shown: rows on this page.
fn next_offset(total: usize, offset: usize, shown: usize) -> Option<usize> {
    let next = offset.saturating_add(shown);
    (next < total).then_some(next)
}
/// @param cg: indexed graph; @param args: symbol, limit and offset arguments; @param callers: incoming direction when true.
pub fn relation_data(cg: &CodeGraph, args: &Value, callers: bool) -> Result<Value> {
    let symbol = args["symbol"].as_str().unwrap_or("");
    let matches = lookup(cg, symbol)?;
    let grouped = group_definitions(&matches, args["file"].as_str());
    let limit = number(args, "limit", 20, 1, 100);
    let offset = number(args, "offset", 0, 0, usize::MAX);
    let direction = if callers { "callers" } else { "callees" };
    let mut union = IndexMap::<String, Node>::new();
    let mut union_rank = HashMap::<String, u8>::new();
    let mut edges = IndexMap::<String, Edge>::new();
    // Caller/callee id → (every line it calls from, recursive); shared by all overloads.
    let mut sites = IndexMap::<String, (Vec<u32>, bool)>::new();
    let mut definitions = vec![];
    let mut truncated = false;
    for group in &grouped.groups {
        let mut per_definition = IndexMap::<String, (Node, Vec<Edge>, bool)>::new();
        for n in group {
            let (found, cut) = cg.get_call_sites(&n.id, callers, 10_000)?;
            truncated |= cut;
            for row in found {
                let id = row.node.id.clone();
                if let Some(at) = sites.get_mut(&id) {
                    at.1 |= row.recursive;
                    at.0.extend(row.edges.iter().filter_map(|e| e.line));
                } else {
                    sites.insert(id.clone(), (row.edges.iter().filter_map(|e| e.line).collect(), row.recursive));
                }
                union.entry(id.clone()).or_insert_with(|| row.node.clone());
                for edge in &row.edges {
                    let rank = edge_priority(edge);
                    let best = union_rank.entry(id.clone()).or_insert(rank);
                    *best = (*best).min(rank);
                    let key = format!("{}|{}|{}", edge.source, edge.target, edge.kind);
                    if edges.get(&key).is_none_or(|existing| rank < edge_priority(existing)) {
                        edges.insert(key, edge.clone());
                    }
                }
                let entry = per_definition.entry(id).or_insert_with(|| (row.node, Vec::new(), row.recursive));
                entry.1.extend(row.edges);
                entry.2 |= row.recursive;
            }
        }
        let mut ordered: Vec<&(Node, Vec<Edge>, bool)> = per_definition.values().collect();
        ordered.sort_by_cached_key(|row| relation_order(&row.0, &row.1));
        let mut references = Vec::new();
        let mut rows = Vec::new();
        for (node, row_edges, recursive) in ordered {
            if let Some(edge) = row_edges.iter().min_by_key(|e| edge_priority(e)) {
                references.push(json!({"node":node,"edge":edge}));
            }
            let mut lines: Vec<u32> = row_edges.iter().filter_map(|e| e.line).collect();
            lines.sort_unstable();
            lines.dedup();
            let mut call_lines: Vec<u32> = row_edges
                .iter()
                .filter(|e| is_direct_call_edge(e))
                .filter_map(|e| e.line)
                .collect();
            call_lines.sort_unstable();
            call_lines.dedup();
            let mut value = serde_json::to_value(node)?;
            value["lines"] = json!(lines);
            value["callLines"] = json!(call_lines);
            value["recursive"] = json!(recursive);
            rows.push(value);
        }
        let total = per_definition.len();
        let rows = page(rows, offset, limit);
        let mut definition = json!({"definition":group[0],"overloads":group,"references":page(references, offset, limit),"total":total,"offset":offset,"nextOffset":next_offset(total, offset, rows.len()),"truncated":next_offset(total, offset, rows.len()).is_some()});
        definition[direction] = json!(rows);
        definitions.push(definition);
    }
    let mut union_nodes: Vec<&Node> = union.values().collect();
    union_nodes.sort_by(|a, b| {
        // @param n: union row node.
        let rank = |n: &Node| union_rank.get(&n.id).copied().unwrap_or(2).min(2);
        (rank(a), codegraph_search::query_utils::is_test_path(&a.file_path), &a.file_path, a.start_line, &a.name, &a.id)
            .cmp(&(rank(b), codegraph_search::query_utils::is_test_path(&b.file_path), &b.file_path, b.start_line, &b.name, &b.id))
    });
    let mut out_rows = Vec::new();
    for node in page(union_nodes, offset, limit) {
        let mut value = serde_json::to_value(node)?;
        let (mut lines, recursive) = sites.get(&node.id).cloned().unwrap_or_default();
        lines.sort_unstable();
        lines.dedup();
        value["lines"] = json!(lines);
        value["recursive"] = json!(recursive);
        out_rows.push(value);
    }
    let mut result = json!({"symbol":symbol,"targets":grouped.groups.iter().map(|g|&g[0]).collect::<Vec<_>>(),"ambiguous":grouped.groups.len()>1,"aggregation":if grouped.groups.len()>1{"union"}else{"definition"},"filteredOut":grouped.filtered_out,"definitions":definitions,"edges":edges.values().collect::<Vec<_>>(),"total":union.len(),"limit":limit,"offset":offset,"nextOffset":next_offset(union.len(), offset, out_rows.len()),"truncated":next_offset(union.len(), offset, out_rows.len()).is_some() || truncated});
    result[direction] = json!(out_rows);
    Ok(result)
}
/// A caveat naming the files in `data` (any `filePath` in it) that changed on disk after their
/// last sync: the line numbers given for them are the index's and may be shifted (upstream
/// #3260). None when every file is as indexed.
pub fn drift_notice(cg: &CodeGraph, data: &Value) -> Option<String> {
    fn collect<'v>(value: &'v Value, out: &mut indexmap::IndexSet<&'v str>) {
        match value {
            Value::Object(map) => {
                for (key, v) in map {
                    match (key.as_str(), v) {
                        ("filePath", Value::String(path)) => {
                            out.insert(path);
                        }
                        _ => collect(v, out),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
            _ => {}
        }
    }
    let mut files = indexmap::IndexSet::new();
    collect(data, &mut files);
    // One query for every record beats one per file once an answer names many files, and the
    // stats (nearly all the cost, and slow on Windows) run on every core.
    let drifted: Vec<&str> = if files.len() > 32 {
        let records: HashMap<String, FileRecord> = cg.get_files().unwrap_or_default().into_iter().map(|r| (r.path.clone(), r)).collect();
        let named: Vec<(&str, Option<&FileRecord>)> = files.into_iter().map(|f| (f, records.get(f))).collect();
        let root = cg.project_root();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(named.len());
        let chunk = named.len().div_ceil(threads);
        let stale: Vec<bool> = std::thread::scope(|scope| {
            let workers: Vec<_> = named
                .chunks(chunk)
                .map(|part| scope.spawn(move || part.iter().map(|(_, r)| r.is_some_and(|r| is_record_stale_under(root, r, None))).collect::<Vec<bool>>()))
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
        });
        named.iter().zip(stale).filter(|(_, s)| *s).map(|((f, _), _)| *f).collect()
    } else {
        files.into_iter().filter(|f| is_file_stale_on_disk(cg, f, None)).collect()
    };
    (!drifted.is_empty()).then(|| {
        format!(
            "⚠ Changed on disk after the last index sync: {}. Line numbers for {} are as of that sync and may be shifted; `codegraphV sync` updates the index.",
            drifted.join(", "),
            if drifted.len() == 1 { "it" } else { "them" }
        )
    })
}

/// @param cg: indexed graph; @param args: symbol, file, limit and offset arguments; @param callers: incoming direction when true.
pub fn relations(cg: &CodeGraph, args: &Value, callers: bool) -> Result<ToolResult> {
    if let Err(e) = required(args, "symbol") {
        return Ok(ToolResult::text(e.message()));
    }
    let data = relation_data(cg, args, callers)?;
    if data["targets"].as_array().is_none_or(|a| a.is_empty()) {
        return Ok(ToolResult::not_found(format!(
            "No symbol found: {}",
            args["symbol"].as_str().unwrap_or_default()
        )));
    }
    let direction = if callers { "Callers" } else { "Callees" };
    let mut out = format!(
        "**{direction} of {}**\n\n",
        args["symbol"].as_str().unwrap()
    );
    if data["filteredOut"] == true {
        out.push_str("> File hint matched no definition; showing all matches.\n\n");
    }
    for definition in data["definitions"].as_array().unwrap() {
        let target: Node = serde_json::from_value(definition["definition"].clone())?;
        out.push_str(&format!("**{}**\n", location(&target)));
        let rows_key = if callers { "callers" } else { "callees" };
        let rows: Vec<&Value> = definition[rows_key].as_array().into_iter().flatten().collect();
        // A callee reached only by a type or value reference is not called (real-usage report
        // 0.0.14, finding 14): calls come first, the references after under their own heading.
        let group_ids: Vec<&Value> = definition["overloads"].as_array().into_iter().flatten().collect();
        // @param row: relation row being classified.
        let called = |row: &Value| {
            callers
                || data["edges"].as_array().into_iter().flatten().any(|e| {
                    group_ids.iter().any(|node| node["id"] == e["source"])
                        && e["target"] == row["id"]
                        && (matches!(e["kind"].as_str(), Some("calls" | "instantiates"))
                                && !(e["metadata"]["fnRef"].as_bool() == Some(true)
                                    && e["metadata"]["fnRefIdentity"].as_str() != Some("proven")))
                })
        };
        let (calls, references): (Vec<&Value>, Vec<&Value>) = rows.into_iter().partition(|row| called(row));
        for (i, row) in calls.iter().chain(references.iter()).enumerate() {
            if i == calls.len() {
                out.push_str("References (not calls):\n");
            }
            let name = row["name"].as_str().unwrap_or_default();
            let kind = row["kind"].as_str().unwrap_or_default();
            let file = row["filePath"].as_str().unwrap_or_default();
            // A caller is shown where it calls from; a callee where its declaration is, as the
            // call leads there (upstream 2909).
            let lines: Vec<u32> = if callers {
                row["lines"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|n| n as u32).collect()
            } else {
                row["startLine"].as_u64().map(|n| n as u32).into_iter().collect()
            };
            let shown: Vec<String> = lines.iter().take(10).map(u32::to_string).collect();
            let mut where_ = format!("{file}:{}", shown.join(", "));
            if lines.len() > 10 {
                where_.push_str(&format!(", +{} more", lines.len() - 10));
            }
            let recursive = if row["recursive"] == true { " — calls itself" } else { "" };
            out.push_str(&format!("- {name} ({kind}) - {where_}{recursive}\n"));
        }
        let total = definition["total"].as_u64().unwrap_or_default() as usize;
        let offset = definition["offset"].as_u64().unwrap_or_default() as usize;
        let shown = definition[rows_key].as_array().map_or(0, |a| a.len());
        if total == 0 {
            out.push_str("No recorded relationships.\n");
        } else if shown == 0 {
            out.push_str(&format!("Showing 0 of {total}; offset {offset} is past the end.\n"));
        } else if let Some(next) = definition["nextOffset"].as_u64() {
            out.push_str(&format!("Showing {}-{} of {total}; pass offset {next} for the next page.\n", offset + 1, offset + shown));
        } else if offset > 0 {
            out.push_str(&format!("Showing {}-{} of {total}.\n", offset + 1, offset + shown));
        }
        out.push('\n');
    }
    if let Some(notice) = drift_notice(cg, &data) {
        out.push_str(&notice);
        out.push('\n');
    }
    Ok(ToolResult::text(out))
}
/// The symbols an impact too long to list reaches: those that use the symbol itself or a member of it, by file, then those reached through them, by folder if they are too many. A file that imports the symbol is a row, not one of the row's symbols.
/// @param data: what `impact_data` gave. @param affected: its symbols.
fn impact_by_file(data: &Value, affected: &[Node]) -> Result<String> {
    let edges: Vec<Edge> = serde_json::from_value(data["edges"].clone())?;
    let targets: Vec<Node> = serde_json::from_value(data["targets"].clone())?;
    let mut own: HashSet<&str> = targets.iter().map(|n| n.id.as_str()).collect();
    loop {
        let before = own.len();
        own.extend(edges.iter().filter(|e| e.kind == EdgeKind::Contains && own.contains(e.source.as_str())).map(|e| e.target.as_str()).collect::<Vec<_>>());
        if own.len() == before {
            break;
        }
    }
    let users: HashSet<&str> =
        edges.iter().filter(|e| e.kind != EdgeKind::Contains && own.contains(e.target.as_str())).map(|e| e.source.as_str()).collect();
    let (direct, further): (Vec<&Node>, Vec<&Node>) =
        affected.iter().filter(|n| !own.contains(n.id.as_str())).partition(|n| users.contains(n.id.as_str()));
    let symbol = &data["symbol"];
    let mut out = String::new();
    for (title, nodes, room) in [("Use it directly", direct, LIST_CHARS), ("Reached through those", further, LIST_CHARS / 2)] {
        if nodes.is_empty() {
            continue;
        }
        let mut files: IndexMap<&str, Vec<&Node>> = IndexMap::new();
        for node in nodes {
            let symbols = files.entry(&node.file_path).or_default();
            if node.kind != NodeKind::File {
                symbols.push(node);
            }
        }
        files.sort_by(|a, _, b, _| {
            (codegraph_search::query_utils::is_test_path(a), a).cmp(&(codegraph_search::query_utils::is_test_path(b), b))
        });
        out.push_str(&format!("**{title}: {} in {}**\n", count_of(files.values().map(Vec::len).sum(), "symbol"), count_of(files.len(), "file")));
        let rows: Vec<String> = files
            .iter()
            .map(|(file, nodes)| {
                let symbols: Vec<String> = nodes.iter().map(|n| format!("{}:{}", n.name, n.start_line)).collect();
                format!("- {file}{}{}\n", if symbols.is_empty() { "" } else { ": " }, symbols.join(", "))
            })
            .collect();
        if rows.iter().map(|row| row.chars().count()).sum::<usize>() <= room {
            out.extend(rows);
        } else {
            let counted: Vec<(&str, usize)> = files.iter().map(|(file, nodes)| (*file, nodes.len())).collect();
            out.push_str(&folder_rows(&counted, room / 2));
            out.push_str(&if title == "Use it directly" {
                format!("One by one: codegraphV_callers(symbol: {symbol}, limit: 100).\n")
            } else {
                "What one of the symbols above reaches: codegraphV_impact with its name.\n".to_owned()
            });
        }
        out.push('\n');
    }
    Ok(out)
}

/// Files counted by folder, one line each, at the deepest level that fits. @param files: each file, with a number of symbols. @param room: most characters.
fn folder_rows(files: &[(&str, usize)], room: usize) -> String {
    let deepest = files.iter().map(|(file, _)| file.matches('/').count()).max().unwrap_or_default();
    let mut best = String::new();
    for level in 1..=deepest.max(1) {
        let mut folders: IndexMap<String, (usize, usize)> = IndexMap::new();
        for (file, count) in files {
            let parts: Vec<&str> = file.split('/').collect();
            let folder = if parts.len() == 1 { ".".to_owned() } else { parts[..level.min(parts.len() - 1)].join("/") };
            let entry = folders.entry(folder).or_default();
            entry.0 += 1;
            entry.1 += count;
        }
        folders.sort_keys();
        let rows: String = folders.iter().map(|(folder, (files, count))| format!("- {folder}/ — {}, {}\n", count_of(*files, "file"), count_of(*count, "symbol"))).collect();
        if !best.is_empty() && rows.chars().count() > room {
            break;
        }
        best = rows;
    }
    best
}
/// @param cg: indexed graph; @param args: symbol, file and depth arguments.
pub fn impact_data(cg: &CodeGraph, args: &Value) -> Result<Value> {
    let symbol = args["symbol"].as_str().unwrap_or_default();
    let nodes = lookup(cg, symbol)?;
    let grouped = group_definitions(&nodes, args["file"].as_str());
    let depth = number(args, "depth", 2, 1, 10) as u32;
    let mut all = IndexMap::new();
    let mut edges = IndexMap::new();
    let mut definitions = vec![];
    let mut truncated = false;
    let mut nodes_left = 10_000usize;
    let mut edges_left = 50_000usize;
    let mut roots_left = 64usize;
    for group in &grouped.groups {
        let mut affected = IndexMap::new();
        let mut es = IndexMap::new();
        for n in group {
            if nodes_left == 0 || roots_left == 0 {
                truncated = true;
                break;
            }
            roots_left -= 1;
            let graph = cg.traverser().get_impact_radius_bounded(&n.id, depth, nodes_left, edges_left, 100_000)?;
            nodes_left = nodes_left.saturating_sub(graph.nodes.len());
            edges_left = edges_left.saturating_sub(graph.edges.len());
            truncated |= graph.truncated == Some(true);
            for (id, n) in graph.nodes {
                all.insert(id.clone(), n.clone());
                affected.insert(id, n);
            }
            for e in graph.edges {
                let key = format!("{}|{}|{}", e.source, e.target, e.kind);
                if edges.get(&key).is_none_or(|existing| edge_priority(&e) < edge_priority(existing)) {
                    edges.insert(key.clone(), e.clone());
                }
                if es.get(&key).is_none_or(|existing| edge_priority(&e) < edge_priority(existing)) {
                    es.insert(key, e);
                }
            }
        }
        definitions.push(json!({"definition":group[0],"roots":group.iter().map(|n|&n.id).collect::<Vec<_>>(),"affected":affected.values().collect::<Vec<_>>(),"edges":es.values().collect::<Vec<_>>()}));
    }
    let mut result = json!({"symbol":symbol,"depth":depth,"targets":grouped.groups.iter().flatten().collect::<Vec<_>>(),"ambiguous":grouped.groups.len()>1,"filteredOut":grouped.filtered_out,"aggregation":if grouped.groups.len()>1{"union"}else{"definition"},"definitions":definitions,"affected":all.values().collect::<Vec<_>>(),"edges":edges.values().collect::<Vec<_>>(),"nodeCount":all.len(),"edgeCount":edges.len()});
    if truncated { result["truncated"] = json!(true); }
    Ok(result)
}
/// @param cg: indexed graph; @param args: symbol, file and depth arguments.
pub fn impact(cg: &CodeGraph, args: &Value) -> Result<ToolResult> {
    if let Err(e) = required(args, "symbol") {
        return Ok(ToolResult::text(e.message()));
    }
    let data = impact_data(cg, args)?;
    if data["targets"].as_array().unwrap().is_empty() {
        return Ok(ToolResult::not_found(format!("No symbol found: {}", args["symbol"].as_str().unwrap_or_default())));
    }
    let mut out = format!(
        "**Impact: {} affects {} symbols**\n\n",
        args["symbol"], data["nodeCount"]
    );
    if data["truncated"] == true {
        out.push_str("Impact truncated at a safety budget; use file to select a definition or reduce depth.\n\n");
    }
    let affected: Vec<Node> = serde_json::from_value(data["affected"].clone())?;
    let list: String = affected.iter().map(|n| format!("- {}\n", location(n))).collect();
    if list.chars().count() <= LIST_CHARS {
        out.push_str(&list);
    } else {
        out.push_str(&impact_by_file(&data, &affected)?);
    }
    if let Some(notice) = drift_notice(cg, &data) {
        out.push('\n');
        out.push_str(&notice);
        out.push('\n');
    }
    Ok(ToolResult::text(out))
}
/// Most characters of one answer: under the 50,000 past which Claude Code puts a tool's answer in a file.
const ANSWER_CHARS: usize = 37_500;
/// Most characters of a list, or of the bodies of several definitions: past it the answer says what is there and how to ask for one part, never half a body.
const LIST_CHARS: usize = 15_000;
/// Most callers or callees `node` lists: the longest page of `codegraphV_callers`.
const MAX_NODE_RELATIONS: usize = 100;
const MAX_NODE_BODIES: usize = 16;
const MAX_NODE_LIST: usize = 20;

fn top_folder(path: &str) -> &str {
    path.split_once('/').map(|(folder, _)| folder).unwrap_or("")
}

/// Every language, then every top-level folder within a language, then the rest in index order.
/// Keeps a late folder or a second language visible inside a 20-line list (upstream 1657).
fn definition_cap_order(nodes: &[Node]) -> Vec<usize> {
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    let mut languages = HashSet::new();
    for (i, node) in nodes.iter().enumerate() {
        if languages.insert(node.language) && seen.insert(i) {
            order.push(i);
        }
    }
    let mut folders = HashSet::new();
    for (i, node) in nodes.iter().enumerate() {
        if folders.insert((node.language, top_folder(&node.file_path))) && seen.insert(i) {
            order.push(i);
        }
    }
    order.extend((0..nodes.len()).filter(|i| seen.insert(*i)));
    order
}

/// Names what the list leaves out: `365 typescript in aaa_client/`, at most six groups.
fn describe_omitted(nodes: &[Node], omitted: &[usize]) -> String {
    let mut groups: IndexMap<(Language, &str), usize> = IndexMap::new();
    for &i in omitted {
        let node = &nodes[i];
        *groups.entry((node.language, top_folder(&node.file_path))).or_insert(0) += 1;
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let hidden: usize = groups.iter().skip(6).map(|group| group.1).sum();
    let shown: Vec<String> = groups
        .into_iter()
        .take(6)
        .map(|((language, folder), count)| {
            if folder.is_empty() {
                format!("{count} {} at the project root", language.as_str())
            } else {
                format!("{count} {} in {folder}/", language.as_str())
            }
        })
        .collect();
    let mut text = shown.join(", ");
    if hidden > 0 {
        text.push_str(&format!(", {hidden} elsewhere"));
    }
    text
}

/// @param cg: open project. @param args: tool arguments.
pub fn node(cg: &CodeGraph, args: &Value) -> Result<ToolResult> {
    let Some(symbol) = args["symbol"].as_str().filter(|s| !s.trim().is_empty()) else {
        return if let Some(file) = args["file"].as_str() {
            file_view(cg, file, args)
        } else {
            Ok(ToolResult::text(
                "Pass symbol, or file to read an indexed file.",
            ))
        };
    };
    let mut nodes = lookup(cg, symbol)?;
    if let Some(file) = args["file"].as_str() {
        let hint = file.replace('\\', "/").to_lowercase();
        let narrowed: Vec<_> = nodes
            .iter()
            .filter(|n| n.file_path.to_lowercase().contains(&hint))
            .cloned()
            .collect();
        if !narrowed.is_empty() {
            nodes = narrowed;
        }
    }
    if let Some(line) = args["line"].as_u64() {
        let containing: Vec<_> = nodes
            .iter()
            .filter(|n| n.start_line as u64 <= line && n.end_line as u64 >= line)
            .cloned()
            .collect();
        if !containing.is_empty() {
            nodes = containing;
        } else if let Some(n) = nodes
            .iter()
            .min_by_key(|n| (n.start_line as u64).abs_diff(line))
            .cloned()
        {
            nodes = vec![n];
        }
    }
    if nodes.is_empty() {
        return Ok(ToolResult::not_found(format!(
            "No symbol found: {symbol}. Try codegraphV_explore with nearby symbol names."
        )));
    }
    let total = nodes.len();
    let order = definition_cap_order(&nodes);
    // The first sixteen in index order keep their bodies, then the first definition of every
    // language the cap left out — so a late language is never hidden by an early folder.
    let mut chosen: Vec<usize> = (0..total.min(MAX_NODE_BODIES)).collect();
    let mut languages: HashSet<Language> = chosen.iter().map(|&i| nodes[i].language).collect();
    for (i, node) in nodes.iter().enumerate().skip(MAX_NODE_BODIES) {
        if languages.insert(node.language) {
            chosen.push(i);
        }
    }
    chosen.sort_unstable();
    let shown: HashSet<usize> = chosen.iter().copied().collect();
    let room = if total == 1 { ANSWER_CHARS } else { LIST_CHARS - LIST_CHARS / 5 };
    let mut bodies = String::new();
    let mut returned = 0;
    let mut left_out = Vec::new();
    for &i in &chosen {
        let body = definition_text(cg, &nodes[i], symbol, boolean(args, "includeCode", false), room)?;
        if returned > 0 && bodies.chars().count() + body.chars().count() > room {
            left_out.push(i);
        } else {
            bodies.push_str(&body);
            returned += 1;
        }
    }
    let mut rest: Vec<usize> = left_out.into_iter().chain(order.into_iter().filter(|i| !shown.contains(i))).collect();
    let listed: Vec<usize> = rest.drain(..rest.len().min(MAX_NODE_LIST)).collect();
    let omitted = rest;
    let mut out = String::new();
    if total > 1 {
        if returned == total {
            out.push_str(&format!("Returning {total} in full — pick the one you need\n\n"));
        } else {
            out.push_str(&format!(
                "**{total} definitions named \"{symbol}\"**\n\nReturning {returned} in full; {} more listed below\n\n",
                total - returned
            ));
        }
    }
    out.push_str(&bodies);
    if let Some(&first) = listed.first() {
        out.push_str("**Other definitions**\n");
        for &i in &listed {
            let n = &nodes[i];
            out.push_str(&format!("- `{}` ({}) — {}:{}\n", n.name, n.kind, n.file_path, n.start_line));
        }
        if !omitted.is_empty() {
            out.push_str(&format!(
                "- … +{} more: {}\n",
                omitted.len(),
                describe_omitted(&nodes, &omitted)
            ));
        }
        let n = &nodes[first];
        out.push_str(&format!("One of them: codegraphV_node(symbol: {symbol:?}, file: {:?}, line: {}).\n", n.file_path, n.start_line));
    }
    Ok(ToolResult::text(out))
}

/// What `node` says of one definition: where it is, its source or its members, and what calls it and what it calls. A file edited since its last sync has indexed ranges that no longer match its bytes, so its body is never a slice at them (upstream #1474).
/// @param cg: open project. @param n: the definition. @param symbol: the name asked for. @param code: whether to show the source. @param room: most characters.
fn definition_text(cg: &CodeGraph, n: &Node, symbol: &str, code: bool, room: usize) -> Result<String> {
    let stale = is_file_stale_on_disk(cg, &n.file_path, None);
    let mut out = format!(
        "**{}** ({})\n\n**Location:** {}:{}{}\n",
        n.name,
        n.kind,
        n.file_path,
        n.start_line,
        if stale { " — ⚠ as of the last index sync; the file has changed on disk since, so this line may be shifted" } else { "" }
    );
    if let Some(sig) = &n.signature {
        out.push_str(&format!("**Signature:** `{sig}`\n"));
    }
    if let Some(doc) = &n.docstring {
        if doc.chars().count() < 200 {
            out.push_str(doc);
            out.push('\n');
        }
    }
    let mut relations = String::new();
    for (label, tool, incoming) in [("Callers", "callers", true), ("Callees", "callees", false)] {
        let (mut rows, _) = cg.get_call_sites(&n.id, incoming, 10_000)?;
        if rows.is_empty() {
            continue;
        }
        let count = rows.len();
        if count > MAX_NODE_RELATIONS {
            rows.sort_by_cached_key(|row| relation_order(&row.node, &row.edges));
            rows.truncate(MAX_NODE_RELATIONS);
        }
        relations.push_str(&format!("\n**{label}:**\n"));
        for row in rows {
            let mut lines: Vec<u32> = if incoming {
                row.edges.iter().filter_map(|e| e.line).collect()
            } else {
                vec![row.node.start_line]
            };
            lines.sort_unstable();
            lines.dedup();
            let shown: Vec<String> = lines.iter().take(3).map(u32::to_string).collect();
            let mut detail = format!("{}:{}", row.node.file_path, shown.join(", "));
            if lines.len() > 3 {
                detail.push_str(&format!(", +{} more", lines.len() - 3));
            }
            if row.recursive {
                detail.push_str(", calls itself");
            }
            relations.push_str(&format!("- {} ({detail})\n", row.node.name));
        }
        if count > MAX_NODE_RELATIONS {
            relations.push_str(&format!(
                "- … +{} more: codegraphV_{tool}(symbol: {symbol:?}, file: {:?}, limit: 100, offset: {MAX_NODE_RELATIONS})\n",
                count - MAX_NODE_RELATIONS,
                n.file_path
            ));
        }
    }
    let room = room.saturating_sub(out.chars().count() + relations.chars().count() + 500);
    let source = if code && !stale { cg.get_code(&n.id)?.map(|source| number_lines(&source, n.start_line)) } else { None };
    match source {
        _ if code && stale => {
            out.push('\n');
            out.push_str(&stale_node_body(cg, n));
        }
        Some(source) if source.chars().count() <= room => {
            out.push_str(&format!("\n```{}\n{source}\n```\n", n.language));
        }
        Some(source) => {
            let members = member_rows(cg, n)?;
            out.push_str(&format!(
                "\nLines {}–{} hold {} characters, more than one answer.",
                n.start_line,
                n.end_line,
                source.chars().count()
            ));
            if members.is_empty() {
                let mut used = 0;
                let head: Vec<&str> = source
                    .split('\n')
                    .take_while(|line| {
                        used += line.chars().count() + 1;
                        used <= room
                    })
                    .collect();
                if !head.is_empty() {
                    out.push_str(&format!(" Its first lines:\n\n```{}\n{}\n```", n.language, head.join("\n")));
                }
                out.push_str(&format!("\nThe rest: codegraphV_node(file: {:?}, offset: {}).\n", n.file_path, n.start_line as usize + head.len()));
            } else {
                out.push_str(&format!(
                    " Its members; the source from any line on: codegraphV_node(file: {:?}, offset: {}).\n",
                    n.file_path, n.start_line
                ));
                push_within(&mut out, &members, room);
            }
        }
        None if code => {}
        None => push_within(&mut out, &member_rows(cg, n)?, room),
    }
    out.push_str(&relations);
    out.push('\n');
    Ok(out)
}

/// The members of a definition, a line each. @param cg: open project. @param n: the definition.
fn member_rows(cg: &CodeGraph, n: &Node) -> Result<Vec<String>> {
    let members = cg.get_children(&n.id)?.into_iter().filter(|c| !matches!(c.kind, NodeKind::Import | NodeKind::Export));
    Ok(members.map(|c| format!("- {}\n", location(&c))).collect())
}

/// Adds the lines that fit, and says how many did not. @param out: the answer. @param rows: the lines. @param room: most characters.
fn push_within(out: &mut String, rows: &[String], room: usize) {
    let mut used = 0;
    for (i, row) in rows.iter().enumerate() {
        used += row.chars().count();
        if used > room {
            out.push_str(&format!("- … +{} more\n", rows.len() - i));
            return;
        }
        out.push_str(row);
    }
}

/// The order callers and callees are listed in: proven calls first, then code before tests, by file and line.
/// @param node: the caller or callee. @param edges: its calls.
fn relation_order(node: &Node, edges: &[Edge]) -> (u8, bool, String, u32, String, String) {
    let rank = edges.iter().map(edge_priority).min().unwrap_or(2).min(2);
    let test = codegraph_search::query_utils::is_test_path(&node.file_path);
    (rank, test, node.file_path.clone(), node.start_line, node.name.clone(), node.id.clone())
}
/// Whole-file fallback caps for a drifted file: within them the file is shown whole and current.
const STALE_WHOLE_FILE_MAX_LINES: usize = 300;
const STALE_WHOLE_FILE_MAX_CHARS: usize = 12_000;

/// `node`'s body for a symbol whose file changed after its last sync: the whole current file when
/// it is small, else a notice. Never a slice at the indexed range.
fn stale_node_body(cg: &CodeGraph, n: &Node) -> String {
    let path = &n.file_path;
    if !CONFIG_LEAF_LANGUAGES.contains(&n.language.as_str()) {
        if let Some(source) = read_source(cg, path) {
            let body = source.trim_end_matches(['\n', '\r']);
            if body.chars().count() <= STALE_WHOLE_FILE_MAX_CHARS && body.split('\n').count() <= STALE_WHOLE_FILE_MAX_LINES {
                return format!(
                    "> ⚠ `{path}` changed on disk after it was last indexed, so the indexed line range for this symbol may no longer match. Showing the file's full current source instead (treat it as already Read):\n\n```{}\n{}\n```\n",
                    n.language,
                    number_lines(body, 1)
                );
            }
        }
    }
    format!("> ⚠ `{path}` changed on disk after it was last indexed: the indexed line range no longer reliably matches, so its body is omitted rather than risk showing another symbol's code. Current content: codegraphV_node(file: {path:?}), with offset and limit to narrow it. The next index sync picks up the change.\n")
}

/// Source with its line numbers. @param source: the lines. @param start: the number of the first.
fn number_lines(source: &str, start: u32) -> String {
    source
        .split('\n')
        .enumerate()
        .map(|(i, line)| format!("{}\t{}", start as usize + i, line.trim_end_matches('\r')))
        .collect::<Vec<_>>()
        .join("\n")
}
fn read_source(cg: &CodeGraph, file: &str) -> Option<String> {
    let abs = validate_path_within_root(cg.project_root(), file, ValidateOptions::default())?;
    std::fs::read_to_string(abs).ok()
}
/// @param cg: open project. @param file: indexed file. @param args: tool arguments.
pub fn file_view(cg: &CodeGraph, file: &str, args: &Value) -> Result<ToolResult> {
    let all = cg.get_files()?;
    let want = file
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_lowercase();
    let resolve = |want: &str| -> Vec<&FileRecord> {
        if let Some(f) = all.iter().find(|f| f.path.to_lowercase() == want) {
            return vec![f];
        }
        let suffix: Vec<_> = all
            .iter()
            .filter(|f| f.path.to_lowercase().ends_with(&format!("/{want}")))
            .collect();
        if !suffix.is_empty() {
            suffix
        } else {
            all.iter()
                .filter(|f| f.path.to_lowercase().contains(want))
                .collect()
        }
    };
    let mut found = resolve(&want);
    let mut args = args.clone();
    if found.is_empty() {
        if let Some(cap) =
            codegraph_jsre::re!(r"(?::(\d+)(?:-(\d+))?|#L(\d+)(?:-L?(\d+))?)$").captures(&want)
        {
            let suffix = cap.text(0).unwrap();
            let stripped = &want[..want.len() - suffix.len()];
            found = resolve(stripped);
            if !found.is_empty() {
                let start = cap
                    .text(1)
                    .or_else(|| cap.text(3))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1);
                if args.get("offset").is_none() {
                    args["offset"] = json!(start);
                }
                if args.get("limit").is_none() {
                    if let Some(end) = cap
                        .text(2)
                        .or_else(|| cap.text(4))
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|end| *end >= start)
                    {
                        args["limit"] = json!(end - start + 1);
                    }
                }
            }
        }
    }
    if found.len() != 1 {
        return Ok(ToolResult::text(if found.is_empty() {
            format!("No indexed file matches \"{file}\".")
        } else {
            format!(
                "\"{file}\" matches {} indexed files; pass a longer path:\n{}",
                found.len(),
                found
                    .iter()
                    .take(25)
                    .map(|f| format!("- {}", f.path))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }));
    }
    let f = found[0];
    let nodes = cg.get_nodes_by_file(&f.path)?;
    let deps = cg.get_file_dependents(&f.path)?;
    let mut out = format!(
        "**{}**{} — {} symbols, used by {} indexed files{}\n\n",
        f.path,
        if codegraph_search::query_utils::is_test_path(&f.path) { " · test file" } else { "" },
        nodes.len(),
        deps.len(),
        if deps.is_empty() {
            String::new()
        } else {
            format!(
                ": {}",
                deps.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
            )
        }
    );
    if boolean(&args, "symbolsOnly", false) || CONFIG_LEAF_LANGUAGES.contains(&f.language.as_str()) {
        if CONFIG_LEAF_LANGUAGES.contains(&f.language.as_str()) {
            out.push_str("**Keys (values withheld for safety)**\n");
        }
        for n in nodes
            .iter()
            .filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Export))
        {
            out.push_str(&format!(
                "- `{}` ({}) — :{}\n",
                n.name, n.kind, n.start_line
            ));
        }
        return Ok(ToolResult::text(out));
    }
    let Some(source) = read_source(cg, &f.path) else {
        out.push_str("Could not read current source within the project root; it may have moved since indexing.");
        return Ok(ToolResult::text(out));
    };
    let lines: Vec<_> = source.split('\n').collect();
    let offset = number(&args, "offset", 1, 1, usize::MAX);
    let limit = number(&args, "limit", 2000, 1, 2000);
    if offset > lines.len() {
        out.push_str(&format!(
            "Offset {offset} is past the end ({} lines).",
            lines.len()
        ));
        return Ok(ToolResult::text(out));
    }
    let mut shown = String::new();
    let mut too_long = Vec::new();
    let mut next = offset;
    let mut output_chars = out.chars().count() + 100;
    for (i, line) in lines.iter().enumerate().skip(offset - 1).take(limit) {
        let text = format!("{}\t{}\n", i + 1, line.trim_end_matches('\r'));
        let cost = text.chars().count();
        if cost > ANSWER_CHARS / 2 {
            too_long.push((i + 1, cost));
            next = i + 2;
            continue;
        }
        if output_chars + cost > ANSWER_CHARS {
            break;
        }
        output_chars += cost;
        shown.push_str(&text);
        next = i + 2;
    }
    out.push_str(&format!(
        "Lines {offset}–{} of {}. Treat this source as already Read.\n\n```{}\n{shown}```\n",
        next - 1,
        lines.len(),
        f.language
    ));
    if let Some((line, _)) = too_long.first() {
        let all: Vec<String> = too_long.iter().take(5).map(|(line, size)| format!("{line} ({size} characters)")).collect();
        out.push_str(&format!(
            "{} line(s) too long to show: {}. In fragments: codegraphV_explore(query: {:?}, column: 1).\n",
            too_long.len(),
            all.join(", "),
            format!("{}:{line}-{line}", f.path)
        ));
    }
    if next <= lines.len() {
        out.push_str(&format!(
            "Continue with codegraphV_node(file: {:?}, offset: {next}).",
            f.path
        ));
    }
    Ok(ToolResult::text(out))
}

#[derive(Debug, Clone, Copy)]
pub struct ExploreBudget {
    pub calls: usize,
    pub chars: usize,
    pub files: usize,
    pub per_file: usize,
}
pub fn explore_budget(files: usize) -> ExploreBudget {
    let calls = match files {
        0..500 => 1,
        500..5000 => 2,
        5000..15000 => 3,
        15000..25000 => 4,
        _ => 5,
    };
    let (chars, count, per_file) = match files {
        0..150 => (13000, 4, 3800),
        150..500 => (18000, 5, 3800),
        // Match the advertised inline ceiling; larger repositories get more calls,
        // rather than a response hosts may externalize or truncate.
        500..5000 => (24000, 8, 6500),
        _ => (24000, 8, 7000),
    };
    ExploreBudget {
        calls,
        chars,
        files: count,
        per_file,
    }
}
/// Definitions kept per query token: the token's best few, not every same-named symbol.
const NAMED_PER_TOKEN: usize = 3;

/// The definitions the query names, best first: one under a path the query also names
/// (`mpsc channel` → `sync/mpsc/…`), then one whose file defines more of the other named
/// symbols, then source over tests; a declaration beats a same-named member or variable.
/// Also returns the tokens nothing in the index defines.
fn named_definitions(cg: &CodeGraph, tokens: &[String], paths: &[String], pinned: &[String]) -> Result<(IndexMap<String, Node>, Vec<String>)> {
    // Exact file/range requests have no symbol tokens. Building every path's
    // scope segments here would do repository-wide work for a source continuation.
    if tokens.is_empty() {
        return Ok((IndexMap::new(), Vec::new()));
    }
    let segments: HashSet<String> = paths
        .iter()
        .flat_map(|p| p.split('/').map(|s| s.split('.').next().unwrap_or(s).to_lowercase()))
        .collect();
    let scopes: Vec<String> = tokens.iter().map(|t| t.to_lowercase()).filter(|t| segments.contains(t)).collect();
    let in_scope = |path: &str| {
        let lower = path.to_lowercase();
        scopes.iter().any(|s| lower.split('/').any(|seg| seg.split('.').next() == Some(s.as_str())))
    };
    let mut per_token: Vec<Vec<Node>> = Vec::new();
    for token in tokens {
        let mut hits: Vec<Node> = lookup(cg, token)?
            .into_iter()
            .filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Export | NodeKind::Parameter))
            .collect();
        if hits.iter().any(|n| pinned.contains(&n.file_path)) {
            hits.retain(|n| pinned.contains(&n.file_path));
        }
        per_token.push(hits);
    }
    // Count co-named definitions once per file and token, rather than rescanning
    // every overload inside the sorting comparator.
    let mut file_tokens = HashMap::<&str, usize>::new();
    for hits in &per_token {
        for file in hits.iter().map(|n| n.file_path.as_str()).collect::<HashSet<_>>() {
            *file_tokens.entry(file).or_default() += 1;
        }
    }
    let mut out = IndexMap::new();
    let mut undefined = Vec::new();
    for (i, hits) in per_token.iter().enumerate() {
        if hits.is_empty() {
            // A bare path word (`mpsc`) is a scope, not a missing definition.
            if !segments.contains(&tokens[i].to_lowercase()) {
                undefined.push(tokens[i].clone());
            }
            continue;
        }
        let mut ranked: Vec<&Node> = hits.iter().collect();
        ranked.sort_by_key(|n| {
            (
                !pinned.is_empty() && !pinned.contains(&n.file_path),
                !scopes.is_empty() && !in_scope(&n.file_path),
                // A declaration before a member that shares its name (an enum variant, a field).
                matches!(n.kind, NodeKind::EnumMember | NodeKind::Field | NodeKind::Property | NodeKind::Variable),
                std::cmp::Reverse(file_tokens.get(n.file_path.as_str()).copied().unwrap_or(0)),
                codegraph_search::is_test_file(&n.file_path),
                n.file_path.len(),
                n.start_line,
            )
        });
        for n in ranked.into_iter().take(NAMED_PER_TOKEN) {
            out.entry(n.id.clone()).or_insert_with(|| n.clone());
        }
    }
    Ok((out, undefined))
}

/// Whether `line` is a comment in `language`: a declaration keyword in prose (`/// the blank
/// class in a locale`) declares nothing.
fn is_comment_line(line: &str, language: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
        return true;
    }
    // Language ids as `codegraph_types::Language` spells them.
    let hash = matches!(language, "python" | "ruby" | "r" | "nix" | "yaml" | "terraform" | "properties");
    let dashes = matches!(language, "lua" | "luau");
    (hash && t.starts_with('#'))
        || (dashes && t.starts_with("--"))
        || (language == "erlang" && t.starts_with('%'))
        || (language == "vbnet" && t.starts_with('\''))
}

/// Declaration lines for names the parser did not see (a type inside `pin_project! { … }`).
/// Comment lines are prose, never the declaration.
fn declaration_lines(lines: &[&str], names: &[String], language: &str) -> Vec<u32> {
    let mut found = Vec::new();
    for name in names {
        let re = codegraph_jsre::Re::cached(
            &format!(
                r"\b(?:struct|enum|union|trait|class|interface|type|fn|def|func|function|const|static|let|var|val|object|protocol|module|record)\s+{}\b",
                codegraph_jsre::escape_regex(name)
            ),
            "",
        );
        if let Some(i) = lines.iter().position(|l| !is_comment_line(l, language) && re.is_match(l)) {
            found.push(i as u32 + 1);
        }
    }
    found
}

/// A plain lowercase word (`plan`, `run`, `mcp`): as often prose as a name.
fn is_plain_word(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|b| b.is_ascii_lowercase())
}

/// Code that is not the product: tests, examples, fixtures, benchmarks (Rust's `benches/` too).
fn is_non_production(path: &str) -> bool {
    codegraph_search::query_utils::is_test_file(path) || path.starts_with("benches/") || path.contains("/benches/")
}

/// Query words that ask for non-production code by name.
const NON_PRODUCTION_WORDS: &[&str] =
    &["test", "tests", "bench", "benches", "benchmark", "benchmarks", "spec", "specs", "example", "examples", "fixture", "fixtures"];

/// The named definitions the query reaches only through a plain word, listed in one line instead
/// of printed: every printed line stays in the agent's context for the rest of its session. One
/// outside the files the query names; or, when it names none, one whose file is a test or bench
/// file holding no other named symbol, beside production code the query also names. A definition
/// on the flow among the named symbols, or one a qualified or identifier-shaped token names,
/// keeps its source.
fn low_confidence_definitions(named: &IndexMap<String, Node>, tokens: &[String], pinned: &[String], on_flow: &HashSet<String>) -> HashSet<String> {
    let plain: HashSet<&str> = tokens.iter().map(String::as_str).filter(|t| is_plain_word(t)).collect();
    let candidate = |n: &Node| plain.contains(n.name.as_str()) && !on_flow.contains(&n.id);
    if !pinned.is_empty() {
        return named.values().filter(|n| candidate(n) && !pinned.contains(&n.file_path)).map(|n| n.id.clone()).collect();
    }
    if tokens.iter().any(|t| NON_PRODUCTION_WORDS.contains(&t.to_lowercase().as_str())) {
        return HashSet::new();
    }
    let mut names_in_file: HashMap<&str, HashSet<&str>> = HashMap::new();
    for n in named.values() {
        names_in_file.entry(n.file_path.as_str()).or_default().insert(n.name.as_str());
    }
    let out: HashSet<String> = named
        .values()
        .filter(|n| candidate(n) && is_non_production(&n.file_path) && names_in_file[n.file_path.as_str()].len() == 1)
        .map(|n| n.id.clone())
        .collect();
    let production_kept = named.values().any(|n| !out.contains(&n.id) && !is_non_production(&n.file_path));
    if production_kept { out } else { HashSet::new() }
}

/// The query's symbol tokens: words and `a.b` / `a::b` paths, deduplicated in order.
/// The query's words, each looked up as a name. A question's framing words
/// ("where", "is", "the") are dropped while another word is left to look up:
/// they name no code, and a method called `is` must not answer "where is X".
fn query_tokens(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let tokens: Vec<&str> = query
        .split(|c: char| !(codegraph_search::query_utils::is_query_word_char(c) || matches!(c, '_' | '$' | '.' | ':' | '#')))
        .map(|t| t.trim_matches(|c| matches!(c, '.' | ':')))
        .flat_map(codegraph_search::query_utils::split_at_cjk_switches)
        .filter(|t| t.chars().any(|c| c.is_alphabetic() || c == '_'))
        .filter(|t| seen.insert(t.to_string()))
        .collect();
    let framing = |t: &&str| codegraph_search::query_utils::QUESTION_WORDS.contains(t);
    let keep_all = tokens.iter().all(framing);
    tokens.into_iter().filter(|t| keep_all || !framing(t)).map(str::to_string).take(16).collect()
}

/// A question word as written, and the stem its uses are matched by.
struct QuestionWord {
    word: String,
    stem: String,
    /// Written as code (`fail_fast`, `parseToken`, `a.b`): one use is enough to list a line.
    code: bool,
}

/// Definitions a question in words brings forward (explore/question.rs).
const QUESTION_ANSWERS: usize = 8;

/// Most lines the "Lines that use the question's words" section lists.
const QUESTION_LINES_SHOWN: usize = 8;

/// The query tokens that can name what code does: no stop words, no words under three letters.
fn question_words(tokens: &[String]) -> Vec<QuestionWord> {
    let mut seen = HashSet::new();
    tokens
        .iter()
        .filter(|t| t.chars().count() >= 3)
        .filter(|t| !codegraph_search::query_utils::STOP_WORDS.contains(t.to_lowercase().as_str()))
        .filter(|t| seen.insert(t.to_lowercase()))
        .map(|t| {
            let lower = t.to_lowercase();
            // `parseToken`, `HashMap`: an inner capital in a word that also has lower case. An
            // all-capitals word (`JSON`, `HTTP`) is prose.
            let code = t.contains(['_', '.', ':']) || (t.chars().skip(1).any(char::is_uppercase) && t.chars().any(char::is_lowercase));
            let stem = if code {
                lower.clone()
            } else {
                ["ing", "ed", "es", "s"]
                    .iter()
                    .find_map(|suffix| lower.strip_suffix(suffix).filter(|rest| rest.chars().count() >= 4))
                    .unwrap_or(&lower)
                    .to_owned()
            };
            QuestionWord { word: t.clone(), stem, code }
        })
        .collect()
}

/// Does `line` (lower case) use `stem` as a word or the start of one? Letters and digits around
/// it end the match; `_` does not, so `batch` is used in `run_batch`.
fn uses_word(line: &str, stem: &str) -> bool {
    line.match_indices(stem).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric())
    })
}

/// Kinds whose body is read for the question's words; a class or file body is read through the
/// definitions it holds.
fn reads_body(kind: NodeKind) -> bool {
    !matches!(kind, NodeKind::File | NodeKind::Module | NodeKind::Namespace | NodeKind::Class | NodeKind::Struct
        | NodeKind::Interface | NodeKind::Trait | NodeKind::Enum | NodeKind::Import | NodeKind::Export)
}

/// What is shown of a file: its definitions and the places in it that matter.
type Shown = (Vec<Node>, Vec<Focus>);
/// A file and what is shown of it.
type FileShown = (String, Shown);
/// A line that uses the question's words: its file, its number, its text and the words.
type WordLine = (String, u32, String, Vec<String>);

/// For each file, how many of the question's words its listed definitions use, a definition's own name line not counted (so a function named like a word does not rank on its name alone); and the lines that use them, most words first.
/// @param cg: the open project; @param relevant: the files with their listed definitions; @param words: the question's words.
fn rank_by_question_words(
    cg: &CodeGraph,
    relevant: &IndexMap<String, Shown>,
    words: &[QuestionWord],
) -> (HashMap<String, usize>, Vec<WordLine>) {
    let mut order = HashMap::new();
    let mut found: Vec<(usize, usize, String, u32, String, Vec<String>)> = Vec::new();
    for (rank, (file, (listed_nodes, _))) in relevant.iter().enumerate() {
        let Ok(text) = std::fs::read_to_string(std::path::Path::new(cg.project_root()).join(file)) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        // Every definition of the file, not only the listed ones: the line that implements the
        // behaviour is often in a function the query does not name (finding 6).
        let nodes = cg.get_nodes_by_file(file).unwrap_or_else(|_| listed_nodes.clone());
        // The line that defines a word's namesake is its name, not a use of it.
        let name_lines: HashSet<u32> = nodes
            .iter()
            .filter(|n| words.iter().any(|w| n.name.to_lowercase() == w.word.to_lowercase()))
            .map(|n| n.start_line)
            .collect();
        let mut used = HashSet::new();
        let mut listed = HashSet::new();
        for n in nodes.iter().filter(|n| reads_body(n.kind)) {
            for number in n.start_line.max(1)..=n.end_line.min(lines.len() as u32) {
                if name_lines.contains(&number) || !listed.insert(number) {
                    continue;
                }
                let line = lines[number as usize - 1];
                let lower = line.to_lowercase();
                let matched: Vec<&QuestionWord> = words.iter().filter(|w| uses_word(&lower, &w.stem)).collect();
                if matched.is_empty() {
                    continue;
                }
                used.extend(matched.iter().map(|w| w.stem.clone()));
                if matched.len() >= 2 || matched.iter().any(|w| w.code) {
                    let names = matched.iter().map(|w| w.word.clone()).collect();
                    found.push((matched.len(), rank, file.clone(), number, line.trim().to_owned(), names));
                }
            }
        }
        order.insert(file.clone(), used.len());
    }
    found.sort_by(|a, b| {
        let file_order = |f: &str| std::cmp::Reverse(order.get(f).copied().unwrap_or(0));
        b.0.cmp(&a.0).then(file_order(&a.2).cmp(&file_order(&b.2))).then(a.1.cmp(&b.1)).then(a.3.cmp(&b.3))
    });
    let lines = found.into_iter().take(QUESTION_LINES_SHOWN).map(|(_, _, file, line, text, words)| (file, line, text, words)).collect();
    (order, lines)
}

/// Lines of each focus range taken before any range's full body.
const HEAD_LINES: u32 = 12;

/// A source range to show, most important first: a named definition, then an explicit line
/// anchor, then a step on the flow among the named symbols.
struct Focus {
    start: u32,
    end: u32,
}

/// Metadata may be abbreviated; source lines must always remain verbatim.
fn metadata_preview(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut preview: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

/// Explicit character pages for source lines that cannot fit as a whole. Pages
/// are independent of session deduplication and carry a content hash so an edit
/// cannot silently splice two different versions of a line together.
fn line_fragment(cg: &CodeGraph, file: &FileRecord, line_no: u32, args: &Value, budget: ExploreBudget) -> ToolResult {
    let Some(column) = args["column"].as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0) else {
        return ToolResult::text("column must be a positive integer (1-based Unicode character position).");
    };
    if args.get("sourceHash").is_some_and(|v| !v.is_string()) {
        return ToolResult::text("sourceHash must be the string returned with the previous fragment.");
    }
    if CONFIG_LEAF_LANGUAGES.contains(&file.language.as_str()) {
        return ToolResult::text("Configuration keys only; values withheld.");
    }
    if file.path.chars().count() > 1000 {
        return ToolResult::text("This indexed path is too long to display within the response budget.");
    }
    let Some(source) = read_source(cg, &file.path) else {
        return ToolResult::text("Source unavailable on disk within the project root.");
    };
    use sha2::{Digest, Sha256};
    let hash = format!("{:x}", Sha256::digest(source.as_bytes()));
    if args["sourceHash"].as_str().is_some_and(|old| old != hash) {
        return ToolResult::text("Source changed since the previous fragment. Restart this line at column 1 without sourceHash.");
    }
    let Some(line) = source.split('\n').nth(line_no.saturating_sub(1) as usize) else {
        return ToolResult::text("Requested line is outside the current source.");
    };
    let line = line.trim_end_matches('\r');
    let total = line.chars().count();
    let start = column - 1;
    if start >= total && !(start == 0 && total == 0) {
        return ToolResult::text(format!("Column {column} is past the end of this line ({total} characters)."));
    }
    let fragment: String = line.chars().skip(start).take(budget.per_file - 100).collect();
    let end = start + fragment.chars().count();
    // Source can itself contain Markdown fences. Choose a fence that cannot
    // terminate early, preferring the character with the shorter longest run.
    let run = |mark: char| fragment.split(|c| c != mark).map(str::len).max().unwrap_or(0);
    let (mark, longest) = if run('`') <= run('~') { ('`', run('`')) } else { ('~', run('~')) };
    let fence = mark.to_string().repeat(3.max(longest + 1));
    let mut out = format!(
        "**{}:{line_no} — columns {column}–{end} of {total}**\n\nVerbatim source fragment; positions count Unicode characters. Only these columns are shown.\n\n{fence}{}\n{fragment}\n{fence}\n",
        file.path, file.language
    );
    if end < total {
        let next = json!({"query":format!("{}:{line_no}-{line_no}", file.path), "column":end + 1, "sourceHash":hash});
        out.push_str(&format!("\nCall codegraphV_explore with these arguments. Next fragment: {next}\n"));
    } else {
        out.push_str("\nEnd of source line.\n");
    }
    ToolResult::text(out)
}

/// The changed-since-last-sync hint, as one sentence: "1 file changed since
/// the last sync; `codegraphV sync` indexes it." (plural for n files).
/// Shared by the B-01 stale-veto path and the empty-result path so the two
/// never drift apart.
fn changed_since_sync_hint(changes: usize) -> String {
    match changes {
        1 => "1 file changed since the last sync; `codegraphV sync` indexes it.".to_owned(),
        n => format!("{n} files changed since the last sync; `codegraphV sync` indexes them."),
    }
}

/// The source and the call paths of what a query names. Ranges are taken in priority order, each one's head first so that a long body cannot crowd out the rest, then the bodies that fit whole; the room the answer has left at the end finishes those that were cut.
/// @param cg: indexed graph; @param args: query, maxFiles, column and sourceHash; @param shown: the lines this session has been shown.
pub fn explore(
    cg: &CodeGraph,
    args: &Value,
    shown: &mut HashMap<String, HashSet<u32>>,
) -> Result<ToolResult> {
    let query = match required(args, "query") {
        Ok(s) => s,
        // B-02: an empty query is a caller error, not guidance. As a plain
        // text result the CLI printed it and still exited 0; as an error
        // the MCP caller sees isError and the CLI exits 1.
        Err(e) => return Ok(ToolResult::error(e.message())),
    };
    let files = cg.get_files()?;
    let paths: Vec<_> = files.iter().map(|f| f.path.clone()).collect();
    let budget = explore_budget(files.len());
    let extracted =
        codegraph_search::query_paths::extract_query_paths(query, &paths, &Default::default());
    if args.get("column").is_some() || args.get("sourceHash").is_some() {
        if extracted.line_anchors.len() != 1 || extracted.pinned_files.len() != 1
            || !extracted.stripped_query.trim().is_empty()
            || extracted.line_anchors[0].start != extracted.line_anchors[0].end {
            return Ok(ToolResult::text("For a source fragment, use query: \"path/to/file:LINE-LINE\" and column: 1 (or the returned next column)."));
        }
        let anchor = &extracted.line_anchors[0];
        if let Some(file) = files.iter().find(|f| f.path == anchor.file) {
            return Ok(line_fragment(cg, file, anchor.start, args, budget));
        }
    }
    let go_reader = GoPackageReader::new(cg.project_root());
    let go = |p: &str| go_reader.package_of(p);
    // B-01 Pilihan C: a question word with no posting (in the stem space `answer()` scores)
    // names nothing, so the call is a miss, not an answer with whatever shares another word
    // (`explore "zzzxqqq_format"` used to return `format_escaped_str`, exit 0). An
    // identifier-shaped word is always gated. A plain prose word is gated ONLY when the
    // query names nothing at all — no token names an indexed symbol or path, and no file
    // is pinned. A prose question that anchors on at least one name ("Cache answer plan,
    // which function decides a command is cacheable" — pinned by
    // explore_low_confidence) legitimately describes code with words the code never uses,
    // so its prose is not gated; an unanchored one ("zzzxqqq format") is a miss. The
    // anchor is the same `named`/`undefined` the rest of explore uses, so a token the
    // "No indexed symbol is named" label calls undefined is unanchored here too. `not_found`,
    // not an error: over MCP this stays success-shaped guidance, and the CLI exits 1.
    // A source-fragment lookup returns above, and a pure path query strips to no words,
    // so neither is gated.
    let tokens = query_tokens(&extracted.stripped_query);
    let (named, undefined) = named_definitions(cg, &tokens, &paths, &extracted.pinned_files)?;
    {
        let words = question_words(&tokens);
        // A token anchors the query when it has a definition (`named`), when it is a bare
        // path word (`named_definitions` leaves such a scope out of `undefined`), or when
        // the query pins a file.
        let anchored = !named.is_empty()
            || !extracted.pinned_files.is_empty()
            || undefined.len() < tokens.len();
        let mut gated: Vec<String> = words
            .iter()
            .filter(|w| w.code)
            .map(|w| w.word.clone())
            .collect();
        if !anchored {
            gated.extend(words.iter().filter(|w| !w.code).map(|w| w.word.clone()));
        }
        let missing = crate::explore::question::missing_words(cg, &gated);
        if !missing.is_empty() {
            let words =
                missing.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(", ");
            let veto = format!(
                "No indexed definition uses the word(s): {words}. Every word in an explore query must name something in the index; check the spelling, or use an exact symbol name or an indexed path."
            );
            // B-01 Pilihan A (Brian, 13 Dis 2026): a stale index makes a
            // missing posting inconclusive about the working tree, so the
            // staleness hint takes precedence over the veto diagnostic — but
            // not over the veto's safety property: still no retrieval, still
            // exit 1 (`not_found`). The veto diagnostic stays as secondary
            // information after the actionable hint. The check runs only on
            // the would-veto branch, so no staleness scan happens for queries
            // that pass the gate; no staleness information is computed
            // earlier in `explore()`, so the existing `get_changed_files()`
            // mechanism is consulted here directly. A lookup failure reads as
            // fresh (0), exactly as the empty-result path below does.
            let changes = cg
                .get_changed_files()
                .map(|c| c.added.len() + c.modified.len() + c.removed.len())
                .unwrap_or(0);
            if changes > 0 {
                return Ok(ToolResult::not_found(format!(
                    "{} {veto}",
                    changed_since_sync_hint(changes)
                )));
            }
            return Ok(ToolResult::not_found(veto));
        }
    }
    let flow = resolve_named_symbol_flow(
        cg.store().as_ref(),
        cg.store().as_ref(),
        &extracted.stripped_query,
        &NamedSymbolFlowOptions {
            preferred_files: extracted.pinned_files.clone(),
            ..Default::default()
        },
        Some(&go),
    )?;
    // Relevance search widens a query whose words are not all symbol names; when every token
    // names a definition it would only add listed neighbours, for most of the call's time.
    let graph = if !extracted.stripped_query.trim().is_empty() && (named.is_empty() || !undefined.is_empty()) {
        cg.find_relevant_context(
            &extracted.stripped_query,
            &FindRelevantContextOptions {
                max_nodes: Some(60),
                search_limit: Some(12),
                ..Default::default()
            },
        )?
    } else {
        Default::default()
    };
    // Definitions reached only through a plain word, away from the code asked about: one line
    // each at the end, kept out of the file list, the blast radius and the source.
    let on_flow: HashSet<String> = flow.chains.iter().flat_map(|c| c.steps.iter().map(|s| s.node.id.clone())).collect();
    let demoted_ids = low_confidence_definitions(&named, &tokens, &extracted.pinned_files, &on_flow);
    let demoted: Vec<Node> = named.values().filter(|n| demoted_ids.contains(&n.id)).cloned().collect();
    let named: IndexMap<String, Node> = named.into_iter().filter(|(id, _)| !demoted_ids.contains(id)).collect();
    // Files in order of importance; each with the symbols to list and the ranges to show.
    let mut relevant = IndexMap::<String, Shown>::new();
    // @param relevant: the files collected; @param n: the symbol to list; @param focus: whether its range is shown.
    let add = |relevant: &mut IndexMap<String, Shown>, n: &Node, focus: bool| {
        let (list, ranges) = relevant.entry(n.file_path.clone()).or_default();
        if !list.iter().any(|v| v.id == n.id) {
            list.push(n.clone());
        }
        if focus {
            ranges.push(Focus { start: n.start_line, end: n.end_line });
        }
    };
    // Explicit files and ranges must not lose their place to unrelated symbols.
    for file in &extracted.pinned_files {
        relevant.entry(file.clone()).or_default();
    }
    for n in named.values() {
        add(&mut relevant, n, true);
    }
    let mut out = format!("**Explore: {}**\n\n", metadata_preview(query, 240));
    if !extracted.unresolved_path_spans.is_empty() {
        let missing = extracted.unresolved_path_spans.iter()
            .map(|path| format!("`{}`", metadata_preview(path, 160)))
            .collect::<Vec<_>>().join(", ");
        out.push_str(&format!("No indexed file matches requested path(s): {missing}. Check the indexed path; any results below match the remaining query terms.\n\n"));
    }
    // A query whose names define nothing used to list whatever shared one of its words, as if it
    // matched (real-usage report 0.0.14, finding 13). Say so first, and which words the results share.
    if named.is_empty() && demoted.is_empty() && flow.chains.is_empty() && !undefined.is_empty()
        && extracted.pinned_files.is_empty() && extracted.line_anchors.is_empty()
    {
        let names = undefined.iter().map(|t| format!("`{}`", metadata_preview(t, 80))).collect::<Vec<_>>().join(", ");
        let shared = cg
            .get_explore_miss_diagnostics(&extracted.stripped_query)
            .map(|d| d.matched)
            .unwrap_or_default();
        let words = if shared.is_empty() {
            String::new()
        } else {
            format!(" Results below only share the word(s): {}.", shared.join(", "))
        };
        out.push_str(&format!("No indexed symbol is named {names}.{words}\n\n"));
    }
    if !flow.chains.is_empty() {
        out.push_str("**Flow among named symbols**\n\n");
        let mut omitted_chains = 0;
        for chain in &flow.chains {
            let mut chain_text = String::new();
            for (i, step) in chain.steps.iter().enumerate() {
                chain_text.push_str(&format!(
                    "{}{}{}\n",
                    if i == 0 { "- " } else { "  → " },
                    location(&step.node),
                    step.edge.as_ref().map(hop).unwrap_or_default()
                ));
                add(&mut relevant, &step.node, true);
            }
            // Never cut a chain mid-path: an omitted hop could imply a false connection.
            chain_text.push('\n');
            if out.chars().count() + chain_text.chars().count() <= budget.chars / 4 {
                out.push_str(&chain_text);
            } else {
                omitted_chains += 1;
            }
        }
        if omitted_chains > 0 {
            out.push_str(&format!("{omitted_chains} further flow paths omitted; query their endpoints separately.\n\n"));
        }
    }
    // Blast radius (upstream's always-on section): for the named symbols, who calls them and
    // which tests cover them, so the agent knows what to update before editing. Locations only.
    if !named.is_empty() {
        let mut scope = graph.clone();
        scope.nodes.retain(|id, _| !demoted_ids.contains(id));
        for n in named.values() {
            scope.nodes.entry(n.id.clone()).or_insert_with(|| n.clone());
        }
        let leading: Vec<String> = named.values().map(|n| n.id.clone()).collect();
        let blast = build_blast_radius_section(cg, &scope, &leading);
        if !blast.is_empty() {
            out.push_str(&blast);
            out.push('\n');
        }
    }
    for anchor in &extracted.line_anchors {
        relevant.entry(anchor.file.clone()).or_default();
    }
    for n in flow.named.values().chain(graph.nodes.values()) {
        if !demoted_ids.contains(&n.id) {
            add(&mut relevant, n, false);
        }
    }
    // A question of several words: the files whose code uses more of them come first, and the
    // lines that use them are listed with the words they matched (real-usage report 0.0.14,
    // findings 1, 4, 5, 6: an unrelated same-name function ranked first and the implementing
    // line was never shown). Pinned files and line anchors keep their place.
    // Only a question that names code (`fail_fast`) among words that name nothing: on prose
    // alone, common words ("lock", "task", "wait") pushed the answer out of the budget, and on
    // a query of names alone the section only added tokens (explore-eval on #195: behavior
    // recall 0.375 -> 0.333, named-query median tokens 1530 -> 1703).
    if extracted.line_anchors.is_empty() && !undefined.is_empty() {
        let words = question_words(&tokens);
        if words.len() >= 2 && words.iter().any(|w| w.code) {
            let (order, lines) = rank_by_question_words(cg, &relevant, &words);
            let pinned = &extracted.pinned_files;
            // The definitions whose code answers the prose words (BM25F, as below) are shown with
            // their source in the files they already lead: on explore-eval, the `from_str`
            // question listed test lines and never showed the `end` that rejects trailing input.
            let plain: Vec<String> = words.iter().map(|w| w.word.clone()).collect();
            for (n, _) in crate::explore::question::answer(cg, &plain, QUESTION_ANSWERS) {
                if relevant.contains_key(&n.file_path) && !demoted_ids.contains(&n.id) {
                    add(&mut relevant, &n, true);
                }
            }
            let mut entries: Vec<(usize, FileShown)> = relevant.into_iter().enumerate().collect();
            entries.sort_by_key(|(i, (file, _))| (!pinned.contains(file), std::cmp::Reverse(order.get(file).copied().unwrap_or(0)), *i));
            relevant = entries.into_iter().map(|(_, entry)| entry).collect();
            if !lines.is_empty() {
                out.push_str("**Lines that use the question's words**\n\n");
                for (file, line, text, matched) in lines {
                    out.push_str(&format!("- {file}:{line} `{}` ({})\n", metadata_preview(&text, 160), matched.join(", ")));
                }
                out.push('\n');
            }
        } else if words.len() >= 2 && extracted.pinned_files.is_empty() {
            // A question in words alone: the definitions whose name, path, docs and body answer
            // it (BM25F, explore/question.rs) lead, with their source. Definitions its words name
            // compete on the same score rather than going first: in prose, "value", "string" or
            // "sender" name a field as often as the code asked about (explore-eval on #200: such
            // fields filled the file budget). A field or variable a plain word names is dropped.
            let plain: Vec<String> = words.iter().map(|w| w.word.clone()).collect();
            let answers = crate::explore::question::answer(cg, &plain, QUESTION_ANSWERS);
            if !answers.is_empty() {
                let answer_ids: HashSet<&str> = answers.iter().map(|(n, _)| n.id.as_str()).collect();
                let plain_tokens: HashSet<&str> = tokens.iter().map(String::as_str).filter(|t| is_plain_word(t)).collect();
                let noise = |n: &Node| {
                    !answer_ids.contains(n.id.as_str())
                        && plain_tokens.contains(n.name.as_str())
                        && matches!(n.kind, NodeKind::Field | NodeKind::Property | NodeKind::Variable | NodeKind::EnumMember)
                };
                let mut answer_rank: HashMap<String, usize> = HashMap::new();
                for (i, (n, _)) in answers.iter().enumerate() {
                    answer_rank.entry(n.file_path.clone()).or_insert(i);
                    if !demoted_ids.contains(&n.id) {
                        add(&mut relevant, n, true);
                    }
                }
                let mut entries: Vec<(usize, FileShown)> = relevant
                    .into_iter()
                    .filter_map(|(file, (nodes, focus))| {
                        let dropped: Vec<&Node> = nodes.iter().filter(|n| noise(n)).collect();
                        let focus: Vec<Focus> = focus.into_iter().filter(|f| !dropped.iter().any(|n| n.start_line == f.start && n.end_line == f.end)).collect();
                        let nodes: Vec<Node> = nodes.iter().filter(|n| !noise(n)).cloned().collect();
                        (!nodes.is_empty() || !focus.is_empty()).then_some((file, (nodes, focus)))
                    })
                    .enumerate()
                    .collect();
                entries.sort_by_key(|(i, (file, _))| (answer_rank.get(file).copied().unwrap_or(usize::MAX), *i));
                relevant = entries.into_iter().map(|(_, entry)| entry).collect();
            }
        }
    }
    if relevant.is_empty() {
        if !extracted.unresolved_path_spans.is_empty() {
            return Ok(ToolResult::text(out));
        }
        // An edit since the last sync is the likeliest reason a real name is missing.
        let changes = cg.get_changed_files().map(|c| c.added.len() + c.modified.len() + c.removed.len()).unwrap_or(0);
        let unsynced = if changes == 0 {
            String::new()
        } else {
            format!(" {}", changed_since_sync_hint(changes))
        };
        return Ok(ToolResult::text(format!("No indexed symbols or files match \"{}\". Try exact symbol names or indexed paths.{unsynced}", metadata_preview(query, 240))));
    }
    let max_files = number(args, "maxFiles", budget.files, 1, 20);
    let mut omitted = vec![];
    // Files edited since their last sync (upstream #1474), for the line-number caveat at the end.
    let mut drifted: Vec<String> = Vec::new();
    let mut parts: Vec<(usize, SourcePart)> = Vec::new();
    let mut sources = 0;
    for (index, (file, (mut nodes, focus))) in relevant.into_iter().enumerate() {
        // Reserve complete metadata, a continuation containing the path twice,
        // and the response footer before admitting a file. Source has its own budget.
        let notice_reserve = file.chars().count() * 3 + 800;
        if index >= max_files || out.chars().count() + sources + 1200 + notice_reserve + 1000 > budget.chars {
            omitted.push(file);
            continue;
        }
        let mut header = format!("**{file}**\n");
        if header.chars().count() > 1000 {
            omitted.push(file);
            continue;
        }
        nodes.sort_by_key(|n| n.start_line);
        let mut listed = 0;
        for n in nodes.iter().take(12) {
            let row = format!(
                "- {} ({}) :{}–{}{}\n",
                n.name,
                n.kind,
                n.start_line,
                n.end_line,
                n.signature
                    .as_deref()
                    // A focused definition's signature is in its verbatim source.
                    // Keep signatures for context-only symbols whose body isn't shown.
                    .filter(|_| !focus.iter().any(|f| f.start == n.start_line))
                    .map(|s| format!(" `{}`", metadata_preview(s.lines().next().unwrap_or(""), 160)))
                    .unwrap_or_default()
            );
            if header.chars().count() + row.chars().count() > 1000 {
                break;
            }
            header.push_str(&row);
            listed += 1;
        }
        if nodes.len() > listed {
            header.push_str(&format!("{} more symbols; query this file for source.\n", nodes.len() - listed));
        }
        // A precise continuation needs source, not a repeated dependency listing.
        // Symbol/whole-file queries still return the relationship summary.
        let source_only = extracted.stripped_query.trim().is_empty()
            && extracted.line_anchors.iter().any(|a| a.file == file);
        let deps = if source_only { Vec::new() } else { cg.get_file_dependents(&file)? };
        if !deps.is_empty() {
            // A view depends on a helper across a layer, and is easily outnumbered by
            // same-language dependents: "which views use this?" gets its own slot (upstream
            // 97492056).
            let template_view = codegraph_jsre::re!(r"\.(?:cshtml|razor|vue|svelte|astro)$", "i");
            let (views, code): (Vec<&String>, Vec<&String>) = deps.iter().partition(|d| template_view.is_match(d));
            let push_capped = |header: &mut String, part: String| {
                if header.chars().count() + part.chars().count() > 1180 {
                    return false;
                }
                header.push_str(&part);
                true
            };
            header.push_str(&format!("Used by {} files", deps.len()));
            for (i, dep) in code.iter().take(8).enumerate() {
                if !push_capped(&mut header, format!("{}{dep}", if i == 0 { ": " } else { ", " })) {
                    break;
                }
            }
            if !views.is_empty() {
                let lead = format!("{} {} view{}", if code.is_empty() { ":" } else { ";" }, views.len(), if views.len() == 1 { "" } else { "s" });
                if push_capped(&mut header, lead) {
                    for (i, view) in views.iter().take(4).enumerate() {
                        if !push_capped(&mut header, format!("{}{view}", if i == 0 { ": " } else { ", " })) {
                            break;
                        }
                    }
                    if views.len() > 4 {
                        push_capped(&mut header, format!(" +{}", views.len() - 4));
                    }
                }
            }
            header.push('\n');
        }
        out.push_str(&header);
        out.push('\n');
        let Some(record) = files.iter().find(|f| f.path == file) else {
            continue;
        };
        if CONFIG_LEAF_LANGUAGES.contains(&record.language.as_str()) {
            out.push_str("Configuration keys only; values withheld.\n\n");
            continue;
        }
        // A file named only as context is listed, not printed; a pinned file with nothing
        // named in it is printed from the top.
        let pinned = extracted.pinned_files.contains(&file);
        if focus.is_empty() && !pinned && undefined.is_empty() {
            out.push('\n');
            continue;
        }
        let Some(source) = read_source(cg, &file) else {
            out.push_str("Source unavailable on disk.\n\n");
            continue;
        };
        let lines: Vec<_> = source.split('\n').collect();
        let last = lines.len() as u32;
        let mut focus = focus;
        for line in declaration_lines(&lines, &undefined, record.language.as_str()) {
            focus.push(Focus { start: line, end: line + HEAD_LINES });
        }
        if focus.is_empty() && !pinned {
            out.push('\n');
            continue;
        }
        let anchored: Vec<_> = extracted.line_anchors.iter().filter(|a| a.file == file).collect();
        let explicit_range = !anchored.is_empty();
        // A continuation is an exact range. Adding leading context here can spend
        // every page on the same lines and prevent a fresh CLI call from advancing.
        let mut ranges: Vec<(u32, u32)> = if explicit_range {
            anchored.iter().map(|a| (a.start.max(1), a.end.min(last))).collect()
        } else if focus.is_empty() {
            vec![(1, last)]
        } else {
            focus.iter().map(|f| around(&lines, f.start, f.end)).collect()
        };
        // A file edited since its last sync: its indexed ranges no longer match its bytes, and a
        // slice at them can be another symbol's code under the asked name (upstream #1474). It is
        // shown whole when it fits, else left out. An explicit range is current lines already.
        if !explicit_range && is_file_stale_on_disk(cg, &file, Some(&source)) {
            drifted.push(file.clone());
            let whole: usize = lines
                .iter()
                .enumerate()
                .map(|(i, l)| format!("{}\t{}\n", i + 1, l.trim_end_matches('\r')).chars().count())
                .sum();
            let room = (budget.chars - 1000).saturating_sub(out.chars().count() + sources + 32 + record.language.as_str().len() + notice_reserve);
            if whole > budget.per_file || whole > room {
                out.push_str(&format!("⚠ Changed on disk after the last index sync: source omitted, since its indexed line ranges no longer match its lines. Its current source: codegraphV_explore(query: \"{file}:1-{last}\").\n\n"));
                continue;
            }
            ranges = vec![(1, last)];
        }
        // Scope emission state to project, file, and current content. An edit must be shown again.
        use sha2::{Digest, Sha256};
        let key = format!(
            "{}:{file}:{:x}",
            cg.project_root(),
            Sha256::digest(source.as_bytes())
        );
        let prefix = format!("{}:{file}:", cg.project_root());
        shown.retain(|old, _| !old.starts_with(&prefix) || old == &key);
        let seen = shown.get(&key).filter(|_| !explicit_range).cloned().unwrap_or_default();
        let framing = 32 + record.language.as_str().len();
        let room = (budget.chars - 1000).saturating_sub(out.chars().count() + sources + framing + notice_reserve);
        let limit = budget.per_file.min(room);
        let mut part = SourcePart {
            fill: explicit_range || focus.is_empty(),
            seen,
            file,
            key,
            language: record.language.to_string(),
            explicit_range,
            ranges,
            longest_line: budget.per_file,
            taken: std::collections::BTreeMap::new(),
            oversized: std::collections::BTreeMap::new(),
            used: 0,
            endless: false,
            last,
            source: String::new(),
        };
        for (start, end) in part.ranges.clone() {
            part.take(&lines, start, end.min(start.saturating_add(HEAD_LINES)), limit);
        }
        part.complete(&lines, limit);
        for (start, end) in part.ranges.clone() {
            if part.fill || budget.chars.checked_sub(1).is_some_and(|left| part.fits(&lines, start, end, left)) {
                part.take(&lines, start, end, limit);
            }
        }
        part.settle(&lines, budget);
        part.source = source;
        sources += part.text().chars().count();
        parts.push((out.len(), part));
    }
    if !demoted.is_empty() {
        out.push_str("**Also named, source not shown** (a plain query word defined away from the code asked about; its source: codegraphV_explore with the range as the query):\n");
        for n in demoted.iter().take(8) {
            out.push_str(&format!("- {} ({}) — {}:{}-{}\n", n.name, n.kind, n.file_path, n.start_line, n.end_line));
        }
        if demoted.len() > 8 {
            out.push_str(&format!("- … +{} more\n", demoted.len() - 8));
        }
        out.push('\n');
    }
    if !omitted.is_empty() {
        let mut paths = String::new();
        for file in omitted.iter().take(8) {
            let part = format!("{}{file}", if paths.is_empty() { "" } else { ", " });
            if paths.chars().count() + part.chars().count() > 700 {
                break;
            }
            paths.push_str(&part);
        }
        out.push_str(&format!("Additional relevant files ({}): {paths}. Continue with another codegraphV_explore using their symbols or paths.\n", omitted.len()));
    }
    if !drifted.is_empty() {
        out.push_str(&format!(
            "> ⚠ Changed on disk after the last index sync: {}. Line numbers for {} elsewhere in this response (flow steps, symbol lists) may be shifted until the next sync.\n",
            drifted.join(", "),
            if drifted.len() == 1 { "it" } else { "them" }
        ));
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(&format!("Treat returned source as already Read. Explore budget for this project: {} call(s).", budget.calls));
    let mut left = budget.chars.saturating_sub(out.chars().count() + sources);
    for (_, part) in &mut parts {
        left = left.saturating_sub(part.grow(left, budget));
    }
    let mut text = String::with_capacity(out.len() + sources * 2);
    let mut from = 0;
    for (at, part) in &parts {
        text.push_str(&out[from..*at]);
        text.push_str(&part.text());
        shown.entry(part.key.clone()).or_default().extend(part.taken.keys());
        from = *at;
    }
    text.push_str(&out[from..]);
    Ok(ToolResult::text(text))
}

/// The source lines chosen from one file of an explore answer.
struct SourcePart {
    file: String,
    /// Names the file and its current content in the session's record of lines shown.
    key: String,
    language: String,
    source: String,
    /// How many lines the source has.
    last: u32,
    /// The query names lines of this file rather than a symbol in it.
    explicit_range: bool,
    /// The file itself was asked for: as much of it as fits is worth showing, not only what completes a body.
    fill: bool,
    /// The ranges to show, most important first.
    ranges: Vec<(u32, u32)>,
    /// Lines shown earlier in this session.
    seen: HashSet<u32>,
    /// Longest line shown, in characters with its number.
    longest_line: usize,
    /// The lines chosen, with their numbers.
    taken: std::collections::BTreeMap<u32, String>,
    /// Lines longer than `longest_line`, and their lengths.
    oversized: std::collections::BTreeMap<u32, usize>,
    /// Characters of the lines chosen, with the marks between them.
    used: usize,
    /// The first range not shown whole is longer than an answer of its own.
    endless: bool,
}

/// The mark between two lines that do not follow one another.
const GAP: &str = "…\n";

impl SourcePart {
    /// Whether a line of a range is still to be shown. @param line_no: its number.
    fn wants(&self, line_no: u32) -> bool {
        !self.seen.contains(&line_no) && !self.taken.contains_key(&line_no) && !self.oversized.contains_key(&line_no)
    }

    /// Takes the lines `start` to `end` in order until `limit` characters are used, the marks between lines that do not follow one another counted. A line longer than any answer is noted and passed over, so that the definitions after it still come.
    /// @param lines: the file's lines. @param start: first line. @param end: last line. @param limit: most characters of this file.
    fn take(&mut self, lines: &[&str], start: u32, end: u32, limit: usize) {
        for line_no in start..=end.min(lines.len() as u32) {
            if !self.wants(line_no) {
                continue;
            }
            let cost = source_cost(lines, line_no);
            if cost > self.longest_line {
                self.oversized.insert(line_no, cost);
                continue;
            }
            let before = self.taken.range(..line_no).next_back().map(|(n, _)| *n);
            let after = self.taken.range(line_no..).next().map(|(n, _)| *n);
            let gap = GAP.chars().count();
            let new_gaps = usize::from(before.is_some_and(|n| line_no > n + 1)) + usize::from(after.is_some_and(|n| n > line_no + 1));
            let old_gap = usize::from(before.zip(after).is_some_and(|(a, b)| b > a + 1));
            let next_used = self.used + cost + new_gaps * gap - old_gap * gap;
            if next_used > limit {
                break;
            }
            self.used = next_used;
            let line = lines[line_no.saturating_sub(1) as usize].trim_end_matches('\r');
            self.taken.insert(line_no, format!("{line_no}\t{line}\n"));
        }
    }

    /// Check the remaining lines without formatting them, stopping as soon as one exceeds the budget.
    /// @param lines: file contents. @param start: first line. @param end: last line. @param left: available characters.
    fn fits(&self, lines: &[&str], start: u32, end: u32, left: usize) -> bool {
        (start..=end.min(self.last)).filter(|&n| self.wants(n))
            .try_fold(left, |space, n| space.checked_sub(source_cost(lines, n))).is_some()
    }

    /// Takes the rest of each range that then still fits, so that no body ends a few lines short.
    /// @param lines: the file's lines. @param limit: most characters of this file.
    fn complete(&mut self, lines: &[&str], limit: usize) {
        for (start, end) in self.ranges.clone() {
            if limit.checked_sub(self.used + GAP.chars().count()).is_some_and(|left| self.fits(lines, start, end, left)) {
                self.take(lines, start, end, limit);
            }
        }
    }

    /// Shows more of the file with room the answer has left (a file with nothing shown yet also needs its fence): bodies that then are whole, all that fits of a file asked for as such, and of a body too long for that no more than a file's usual share.
    /// Returns how much longer the text became. @param left: characters free in the answer. @param budget: the sizes of an answer.
    fn grow(&mut self, left: usize, budget: ExploreBudget) -> usize {
        if self.next_missing().is_none() {
            return 0;
        }
        let before = self.text().chars().count();
        let source = std::mem::take(&mut self.source);
        let lines: Vec<&str> = source.split('\n').collect();
        let limit = self.used + left.saturating_sub(32 + self.language.len());
        self.complete(&lines, limit);
        let limit = if self.fill { limit } else { limit.min(budget.per_file) };
        for (start, end) in self.ranges.clone() {
            self.take(&lines, start, end, limit);
        }
        self.settle(&lines, budget);
        self.source = source;
        self.text().chars().count().saturating_sub(before)
    }

    /// Notes whether the first range not shown whole could be, in an answer of its own. @param lines: the file's lines. @param budget: the sizes of an answer.
    fn settle(&mut self, lines: &[&str], budget: ExploreBudget) {
        let missing = self.next_missing();
        self.endless = !self.fill
            && self.ranges.iter().any(|&(start, end)| missing.is_some_and(|n| start <= n && n <= end) && !self.fits(lines, start, end, budget.chars));
    }

    /// What the answer says of the file: its source, and what of it is not shown and how to get it.
    fn text(&self) -> String {
        let (file, last, next_missing) = (&self.file, self.last, self.next_missing());
        let mut out = String::new();
        if !self.taken.is_empty() {
            out.push_str(&format!("```{}\n", self.language));
            let lines: Vec<&str> = self.source.split('\n').collect();
            let mut previous = 0;
            for (&line_no, text) in &self.taken {
                let skipped = lines.get(previous as usize..line_no as usize - 1).unwrap_or_default();
                if previous != 0 && skipped.iter().any(|l| !l.trim().is_empty()) {
                    out.push_str(GAP);
                }
                out.push_str(text);
                previous = line_no;
            }
            out.push_str("```\n");
        } else if next_missing.is_none() && self.oversized.is_empty() {
            if self.ranges.iter().any(|(start, end)| start <= end && *start <= last) {
                out.push_str("Requested source was already shown in this session.\n");
            } else {
                out.push_str(&format!("Requested range is outside the current source ({last} lines).\n"));
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
        if let Some(first) = self.oversized.keys().next() {
            let examples = self.oversized.iter().take(3)
                .map(|(line, size)| format!("{line} ({size} characters with line number)"))
                .collect::<Vec<_>>().join(", ");
            let fragment_query = format!("{file}:{first}-{first}");
            out.push_str(&format!("{} source line(s) exceed the per-file response budget: {examples}. They are not marked as read. Read the first in fragments with codegraphV_explore(query: {fragment_query:?}, column: 1).\n\n", self.oversized.len()));
        }
        if let Some(offset) = next_missing {
            let end = self.ranges.iter().filter(|(start, end)| *start <= offset && offset <= *end)
                .map(|(_, end)| *end).max().unwrap_or(last);
            let continuation = format!("{file}:{offset}-{end}");
            if self.endless {
                out.push_str(&format!("This definition in `{file}` goes on to line {end}, too long for one answer: name the members you need, or continue with codegraphV_explore(query: {continuation:?}).\n\n"));
                return out;
            }
            let repeat = if self.explicit_range { "" } else { ", or repeat the same query in this session" };
            out.push_str(&format!("More source in this file, continue with codegraphV_explore(query: {continuation:?}){repeat}.\n\n"));
        }
        out
    }

    /// The first line of the ranges that is neither shown nor too long to be.
    fn next_missing(&self) -> Option<u32> {
        self.ranges.iter().filter_map(|&(start, end)| (start..=end.min(self.last)).find(|&n| self.wants(n))).min()
    }
}

/// The range shown for a definition: with up to two lines before it and one after it, such as an attribute or the signature that follows, unless they say nothing (blank, or the end of a comment or a block).
/// @param lines: the file's lines. @param start: the definition's first line. @param end: its last line.
fn around(lines: &[&str], start: u32, end: u32) -> (u32, u32) {
    let last = lines.len() as u32;
    // @param n: a line's number.
    let says = |n: u32| lines.get(n as usize - 1).is_some_and(|l| l.contains(|c: char| c.is_alphanumeric()));
    let start = start.max(1);
    let first = (start.saturating_sub(2).max(1)..start).find(|&n| says(n)).unwrap_or(start);
    let after = end.saturating_add(1).min(last);
    (first, if after > end && says(after) { after } else { end.min(last) })
}

/// Character count including the line number, tab and newline.
/// @param lines: file contents. @param line_no: one-based line number.
fn source_cost(lines: &[&str], line_no: u32) -> usize {
    let line = lines.get(line_no.saturating_sub(1) as usize).copied().unwrap_or_default();
    let line = line.trim_end_matches('\r');
    line.chars().count() + line_no.max(1).ilog10() as usize + 3
}

#[test]
fn source_cost_matches_rendered_unicode_and_crlf() {
    let lines = vec!["λ🌿\r"; 100];
    for n in [1, 9, 10, 99, 100] {
        assert_eq!(source_cost(&lines, n), format!("{n}\tλ🌿\n").chars().count());
    }
}
/// The indexed files. A list too long for one answer is counted by folder, unless `whole` is set, as the CLI does: its output goes to a terminal or a pipe.
/// @param cg: open project. @param args: tool arguments.
pub fn files(cg: &CodeGraph, args: &Value) -> Result<String> {
    let mut files = cg.get_files()?;
    if files.is_empty() {
        return Ok("No files indexed. Run `codegraphV index` first.".into());
    }
    let path = args["path"].as_str().unwrap_or("").replace('\\', "/");
    let path = path.trim_matches('/').trim_start_matches("./");
    let pattern = args["pattern"].as_str();
    files.retain(|f| {
        (path.is_empty() || f.path == path || f.path.starts_with(&format!("{path}/")))
            && pattern.is_none_or(|p| {
                globset::Glob::new(p)
                    .map(|g| g.compile_matcher().is_match(&f.path))
                    .unwrap_or(false)
            })
    });
    // `tests` is the CLI's `--tests` / `--no-tests` (upstream b6ea6179); not in the tool schema.
    if let Some(only) = args["tests"].as_bool() {
        files.retain(|f| codegraph_search::query_utils::is_test_path(&f.path) == only);
    }
    if files.is_empty() {
        return Ok("No files found matching the criteria.".into());
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let format = args["format"].as_str().unwrap_or("tree");
    let metadata = boolean(args, "includeMetadata", true);
    let max_depth = number(args, "maxDepth", usize::MAX, 1, usize::MAX);
    let whole = args["whole"] == true;
    let listed: Vec<(String, usize)> = files.iter().map(|f| (f.path.clone(), f.node_count as usize)).collect();
    if format == "package" {
        use crate::owning_package::{group_files_by_package, package_group_title, package_listing_title};
        let groups = group_files_by_package(cg.project_root(), &files, |f| f.path.as_str());
        let mut out = format!("**{}**\n\n", package_listing_title(&groups));
        for group in &groups {
            out.push_str(&format!("**{}**\n", package_group_title(group)));
            for f in &group.files {
                if metadata {
                    out.push_str(&format!("- {} ({}, {} symbols)\n", f.path, f.language, f.node_count));
                } else {
                    out.push_str(&format!("- {}\n", f.path));
                }
            }
            out.push('\n');
        }
        // Sections are separated by one blank line, with none after the last (upstream's join).
        out.pop();
        if !whole && out.chars().count() > ANSWER_CHARS {
            if groups.len() == 1 {
                return Ok(files_by_folder(&listed, path));
            }
            let mut out = format!("**{}**, its files too many to list one by one:\n\n", package_listing_title(&groups));
            let titles: Vec<String> = groups.iter().map(|g| format!("- {}\n", package_group_title(g))).collect();
            push_within(&mut out, &titles, ANSWER_CHARS - 500);
            return Ok(out);
        }
        return Ok(out);
    }
    let mut out = format!("**Indexed Files ({} files)**\n\n", files.len());
    let mut last_group = String::new();
    for f in files {
        let depth = f.path.split('/').count() - 1;
        if depth > max_depth {
            continue;
        }
        let suffix = if metadata {
            format!(" ({}; {} symbols)", f.language, f.node_count)
        } else {
            String::new()
        };
        match format {
            "flat" => out.push_str(&format!("{}{}\n", f.path, suffix)),
            "grouped" => {
                let group = f.path.rsplit_once('/').map(|v| v.0).unwrap_or(".");
                if group != last_group {
                    out.push_str(&format!("\n**{group}/**\n"));
                    last_group = group.into();
                }
                out.push_str(&format!(
                    "- {}{}\n",
                    f.path.rsplit('/').next().unwrap(),
                    suffix
                ));
            }
            _ => out.push_str(&format!("{}{}{}\n", "  ".repeat(depth), f.path, suffix)),
        }
    }
    if !whole && out.chars().count() > ANSWER_CHARS {
        return Ok(files_by_folder(&listed, path));
    }
    Ok(out)
}

/// A file list too long for one answer: the files of the folder asked for by name, and a line for each folder below it.
/// @param files: each file, with its number of symbols. @param path: the folder asked for, empty for the whole project.
fn files_by_folder(files: &[(String, usize)], path: &str) -> String {
    let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
    let (here, below): (Vec<_>, Vec<_>) = files
        .iter()
        .map(|(file, count)| (file.as_str(), *count))
        .partition(|(file, _)| file.strip_prefix(&prefix).is_none_or(|rest| !rest.contains('/')));
    let mut out = format!("**Indexed Files ({} files)**, too many to list one by one:\n\n", files.len());
    if !here.is_empty() {
        let mut names = String::new();
        let mut shown = 0;
        for (file, _) in &here {
            let name = file.rsplit('/').next().unwrap_or(file);
            if names.chars().count() + name.chars().count() > LIST_CHARS {
                break;
            }
            names.push_str(if shown == 0 { "" } else { ", " });
            names.push_str(name);
            shown += 1;
        }
        out.push_str(&format!("- directly in {}/: {names}", if path.is_empty() { "." } else { path }));
        if shown < here.len() {
            out.push_str(&format!(", … +{} more; narrow them with codegraphV_files(pattern: \"**/<name>*\")", here.len() - shown));
        }
        out.push('\n');
    }
    out.push_str(&folder_rows(&below, LIST_CHARS));
    if let Some((file, _)) = below.first() {
        let folder = file.rsplit_once('/').map_or(".", |(folder, _)| folder);
        out.push_str(&format!("\nThe files of one folder: codegraphV_files(path: {folder:?}).\n"));
    }
    out
}
/// @param cg: open project.
pub fn status(cg: &CodeGraph) -> Result<Value> {
    let mut data = serde_json::to_value(cg.get_stats()?)?;
    let build = cg.get_index_build_info();
    let health = cg.get_index_health()?;
    data["initialized"] = json!(true);
    data["version"] = json!(env!("CARGO_PKG_VERSION"));
    data["projectPath"] = json!(cg.project_root());
    data["indexPath"] = json!(codegraph_core::directory::get_code_graph_dir(cg.project_root()));
    data["backend"] = json!(cg.store().backend());
    data["journalMode"] = json!(cg.store().journal_mode()?);
    // A newer release exists: status is where users and agents look when something seems off.
    if let Some(notice) = codegraph_installer::upgrade::get_update_notice(env!("CARGO_PKG_VERSION")) {
        data["updateAvailable"] = json!(notice);
    }
    // Frameworks a sync detected since the last full index (#2516): files indexed before then were
    // extracted without the change, so a re-index is recommended while they differ.
    // While another process rebuilds the index, the advice meant for an index at rest does not
    // fit: the interrupted-run state, the re-index and the framework note all describe the live run.
    let rebuilding = cg.is_rebuild_in_progress();
    let framework_changes = if rebuilding { None } else { cg.get_framework_changes_since_index() };
    // The CLI answers from the index as it is (BUG-99), so status says what changed since the
    // last sync (real-usage report 0.0.14, finding 21: "complete" while an edit was missing).
    let changed = if rebuilding { None } else { cg.get_changed_files().ok() }.map(|c| {
        let files: Vec<&String> = c.added.iter().chain(&c.modified).chain(&c.removed).take(20).collect();
        json!({"added": c.added.len(), "modified": c.modified.len(), "removed": c.removed.len(), "files": files})
    });
    if rebuilding {
        data["rebuildInProgress"] = json!(true);
    }
    // Files that yielded symbols beside files found (upstream 7889da66): a language can be listed
    // with its full count and have nothing in the graph.
    let coverage = cg.get_language_coverage()?;
    data["parsedFilesByLanguage"] = json!(coverage.parsed_files_by_language);
    data["unparsedLanguages"] = json!(coverage.unparsed_languages);
    let pending = cg.get_pending_files();
    if !pending.is_empty() || cg.get_watcher_degraded_reason().is_some() || cg.is_watcher_recovering() {
        data["watcher"] = json!({"pendingFiles": pending.iter().map(|p| &p.path).collect::<Vec<_>>(), "degradedReason": cg.get_watcher_degraded_reason(), "recovering": cg.is_watcher_recovering()});
    }
    data["index"] = json!({"builtWithVersion":build.version,"builtWithExtractionVersion":build.extraction_version,"currentExtractionVersion":codegraph_core::codegraph::EXTRACTION_VERSION,"reindexRecommended":!rebuilding && (cg.is_index_stale() || framework_changes.is_some()),"frameworksChangedSinceIndex":framework_changes.map(|c| json!({"added":c.added,"removed":c.removed})),"state":cg.get_index_state().map(|s|s.as_str()),"pendingRefs":cg.get_pending_reference_count()?,"filesNeedingReindex":health.needs_reindex,"filesWithParseErrors":health.parse_errors,"changedSinceSync":changed});
    Ok(data)
}

/// `codegraphV_context`: entry points, related symbols and (unless `includeCode` is false) source for a task.
/// @param cg: open project. @param args: tool arguments.
pub fn context(cg: &CodeGraph, args: &Value) -> Result<ToolResult> {
    let task = match required(args, "task") {
        Ok(task) => task,
        Err(guidance) => return Ok(guidance),
    };
    let options = BuildContextOptions {
        format: Some(ContextFormat::Markdown),
        max_nodes: args.get("maxNodes").map(|_| crate::tools::number(args, "maxNodes", 20, 1, 200)),
        include_code: Some(boolean(args, "includeCode", true)),
        ..Default::default()
    };
    let text = match cg.build_context(&TaskInput::Text(task.to_owned()), &options)? {
        codegraph_context::BuildOutput::Text(text) => text,
        codegraph_context::BuildOutput::Context(context) => serde_json::to_string(&context)?,
    };
    Ok(ToolResult::text(text))
}
