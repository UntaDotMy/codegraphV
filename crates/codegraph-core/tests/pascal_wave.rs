//! The Pascal batch of the upstream wave, one module per upstream commit, ported from each
//! commit's own vitest files (`__tests__/<name>.test.ts` at that commit):
//!  - 06803b28: implementations own the routine's source range; `node`/`explore` show the body;
//!  - f5a2cd73: calls reach the overload their arguments fit; more implementations find their
//!    declaration;
//!  - 8763586c: a bare call links only what its scope declares, a `with` subject's member first;
//!  - 7fbc66b7: class and record helpers are types with methods;
//!  - f4c37e4e: a bare call links what its scope declares, across a unit's overloads;
//!  - b9285eb7: an `inherited` call links the ancestor method it runs;
//!  - 73c6cff6: a routine whose `{$ifdef}` branches each open a block ends at its own end.
//!
//! Each module keeps its file's own helpers (`reached` differs between them) and its fixture text
//! verbatim.

use codegraph_core::extract::extract_from_source;
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, ExtractionResult, Language, Node, NodeKind};
use std::fs;

/// An indexed temporary project holding `files`.
pub struct Fixture {
    pub cg: CodeGraph,
    pub files: &'static [(&'static str, &'static str)],
    _root: tempfile::TempDir,
}

pub fn fixture(files: &'static [(&'static str, &'static str)]) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in files {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    Fixture { cg, files, _root: root }
}

impl Fixture {
    /// The text of `file` as the fixture wrote it.
    pub fn text(&self, file: &str) -> &'static str {
        self.files.iter().find(|(f, _)| *f == file).unwrap_or_else(|| panic!("no fixture file {file}")).1
    }

    /// The 1-based line of `file` that `pick` accepts first; panics naming `what` when none does.
    /// @param file: the file, relative to the project; @param what: what is looked for, for the message; @param pick: accepts the line.
    pub fn line_where(&self, file: &str, what: &str, pick: impl Fn(&str) -> bool) -> u32 {
        let at = self.text(file).split('\n').position(pick);
        at.unwrap_or_else(|| panic!("no line for {what} in {file}")) as u32 + 1
    }

    /// Every outgoing edge of `kinds` on `line` from the nodes of `file`, with its target.
    pub fn edges_on(&self, file: &str, line: u32, kinds: &[EdgeKind]) -> Vec<(EdgeKind, Node)> {
        let mut out = Vec::new();
        for n in self.cg.get_nodes_by_file(file).unwrap() {
            for e in self.cg.get_outgoing_edges(&n.id).unwrap() {
                if !kinds.contains(&e.kind) || e.line != Some(line) {
                    continue;
                }
                let target = self.cg.get_node(&e.target).unwrap().expect("edge target");
                out.push((e.kind, target));
            }
        }
        out
    }

    /// The one class, method, function or type alias whose qualified name is `qualified`.
    pub fn node(&self, qualified: &str) -> Node {
        let found: Vec<Node> = [NodeKind::Class, NodeKind::Method, NodeKind::Function, NodeKind::TypeAlias]
            .into_iter()
            .flat_map(|k| self.cg.get_nodes_by_kind(k).unwrap())
            .filter(|n| n.qualified_name == qualified)
            .collect();
        assert_eq!(found.len(), 1, "{qualified}: {found:?}");
        found.into_iter().next().unwrap()
    }
}

pub fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

pub fn kind_name(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Calls => "calls",
        EdgeKind::References => "references",
        EdgeKind::Extends => "extends",
        _ => "other",
    }
}

/// `extractFromSource('Demo.pas', source, 'pascal')`.
pub fn extract(source: &str) -> ExtractionResult {
    extract_from_source("Demo.pas", source, Language::Pascal, &[], &[])
}

/// The methods and functions `source` holds.
pub fn routines(source: &str) -> Vec<Node> {
    extract(source).nodes.into_iter().filter(|n| matches!(n.kind, NodeKind::Method | NodeKind::Function)).collect()
}

/// The source `node` spans (its columns are UTF-16 offsets; these sources are ASCII).
pub fn body(source: &str, node: &Node) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut part: Vec<String> =
        lines[node.start_line as usize - 1..node.end_line as usize].iter().map(|l| l.to_string()).collect();
    let (sc, ec) = (node.start_column as usize, node.end_column as usize);
    if part.len() == 1 {
        return part[0].get(sc..ec.min(part[0].len())).unwrap_or("").to_string();
    }
    part[0] = part[0].get(sc..).unwrap_or("").to_string();
    let last = part.len() - 1;
    part[last] = part[last].get(..ec.min(part[last].len())).unwrap_or("").to_string();
    part.join("\n")
}

/// Upstream 06803b28: `__tests__/pascal-implementation-locations.test.ts` — Pascal implementations
/// own routine source ranges (#3453).
mod pascal_implementation_locations_06803b28 {
    use super::*;

    fn find<'a>(nodes: &'a [Node], pick: impl Fn(&Node) -> bool, what: &str) -> &'a Node {
        nodes.iter().find(|n| pick(n)).unwrap_or_else(|| panic!("no {what} among {nodes:?}"))
    }

    fn named(source: &str, name: &str) -> Vec<Node> {
        routines(source).into_iter().filter(|n| n.name == name).collect()
    }

    /// keeps declaration identity and metadata while locating the complete implementation
    #[test]
    fn keeps_declaration_identity_and_metadata_while_locating_the_complete_implementation() {
        let declaration = "unit Demo;\ninterface\ntype TWorker = class\nprotected\n  /// Stops the worker.\n  procedure Stop(Count: Integer); virtual;\nend;\nimplementation\n";
        let source = format!("{declaration}procedure TWorker.Stop(Value: Integer);\nvar Local: Integer;\nbegin\n  Local := Value;\n  WriteLn('stop');\nend;\nend.");
        let nodes = routines(&source);
        let node = find(&nodes, |n| n.name == "Stop", "Stop");
        let originals = routines(&format!("{declaration}end."));
        let original = find(&originals, |n| n.name == "Stop", "Stop");
        assert_eq!(node.id, original.id);
        assert_eq!(node.qualified_name, "TWorker::Stop");
        assert_eq!(node.visibility.map(|v| v.as_str()), Some("protected"));
        assert_eq!(node.signature.as_deref(), Some("(Count: Integer)"));
        assert!(node.docstring.as_deref().unwrap_or("").contains("Stops the worker."), "{:?}", node.docstring);
        assert_eq!(body(&source, node), "procedure TWorker.Stop(Value: Integer);\nvar Local: Integer;\nbegin\n  Local := Value;\n  WriteLn('stop');\nend;");
    }

    /// locates an interface-declared free function at its implementation
    #[test]
    fn locates_an_interface_declared_free_function_at_its_implementation() {
        let source = "unit Demo;\ninterface\nfunction Value: Integer;\nimplementation\nfunction Value: Integer;\nbegin\n  Result := 42;\nend;\nend.";
        let nodes = routines(source);
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        assert_eq!((nodes[0].start_line, nodes[0].end_line), (5, 8));
        assert!(body(source, &nodes[0]).contains("Result := 42;"));
    }

    /// reuses a forward declared after an earlier implementation
    #[test]
    fn reuses_a_forward_declared_after_an_earlier_implementation() {
        let source = "unit Demo;\ninterface\nimplementation\nprocedure First; begin end;\nprocedure Later(N: Integer); forward;\nprocedure Later(N: Integer);\nbegin\n  WriteLn(N);\nend;\nend.";
        let nodes = named(source, "Later");
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        assert_eq!((nodes[0].start_line, nodes[0].end_line), (6, 9));
    }

    /// spans implementation-only functions and their nested routines independently
    #[test]
    fn spans_implementation_only_functions_and_their_nested_routines_independently() {
        let source = "unit Demo;\ninterface\nimplementation\nprocedure Outer;\n  procedure Inner;\n  begin\n    WriteLn('inner');\n  end;\nbegin\n  Inner;\nend;\nend.";
        let nodes = routines(source);
        let outer = find(&nodes, |n| n.qualified_name == "Outer", "Outer");
        assert_eq!((outer.start_line, outer.end_line), (4, 11));
        let inner = find(&nodes, |n| n.qualified_name == "Outer::Inner", "Outer::Inner");
        assert_eq!((inner.start_line, inner.end_line), (5, 8));
    }

    /// pairs overloaded methods by parameter types despite renamed parameters and reversed implementations
    #[test]
    fn pairs_overloaded_methods_by_parameter_types_despite_renamed_parameters_and_reversed_implementations() {
        let source = "unit Demo;\ninterface\ntype TWorker = class\n  procedure Send(I: Integer); overload;\n  procedure Send(const S: string); overload;\nend;\nimplementation\nprocedure TWorker.Send(const Text: string); begin WriteLn('text body'); end;\nprocedure TWorker.Send(Value: Integer); begin WriteLn('integer body'); end;\nend.";
        let nodes = named(source, "Send");
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        let int = find(&nodes, |n| n.signature.as_deref() == Some("(I: Integer)"), "(I: Integer)");
        assert!(body(source, int).contains("'integer body'"), "{}", body(source, int));
        let text = find(&nodes, |n| n.signature.as_deref() == Some("(const S: string)"), "(const S: string)");
        assert!(body(source, text).contains("'text body'"), "{}", body(source, text));
        let mut lines: Vec<u32> = nodes.iter().map(|n| n.start_line).collect();
        lines.sort();
        lines.dedup();
        assert_eq!(lines, [8, 9]);
    }

    /// matches grouped parameters and ignores declaration default values
    #[test]
    fn matches_grouped_parameters_and_ignores_declaration_default_values() {
        let source = "unit Demo;\ninterface\nprocedure Send(Left, Right: Integer); overload;\nprocedure Send(Text: string = 'default'); overload;\nimplementation\nprocedure Send(A: Integer; B: Integer); begin WriteLn('pair body'); end;\nprocedure Send(Value: string); begin WriteLn('string body'); end;\nend.";
        let nodes = named(source, "Send");
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        let pair = find(&nodes, |n| n.signature.as_deref().unwrap_or("").contains("Left"), "Left");
        assert!(body(source, pair).contains("'pair body'"), "{}", body(source, pair));
        let text = find(&nodes, |n| n.signature.as_deref().unwrap_or("").contains("default"), "default");
        assert!(body(source, text).contains("'string body'"), "{}", body(source, text));
    }

    /// keeps implementation-only overloads as separate bodies
    #[test]
    fn keeps_implementation_only_overloads_as_separate_bodies() {
        let source = "unit Demo;\ninterface\nimplementation\nprocedure Send(I: Integer); overload; begin WriteLn('integer body'); end;\nprocedure Send(S: string); overload; begin WriteLn('string body'); end;\nend.";
        let nodes = named(source, "Send");
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        assert!(body(source, find(&nodes, |n| n.signature.as_deref() == Some("(I: Integer)"), "(I: Integer)")).contains("'integer body'"));
        assert!(body(source, find(&nodes, |n| n.signature.as_deref() == Some("(S: string)"), "(S: string)")).contains("'string body'"));
    }

    /// keeps a zero-argument implementation-only overload separate from an earlier body
    #[test]
    fn keeps_a_zero_argument_implementation_only_overload_separate_from_an_earlier_body() {
        let source = "unit Demo;\ninterface\nimplementation\nprocedure Run(I: Integer); overload; begin WriteLn('integer body'); end;\nprocedure Run; overload; begin WriteLn('zero argument body'); end;\nend.";
        let nodes = named(source, "Run");
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        assert!(body(source, find(&nodes, |n| n.signature.as_deref() == Some("(I: Integer)"), "(I: Integer)")).contains("'integer body'"));
        assert!(body(source, find(&nodes, |n| n.signature.as_deref().unwrap_or("").is_empty(), "no signature")).contains("'zero argument body'"));
    }

    /// reuses an unimplemented declaration when its implementation omits the parameter list
    #[test]
    fn reuses_an_unimplemented_declaration_when_its_implementation_omits_the_parameter_list() {
        let source = "unit Demo;\ninterface\nprocedure Run(I: Integer);\nimplementation\nprocedure Run;\nbegin\n  WriteLn(I);\nend;\nend.";
        let nodes = named(source, "Run");
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        assert_eq!(nodes[0].signature.as_deref(), Some("(I: Integer)"));
        assert_eq!((nodes[0].start_line, nodes[0].end_line), (5, 8));
        assert!(body(source, &nodes[0]).contains("WriteLn(I);"));
    }

    /// matches a unique %s when the implementation qualifies its parameter type
    #[test]
    fn matches_a_unique_routine_when_the_implementation_qualifies_its_parameter_type() {
        for (label, declaration, name) in [
            ("method", "type TWorker = class procedure Run(I: Integer); end;", "TWorker.Run"),
            ("free routine", "procedure Run(I: Integer);", "Run"),
        ] {
            let source = format!("unit Demo;\ninterface\n{declaration}\nimplementation\nprocedure {name}(I: System.Integer);\nbegin\n  WriteLn(I);\nend;\nend.");
            let result = extract(&source);
            let nodes: Vec<&Node> = result.nodes.iter().filter(|n| n.name == "Run").collect();
            assert_eq!(nodes.len(), 1, "{label}: {nodes:?}");
            assert!(body(&source, nodes[0]).contains("WriteLn(I);"), "{label}");
            let writeln = result.unresolved_references.iter().find(|r| r.reference_name == "WriteLn");
            assert_eq!(writeln.map(|r| r.from_node_id.as_str()), Some(nodes[0].id.as_str()), "{label}");
        }
    }

    /// does not attach an implementation-only overload to a different public overload
    #[test]
    fn does_not_attach_an_implementation_only_overload_to_a_different_public_overload() {
        let source = "unit Demo;\ninterface\nprocedure Run(I: Integer); overload;\nimplementation\nprocedure Run(S: string); overload; begin WriteLn('private body'); end;\nprocedure Run(I: Integer); begin WriteLn('public body'); end;\nend.";
        let nodes = named(source, "Run");
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        assert!(body(source, find(&nodes, |n| n.signature.as_deref() == Some("(I: Integer)"), "(I: Integer)")).contains("'public body'"));
        assert!(body(source, find(&nodes, |n| n.signature.as_deref() == Some("(S: string)"), "(S: string)")).contains("'private body'"));
    }

    /// keeps similarly named class methods separate and matches names without case sensitivity
    #[test]
    fn keeps_similarly_named_class_methods_separate_and_matches_names_without_case_sensitivity() {
        let source = "unit Demo;\ninterface\ntype TFirst = class procedure Run; end;\n     TSecond = class procedure Run; end;\nimplementation\nprocedure tsecond.run; begin WriteLn('second body'); end;\nprocedure TFirst.Run; begin WriteLn('first body'); end;\nend.";
        let nodes = routines(source);
        assert!(body(source, find(&nodes, |n| n.qualified_name == "TFirst::Run", "TFirst::Run")).contains("'first body'"));
        assert!(body(source, find(&nodes, |n| n.qualified_name == "TSecond::Run", "TSecond::Run")).contains("'second body'"));
    }

    /// matches generic class parameters %s without losing declaration constraints
    #[test]
    fn matches_generic_class_parameters_without_losing_declaration_constraints() {
        for (declaration, implementation) in [("T: class", "T"), ("T, U: class; V: record", "T, U, V")] {
            let source = format!("unit Demo;\ninterface\ntype TBox<{declaration}> = class procedure Reset; end;\nimplementation\nprocedure TBox<{implementation}>.Reset;\nbegin\n  WriteLn('generic body');\nend;\nend.");
            let nodes = named(&source, "Reset");
            assert_eq!(nodes.len(), 1, "{declaration}: {nodes:?}");
            assert!(nodes[0].qualified_name.contains(&format!("TBox<{declaration}>")), "{}", nodes[0].qualified_name);
            assert!(body(&source, &nodes[0]).contains("'generic body'"), "{declaration}");
        }
    }

    /// keeps a generic implementation separate from %s
    #[test]
    fn keeps_a_generic_implementation_separate_from_another_routine() {
        for (label, other) in [("a non-generic routine", "Make"), ("a different generic arity", "Make<T, U>")] {
            let implementations =
                ["function Make<T>: Integer; begin Result := 1; end;".to_string(), format!("function {other}: Integer; begin Result := 2; end;")];
            let source = format!("unit Demo;\ninterface\nimplementation\n{}\nend.", implementations.join("\n"));
            let nodes = routines(&source);
            assert_eq!(nodes.len(), 2, "{label}: {nodes:?}");
            let bodies: Vec<String> = nodes.iter().map(|n| body(&source, n)).collect();
            assert_eq!(bodies, implementations, "{label}");
        }
    }

    /// keeps methods of generic and non-generic classes with the same name separate
    #[test]
    fn keeps_methods_of_generic_and_non_generic_classes_with_the_same_name_separate() {
        let source = "unit Demo;\ninterface\ntype TWorker = class procedure Run; end;\n     TWorker<T> = class procedure Run; end;\nimplementation\nprocedure TWorker<T>.Run; begin WriteLn('generic body'); end;\nprocedure TWorker.Run; begin WriteLn('plain body'); end;\nend.";
        let nodes = named(source, "Run");
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        assert!(body(source, find(&nodes, |n| n.qualified_name == "TWorker::Run", "TWorker::Run")).contains("'plain body'"));
        assert!(body(source, find(&nodes, |n| n.qualified_name == "TWorker<T>::Run", "TWorker<T>::Run")).contains("'generic body'"));
    }

    /// keeps declaration-only methods at their original locations
    #[test]
    fn keeps_declaration_only_methods_at_their_original_locations() {
        let source = "unit Demo;\ninterface\ntype TWorker = class\n  procedure Pending; virtual; abstract;\nend;\nimplementation\nend.";
        let nodes = routines(source);
        let node = find(&nodes, |n| n.name == "Pending", "Pending");
        assert_eq!((node.start_line, node.end_line), (4, 4));
        assert_eq!(body(source, node), "procedure Pending; virtual; abstract;");
    }

    /// does not move a free routine onto an unmatched qualified method body
    #[test]
    fn does_not_move_a_free_routine_onto_an_unmatched_qualified_method_body() {
        let source = "unit Demo;\ninterface\nprocedure Run;\nimplementation\nprocedure Run; begin WriteLn('free body'); end;\nprocedure TMissing.Run; begin WriteLn('unrelated body'); end;\nend.";
        let nodes = routines(source);
        let node = find(&nodes, |n| n.qualified_name == "Run", "Run");
        assert!(body(source, node).contains("'free body'"));
        assert!(!body(source, node).contains("TMissing"));
    }

    /// retains the complete %s implementation
    #[test]
    fn retains_the_complete_implementation() {
        for (label, implementation) in [
            ("asm", "procedure Run; assembler;\nasm\n  nop\nend;"),
            ("conditional bodies", "procedure Run;\n{$IFDEF FIRST}\nbegin WriteLn(1); end;\n{$ELSE}\nbegin WriteLn(2); end;\n{$ENDIF}"),
        ] {
            let source = format!("unit Demo;\ninterface\nprocedure Run;\nimplementation\n{implementation}\nend.");
            let nodes = routines(&source);
            assert_eq!(body(&source, find(&nodes, |n| n.name == "Run", "Run")), implementation, "{label}");
        }
    }

    /// does not swallow a later routine when a broken parse nests it
    #[test]
    fn does_not_swallow_a_later_routine_when_a_broken_parse_nests_it() {
        let source = "procedure First\nbegin\nend;\nfunction Second: Integer;\nbegin\n  Result := 2;\nend;";
        let nodes = routines(source);
        assert!(!body(source, find(&nodes, |n| n.name == "First", "First")).contains("Second"));
        assert!(body(source, find(&nodes, |n| n.name == "Second", "Second")).contains("Result := 2;"));
    }
}

/// Upstream 06803b28: `__tests__/pascal-implementation-tools.test.ts` — a Delphi method's
/// declaration and implementation are one symbol whose range covers the body. The SDK and
/// callers/callees cases are here; the MCP `node`/`explore` and CLI cases need the server and the
/// binary, and live in those crates' tests.
mod pascal_implementation_tools_06803b28 {
    use super::*;

    fn source() -> String {
        let mut lines: Vec<String> = [
            "unit Demo;", "", "interface", "", "type", "  TWorker = class", "  public", "    procedure Stop;",
            "    procedure Reset;", "    procedure AfterDisconnect;", "  end;", "", "implementation", "",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        lines.extend(std::iter::repeat_n(
            "// Padding keeps the implementation outside a declaration-centered source excerpt.".to_string(),
            400,
        ));
        lines.extend(
            [
                "", "procedure TWorker.Stop;", "begin", "  WriteLn('Stop');", "end;", "", "procedure TWorker.Reset;",
                "begin", "  WriteLn('Reset');", "end;", "", "procedure TWorker.AfterDisconnect;", "begin", "  Stop;",
                "  Reset;", "  WriteLn('AfterDisconnect');", "end;", "", "end.", "",
            ]
            .iter()
            .map(|s| s.to_string()),
        );
        lines.join("\n")
    }

    fn indexed() -> (tempfile::TempDir, CodeGraph) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Demo.pas"), source()).unwrap();
        let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
        (dir, cg)
    }

    fn method(cg: &CodeGraph, name: &str) -> Node {
        let matches: Vec<Node> = cg
            .get_nodes_by_name(name)
            .unwrap()
            .into_iter()
            .filter(|n| n.qualified_name == format!("TWorker::{name}"))
            .collect();
        assert_eq!(matches.len(), 1, "one indexed method for TWorker.{name}: {matches:?}");
        matches.into_iter().next().unwrap()
    }

    /// the SDK locates %s at its implementation rather than its declaration
    #[test]
    fn the_sdk_locates_each_method_at_its_implementation_rather_than_its_declaration() {
        let (_dir, cg) = indexed();
        for (name, start, end) in [("Stop", 416, 419), ("Reset", 421, 424), ("AfterDisconnect", 426, 431)] {
            let node = method(&cg, name);
            assert_eq!(node.kind, NodeKind::Method, "{name}");
            assert_eq!(node.file_path, "Demo.pas", "{name}");
            assert_eq!((node.start_line, node.end_line), (start, end), "{name}");
        }
    }

    /// callers and callees use the same method nodes and the implementation call sites
    #[test]
    fn callers_and_callees_use_the_same_method_nodes_and_the_implementation_call_sites() {
        let (_dir, cg) = indexed();
        let (after, stop, reset) = (method(&cg, "AfterDisconnect"), method(&cg, "Stop"), method(&cg, "Reset"));
        let mut callees: Vec<(String, Option<u32>)> =
            cg.get_callees(&after.id, 1).unwrap().into_iter().map(|r| (r.node.id, r.edge.line)).collect();
        callees.sort();
        let mut want = vec![(reset.id.clone(), Some(429)), (stop.id.clone(), Some(428))];
        want.sort();
        assert_eq!(callees, want);
        let callers = |id: &str| -> Vec<String> { cg.get_callers(id, 1).unwrap().into_iter().map(|r| r.node.id).collect() };
        assert_eq!(callers(&stop.id), std::slice::from_ref(&after.id));
        assert_eq!(callers(&reset.id), std::slice::from_ref(&after.id));
        assert!(callers(&after.id).is_empty());
    }
}

/// Upstream f5a2cd73: `__tests__/pascal-implementation-matching.test.ts` — a Pascal implementation
/// finds the declaration it implements (#3453).
mod pascal_implementation_matching_f5a2cd73 {
    use super::*;

    /// The whole lines `node` spans (this file's `body` reads lines, not columns).
    fn lines_of(source: &str, node: &Node) -> String {
        source.split('\n').collect::<Vec<_>>()[node.start_line as usize - 1..node.end_line as usize].join("\n")
    }

    /// The qualified name of the routine a call of `name` is made from, or the file's name.
    fn caller_of(source: &str, name: &str) -> Option<String> {
        let result = extract(source);
        let from = result.unresolved_references.iter().find(|r| r.reference_name == name).map(|r| r.from_node_id.clone());
        result.nodes.into_iter().find(|n| Some(&n.id) == from.as_ref()).map(|n| n.qualified_name)
    }

    fn named(source: &str, name: &str) -> Vec<Node> {
        routines(source).into_iter().filter(|n| n.name == name).collect()
    }

    fn with_signature<'a>(nodes: &'a [Node], part: &str) -> &'a Node {
        nodes
            .iter()
            .find(|n| n.signature.as_deref().unwrap_or("").contains(part))
            .unwrap_or_else(|| panic!("no signature with {part} among {nodes:?}"))
    }

    /// gives the body to the first of two declarations that {$IFDEF} branches write alike
    #[test]
    fn gives_the_body_to_the_first_of_two_declarations_that_ifdef_branches_write_alike() {
        let source = r#"unit Demo;
interface
type
  TEditor = class
{$IFDEF NEWER}
    procedure AddKey(Key: Word; Shift: Integer = 0);
{$ELSE}
    procedure AddKey(Key: Word; Shift: Integer);
{$ENDIF}
  end;
implementation
procedure TEditor.AddKey(Key: Word; Shift: Integer);
begin
  Store(Key);
end;
end."#;
        let keys = named(source, "AddKey");
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(lines_of(source, &keys[0]).contains("Store(Key);"), "{}", lines_of(source, &keys[0]));
        assert_eq!(keys[1].start_line, 8);
        assert_eq!(caller_of(source, "Store").as_deref(), Some("TEditor::AddKey"));
    }

    /// tells operator overloads apart by their result type
    #[test]
    fn tells_operator_overloads_apart_by_their_result_type() {
        let source = r#"unit Demo;
interface
type
  TValue = record
    class operator Implicit(const A: TValue): Integer;
    class operator Implicit(const A: TValue): Boolean;
  end;
implementation
class operator TValue.Implicit(const A: TValue): Integer;
begin
  Result := AsNumber(A);
end;
class operator TValue.Implicit(const A: TValue): Boolean;
begin
  Result := AsFlag(A);
end;
end."#;
        let ops = named(source, "Implicit");
        assert_eq!(ops.len(), 2, "{ops:?}");
        assert!(lines_of(source, &ops[0]).contains("AsNumber(A)"), "{}", lines_of(source, &ops[0]));
        assert!(lines_of(source, &ops[1]).contains("AsFlag(A)"), "{}", lines_of(source, &ops[1]));
        assert_eq!(caller_of(source, "AsNumber").as_deref(), Some("TValue::Implicit"));
        assert_eq!(caller_of(source, "AsFlag").as_deref(), Some("TValue::Implicit"));
    }

    /// matches an overload whose implementation writes Integer for a declared Longint
    #[test]
    fn matches_an_overload_whose_implementation_writes_integer_for_a_declared_longint() {
        let source = r#"unit Demo;
interface
type
  TList = class
    function Get(N: Longint): Integer; overload;
    function Get(const S: string): Integer; overload;
  end;
implementation
function TList.Get(N: Integer): Integer;
begin
  Result := ByIndex(N);
end;
function TList.Get(const S: string): Integer;
begin
  Result := ByName(S);
end;
end."#;
        let gets = named(source, "Get");
        assert!(lines_of(source, with_signature(&gets, "Longint")).contains("ByIndex(N)"));
        assert!(lines_of(source, with_signature(&gets, "string")).contains("ByName(S)"));
        assert_eq!(caller_of(source, "ByIndex").as_deref(), Some("TList::Get"));
    }

    /// matches an overload when at least half of its parameter types are written alike
    #[test]
    fn matches_an_overload_when_at_least_half_of_its_parameter_types_are_written_alike() {
        let source = r#"unit Demo;
interface
type
  TCount = Integer;
  TText = class
    function Plural(const D: string; const S, P: WideString; N: TCount): string; overload;
    function Plural(const D: string; const S, P: AnsiString; N: TCount): string; overload;
  end;
implementation
function TText.Plural(const D: string; const S, P: WideString; N: Integer): string;
begin
  Result := Lookup(S);
end;
function TText.Plural(const D: string; const S, P: AnsiString; N: Integer): string;
begin
  Result := Widen(S);
end;
end."#;
        let plurals = named(source, "Plural");
        assert!(lines_of(source, with_signature(&plurals, "WideString")).contains("Lookup(S)"));
        assert!(lines_of(source, with_signature(&plurals, "AnsiString")).contains("Widen(S)"));
    }

    /// keeps a routine with no parameters in common apart from a declared overload
    #[test]
    fn keeps_a_routine_with_no_parameters_in_common_apart_from_a_declared_overload() {
        let source = r#"unit Demo;
interface
procedure Run(I: Integer); overload;
implementation
procedure Run(const S: string); overload;
begin
  Private1;
end;
procedure Run(I: Integer);
begin
  Public1;
end;
end."#;
        let runs = named(source, "Run");
        assert_eq!(runs.len(), 2, "{runs:?}");
        let public = runs.iter().find(|n| n.signature.as_deref() == Some("(I: Integer)")).expect("(I: Integer)");
        assert!(lines_of(source, public).contains("Public1;"));
        let private = runs.iter().find(|n| n.signature.as_deref() == Some("(const S: string)")).expect("(const S: string)");
        assert!(lines_of(source, private).contains("Private1;"));
    }

    /// spans both implementations a routine has under {$IFDEF}
    #[test]
    fn spans_both_implementations_a_routine_has_under_ifdef() {
        let source = r#"unit Demo;
interface
procedure Move(Count: Integer);
implementation
{$IFDEF CPUX64}
procedure Move(Count: Integer);
begin
  FastMove(Count);
end;
{$ELSE}
procedure Move(Count: Integer);
begin
  SlowMove(Count);
end;
{$ENDIF}
end."#;
        let moves = named(source, "Move");
        let first = moves.first().expect("Move");
        assert_eq!((first.start_line, first.end_line), (6, 14));
        assert_eq!(caller_of(source, "FastMove").as_deref(), Some("Move"));
        assert_eq!(caller_of(source, "SlowMove").as_deref(), Some("Move"));
    }

    /// keeps the first implementation when another routine stands between the two
    #[test]
    fn keeps_the_first_implementation_when_another_routine_stands_between_the_two() {
        let source = r#"unit Demo;
interface
procedure Move(Count: Integer);
implementation
{$IFDEF CPUX64}
procedure Move(Count: Integer);
begin
  FastMove(Count);
end;
{$ENDIF}
procedure Other;
begin
end;
{$IFNDEF CPUX64}
procedure Move(Count: Integer);
begin
  SlowMove(Count);
end;
{$ENDIF}
end."#;
        let moves = named(source, "Move");
        let first = moves.first().expect("Move");
        assert_eq!((first.start_line, first.end_line), (6, 9));
        assert_eq!(caller_of(source, "SlowMove").as_deref(), Some("Move"));
    }

    /// names a class declared after %s, which the grammar cannot read, and finds its methods
    #[test]
    fn names_a_class_declared_after_what_the_grammar_cannot_read_and_finds_its_methods() {
        for (label, before) in [("a subrange", "TPercent = 0 .. 100;"), ("a set of a subrange", "TBits = set of 0..255;")] {
            let source = format!(
                "unit Demo;\ninterface\ntype\n  {before}\n\n  /// The area a constraint applies to.\n  TArea = class(TObject)\n  protected\n    function AsJson: string;\n  end;\nimplementation\nfunction TArea.AsJson: string;\nbegin\n  Result := Dump();\nend;\nend."
            );
            let result = extract(&source);
            let classes: Vec<(String, u32)> =
                result.nodes.iter().filter(|n| n.kind == NodeKind::Class).map(|n| (n.name.clone(), n.start_line)).collect();
            assert_eq!(classes, [("TArea".to_string(), 7)], "{label}");
            let alias = result.nodes.iter().find(|n| n.kind == NodeKind::TypeAlias).map(|n| n.name.as_str());
            assert_eq!(alias, before.split(' ').next(), "{label}");
            let method = result.nodes.iter().find(|n| n.name == "AsJson").unwrap_or_else(|| panic!("{label}: no AsJson"));
            assert_eq!(method.qualified_name, "TArea::AsJson", "{label}");
            assert!(lines_of(&source, method).contains("Result := Dump();"), "{label}");
            assert_eq!(caller_of(&source, "Dump").as_deref(), Some("TArea::AsJson"), "{label}");
        }
    }

    /// starts a routine a parse error ran into at its own header
    #[test]
    fn starts_a_routine_a_parse_error_ran_into_at_its_own_header() {
        // The parse of the `Assign` operator's implementation, with its
        // `const [ref]` parameter, breaks and runs into the header of `Keys`
        // below it. (The grammar's error recovery depends on this exact text.)
        let source = r#"unit Demo;
interface
type

  TStoreItemsData<T: class> = class;

  TStoreItemsWriteTransactionRec<T: class> = record
  private
    fInUse_: Boolean;
    fStore_: TStoreItemsData<T>;
    constructor OpenForWrite(Parent: TStoreItemsData<T>);
  public
    class operator Finalize(var Dest: TStoreItemsWriteTransactionRec<T>);
    class operator Initialize (out Dest: TStoreItemsWriteTransactionRec<T>);
    class operator Assign (var Dest: TStoreItemsWriteTransactionRec<T>; const [ref] Src: TStoreItemsWriteTransactionRec<T>);
    // Members a writer calls while open
    procedure PutValue(const AName: string; const AValue: T);
    procedure DropItem(const AName: string);
    function HasValue(const AName: string; out AValue: T): Boolean;
    function ReadValue(const AName: string): T;
    function Keys: TArray<String>;
  end;
implementation
class operator TStoreItemsWriteTransactionRec<T>.Initialize(out Dest: TStoreItemsWriteTransactionRec<T>);
begin
  Dest.fInUse_ := False;
  Dest.fStore_ := nil;
end;

class operator TStoreItemsWriteTransactionRec<T>.Finalize(var Dest: TStoreItemsWriteTransactionRec<T>);
begin
  if Dest.fInUse_ then
  begin
    Dest.fStore_.FLOCK.UnlockWrite;
  end;
end;

class operator TStoreItemsWriteTransactionRec<T>.Assign(var Dest: TStoreItemsWriteTransactionRec<T>;  const [ref] Src: TStoreItemsWriteTransactionRec<T>);
begin
  if Src.fInUse_ then
  begin
    raise Exception.Create('Transaction slot is already in use now');
  end;
  Dest.fInUse_ := True;
  Dest.fStore_ := Src.fStore_;
  Dest.fStore_.FLOCK.LockWrite;
end;

function TStoreItemsWriteTransactionRec<T>.Keys: TArray<String>;
begin
  Result := fStore_.FItems.Keys.ToArray;
end;

procedure TStoreItemsWriteTransactionRec<T>.DropItem(const AName: string);
begin
  Self.fStore_.FItems.Remove(AName);
end;
end."#;
        let keys = named(source, "Keys");
        let keys = keys.first().expect("Keys");
        assert_eq!(keys.start_line, 49);
        assert!(!lines_of(source, keys).contains("Assign"), "{}", lines_of(source, keys));
        assert!(lines_of(source, keys).contains("Result := fStore_.FItems.Keys.ToArray;"));
    }
}

/// Upstream f5a2cd73: `__tests__/pascal-implementation-calls.test.ts`.
mod pascal_implementation_calls_f5a2cd73 {
    use super::*;

    /// The signatures of the `name` routines the method `from` of `Win.pas` calls, by call line.
    fn reached(fx: &Fixture, name: &str, from: &str) -> Vec<String> {
        let caller = fx
            .cg
            .get_nodes_by_file("Win.pas")
            .unwrap()
            .into_iter()
            .find(|n| n.name == from && n.kind == NodeKind::Method)
            .unwrap_or_else(|| panic!("no method {from} in Win.pas"));
        let mut calls: Vec<(u32, Node)> = fx
            .cg
            .get_outgoing_edges(&caller.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .map(|e| (e.line.unwrap_or(0), fx.cg.get_node(&e.target).unwrap().expect("edge target")))
            .filter(|(_, t)| t.name == name)
            .collect();
        calls.sort_by_key(|(line, _)| *line);
        calls.into_iter().map(|(_, t)| t.signature.unwrap_or_default()).collect()
    }

    const FILES: &[(&str, &str)] = &[
        ("Win.pas", r#"unit Win;
interface
type
  TWin = class
    procedure SetRedraw(const Value: Boolean); overload;
    procedure SetRedraw(Handle: Integer; const Value: Boolean); overload;
    procedure Log(const Text: string); overload;
    procedure Log(const Text, Detail: string); overload;
    procedure Show(const Caption: string; Flags: Integer = 0); overload;
    procedure Show(Left, Top, Width: Integer); overload;
    procedure Paint;
    procedure Trace;
  end;
implementation
procedure TWin.SetRedraw(const Value: Boolean);
begin
end;
procedure TWin.Log(const Text: string);
begin
end;
procedure TWin.Show(const Caption: string; Flags: Integer = 0);
begin
end;
procedure Filler0;
begin
end;
procedure Filler1;
begin
end;
procedure Filler2;
begin
end;
procedure Filler3;
begin
end;
procedure Filler4;
begin
end;
procedure Filler5;
begin
end;
procedure Filler6;
begin
end;
procedure Filler7;
begin
end;
procedure Filler8;
begin
end;
procedure Filler9;
begin
end;
procedure Filler10;
begin
end;
procedure Filler11;
begin
end;
procedure Filler12;
begin
end;
procedure Filler13;
begin
end;
procedure Filler14;
begin
end;
procedure Filler15;
begin
end;
procedure Filler16;
begin
end;
procedure Filler17;
begin
end;
procedure Filler18;
begin
end;
procedure Filler19;
begin
end;
procedure Filler20;
begin
end;
procedure Filler21;
begin
end;
procedure Filler22;
begin
end;
procedure Filler23;
begin
end;
procedure Filler24;
begin
end;
procedure Filler25;
begin
end;
procedure Filler26;
begin
end;
procedure Filler27;
begin
end;
procedure Filler28;
begin
end;
procedure Filler29;
begin
end;
procedure TWin.SetRedraw(Handle: Integer; const Value: Boolean);
begin
end;
procedure TWin.Log(const Text, Detail: string);
begin
end;
procedure TWin.Show(Left, Top, Width: Integer);
begin
end;
procedure TWin.Paint;
begin
  SetRedraw(False);
  SetRedraw(0, True);
  Log(Format('%d, %d', [1, 2]));
  Log('a, b', { a comment, with a comma }
    'c');
  Show('title');
  Show('title', 1);
  Show(1, 2, 3);
end;
procedure TWin.Trace;
var
  log: TWin;
begin
  log := Self;
  log.Log('a', 'b');
end;
end.
"#),
    ];

    /// reaches the one-parameter overload for one argument, though the other is implemented nearer
    #[test]
    fn reaches_the_one_parameter_overload_for_one_argument_though_the_other_is_implemented_nearer() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "SetRedraw", "Paint"), strs(&["(const Value: Boolean)", "(Handle: Integer; const Value: Boolean)"]));
    }

    /// counts arguments past commas in strings, brackets, nested calls, comments and line breaks
    #[test]
    fn counts_arguments_past_commas_in_strings_brackets_nested_calls_comments_and_line_breaks() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Log", "Paint"), strs(&["(const Text: string)", "(const Text, Detail: string)"]));
    }

    /// counts the arguments of the call, not of a receiver named like it
    #[test]
    fn counts_the_arguments_of_the_call_not_of_a_receiver_named_like_it() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Log", "Trace"), strs(&["(const Text, Detail: string)"]));
    }

    /// counts a parameter with a default as one an argument may leave out
    #[test]
    fn counts_a_parameter_with_a_default_as_one_an_argument_may_leave_out() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Show", "Paint"), strs(&["(const Caption: string; Flags: Integer = 0)", "(const Caption: string; Flags: Integer = 0)", "(Left, Top, Width: Integer)"]));
    }

    /// reaches the receiver's method of the name, not the calling routine
    #[test]
    fn reaches_the_receiver_s_method_of_the_name_not_the_calling_routine() {
        // Upstream's own fixture for this `describe`, not the overload one above.
        const RECEIVER_FILES: &[(&str, &str)] = &[("Highlighter.pas", r#"unit Highlighter;
interface
type
  TAttr = class
    procedure Assign(Source: TAttr);
  end;
  THighlighter = class
  private
    function GetAttribute(Index: Integer): TAttr;
  public
    procedure Assign(Source: THighlighter);
    property Attribute[Index: Integer]: TAttr read GetAttribute;
  end;
implementation
procedure TAttr.Assign(Source: TAttr);
begin
end;
function THighlighter.GetAttribute(Index: Integer): TAttr;
begin
  Result := nil;
end;
procedure THighlighter.Assign(Source: THighlighter);
var
  i: Integer;
begin
  for i := 0 to 3 do
    Attribute[i].Assign(Source.Attribute[i]);
end;
end.
"#)];
        let fx = fixture(RECEIVER_FILES);
        let caller = fx
            .cg
            .get_nodes_by_file("Highlighter.pas")
            .unwrap()
            .into_iter()
            .find(|n| n.qualified_name == "THighlighter::Assign")
            .expect("THighlighter::Assign");
        let called: Vec<String> = fx
            .cg
            .get_outgoing_edges(&caller.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .map(|e| fx.cg.get_node(&e.target).unwrap().expect("edge target").qualified_name)
            .collect();
        assert_eq!(called, strs(&["TAttr::Assign"]));
    }
}

/// Upstream 8763586c: `__tests__/pascal-out-of-scope-calls.test.ts`.
mod pascal_out_of_scope_calls_8763586c {
    use super::*;

    /// The calls on the line marked `// marker` in `file`: each target's qualified name and signature,
    /// in the order the index lists them (upstream does not sort).
    fn reached(fx: &Fixture, file: &str, marker: &str) -> Vec<String> {
        let tag = format!("// {marker}");
        let line = fx.line_where(file, marker, |l| l.ends_with(&tag));
        fx.edges_on(file, line, &[EdgeKind::Calls])
            .into_iter()
            .map(|(_, t)| format!("{}{}", t.qualified_name, t.signature.unwrap_or_default()))
            .collect()
    }

    const FILES: &[(&str, &str)] = &[
        ("MiscProcs.pas", r#"unit MiscProcs;

interface

{$IFNDEF HAS_MATH}
function Max(A, B: Integer): Integer;
function Min(A, B: Integer): Integer;
{$ENDIF}

implementation

{$IFNDEF HAS_MATH}
function Max(A, B: Integer): Integer;
begin
  if A > B then Result := A else Result := B;
end;

function Min(A, B: Integer): Integer;
begin
  if A < B then Result := A else Result := B;
end;
{$ENDIF}

end.
"#),
        ("Main.pas", r#"unit Main;

interface

uses
  System.Math, System.Classes;

type
  TMainForm = class
    procedure Layout;
  end;

implementation

procedure TMainForm.Layout;
var
  W: Integer;
begin
  W := Max(1, 2); // c-max
  W := Min(W, 3); // c-min
end;

end.
"#),
        ("Editor.pas", r#"unit Editor;

interface

uses
  MiscProcs;

type
  TEditor = class
    procedure Paint;
  end;

implementation

procedure TEditor.Paint;
var
  W: Integer;
begin
  W := Max(1, 2); // c-used-max
end;

end.
"#),
        ("Bench.dpr", r#"program Bench;

uses
  {$I bench.uses.inc}
  Editor;

var
  W: Integer;
begin
  W := Max(1, 2); // c-uses-include
end.
"#),
        ("bench.uses.inc", r#"{$ifdef FPC}
  MiscProcs, // the memory manager
{$endif}
"#),
        ("Script.pas", r#"unit Script;

interface

type
  TBase = class
    procedure Check(Cond: Boolean; const Msg: string = '');
  end;

implementation

procedure TBase.Check(Cond: Boolean; const Msg: string);
begin
end;

end.
"#),
        ("UtilsTests.pas", r#"unit UtilsTests;

interface

uses
  TestFramework;

type
  TUtilsTests = class(TTestCase)
  published
    procedure TestIt;
  end;

implementation

procedure TUtilsTests.TestIt;
begin
  Check(True, 'one'); // c-check
end;

end.
"#),
        ("Records.pas", r#"unit Records;

interface

type
  TRecord = class
  public
    function ExecQuery(const SQL: string): Integer;
  end;

  TRecordHelper = class helper for TRecord
  public
    function Count: Integer;
  end;

implementation

function TRecord.ExecQuery(const SQL: string): Integer;
begin
  Result := 0;
end;

function TRecordHelper.Count: Integer;

  function Twice(N: Integer): Integer;
  begin
    Result := N * 2;
  end;

var
  N: Integer;
begin
  N := ExecQuery('select count(*)'); // c-helper-member
  Result := Twice(N); // c-helper-nested
  Check(N > 0); // c-helper-outside
end;

end.
"#),
        ("setup/Utils.inc", r#"function ReadNodeText(const Path: string): string; forward;

function ReadNodeText(const Path: string): string;
begin
  Result := Path;
end;
"#),
        ("setup/Project.inc", r#"function LoadProject(const Name: string): string;
begin
  Result := ReadNodeText(Name); // c-orphan-inc
end;
"#),
        ("Layout.pas", r#"unit Layout;

interface

procedure Arrange;

implementation

{$I LayoutImpl.inc}

end.
"#),
        ("LayoutImpl.inc", r#"procedure Arrange;
var
  W: Integer;
begin
  W := Max(1, 2); // c-included-inc
end;
"#),
        ("Writers.pas", r#"unit Writers;

interface

type
  TBaseWriter = class
  public
    procedure SetText(var Dest: string);
    procedure AddDirect(C: Char);
  end;

  TWriter = class(TBaseWriter)
  public
    constructor CreateOwned(Size: Integer);
    procedure Add(const S: string); overload;
    procedure Add(const S: string; Count: Integer); overload;
  end;

  TWriterList = class
  public
    function GetItem(I: Integer): TWriter;
    property Items[I: Integer]: TWriter read GetItem; default;
  end;

  PPoint2 = ^TPoint2;
  TPoint2 = record
    X, Y: Integer;
    procedure Offset(DX: Integer);
  end;

  TWriterDynArray = array of TWriter;

  TBox = class
  public
    Writers: array of TWriter;
  end;

implementation

procedure TBaseWriter.SetText(var Dest: string);
begin
end;

procedure TBaseWriter.AddDirect(C: Char);
begin
end;

constructor TWriter.CreateOwned(Size: Integer);
begin
end;

procedure TWriter.Add(const S: string);
begin
end;

procedure TWriter.Add(const S: string; Count: Integer);
begin
end;

function TWriterList.GetItem(I: Integer): TWriter;
begin
  Result := nil;
end;

procedure TPoint2.Offset(DX: Integer);
begin
  Inc(X, DX);
end;

end.
"#),
        ("Jobs.pas", r#"unit Jobs;

interface

uses
  Writers, Registry, Generics.Collections;

type
  // Namesakes of the writer's members, in the calling unit.
  TStrList = class
  public
    procedure Add(const S: string);
    procedure SetText(var Dest: string);
    procedure AddDirect(C: Char);
    procedure OpenKeyReadOnly(const Key: string);
    procedure Offset(DX: Integer);
  end;

  // An ancestor outside the project.
  TMyList = class(TStringList)
  public
    procedure Sort2;
  end;

  TJob = class
  private
    FWriter: TWriter;
    FItems: TObjectList<TWriter>;
    FList: TWriterList;
    FDyn: TWriterDynArray;
  public
    procedure Indexed(Box: TBox);
    procedure Run(Obj: TObject);
    procedure Extent(Cond: Boolean);
    procedure Blocks(N: Integer);
    procedure Nested;
    procedure Param(Writer: TWriter; P: PPoint2);
    procedure Report;
    procedure Log(const S: string);
    function Make: TWriter;
  end;

  TCollector = class
  public
    procedure Add(const S: string);
    procedure Gather;
  end;

procedure Note(const S: string);

implementation

procedure Note(const S: string);
begin
end;

procedure TStrList.Add(const S: string);
begin
end;

procedure TStrList.SetText(var Dest: string);
begin
end;

procedure TStrList.AddDirect(C: Char);
begin
end;

procedure TStrList.OpenKeyReadOnly(const Key: string);
begin
end;

procedure TStrList.Offset(DX: Integer);
begin
end;

procedure TMyList.Sort2;
begin
end;

procedure TJob.Run(Obj: TObject);
var
  S: string;
  W: TWriter;
  Reg: TRegistry;
begin
  with TWriter.CreateOwned(16) do
  try
    Add('x'); // c-ctor-add
    AddDirect('"'); // c-ctor-inherited
    SetText(S); // c-ctor-settext
    Add('x', 2); // c-ctor-overload
  finally
    Free;
  end;
  with W do Add('y'); // c-local
  with FWriter do Add('z'); // c-field
  with TWriter(Obj) do Add('cast'); // c-typecast
  with Obj as TWriter do Add('as'); // c-as
  with FItems[0] do Add('item'); // c-generic-item
  with FList.Items[0] do Add('items'); // c-array-property
  Reg := TRegistry.Create;
  with Reg do OpenKeyReadOnly('Software'); // c-rtl-subject
  with TMyList.Create do Add('outside-ancestor'); // c-outside-ancestor
  with W do Note('n'); // c-unit-routine
end;

procedure TJob.Extent(Cond: Boolean);
var
  W: TWriter;
begin
  with W do
    Add('in'); // c-in
  Add('after'); // c-after
  if Cond then
    with W do
      Add('then') // c-then
  else
    Add('else'); // c-else
  with W do
    if Cond then
      Add('inner-then') // c-inner-then
    else
      Add('inner-else'); // c-inner-else
  Add('last'); // c-last
end;

procedure TJob.Blocks(N: Integer);
var
  W: TWriter;
begin
  case N of
    1: with W do
         Add('case-in'); // c-case-in
    2: Add('case-out'); // c-case-out
  end;
  repeat
    with W do
      Add('repeat-in') // c-repeat-in
  until N > 0;
  Add('repeat-out'); // c-repeat-out
  try
    with W do
      Add('try-in') // c-try-in
  except
    Add('except-out'); // c-except-out
  end;
  with W do
  begin
    Add('begin-in'); // c-begin-in
  end;
  Add('begin-out'); // c-begin-out
end;

procedure TJob.Nested;
var
  W: TWriter;
  Reg: TRegistry;
begin
  with W do
    with Reg do
      Add('inner-rtl'); // c-nested-blocked
  with Reg do
    with W do
      Add('inner-typed'); // c-nested-typed
  with W, Reg do
    Add('pair'); // c-pair-blocked
end;

procedure TJob.Param(Writer: TWriter; P: PPoint2);
begin
  with Writer do
    Add('param'); // c-param
  with P^ do
    Offset(1); // c-pointer-record
end;

procedure TJob.Report;
var
  Reg: TRegistry;
begin
  with Reg do
    Log('x'); // c-in-scope-blocked
  Log('y'); // c-own
end;

procedure TJob.Log(const S: string);
begin
end;

function TJob.Make: TWriter;
begin
  Result := TWriter.CreateOwned(1);
  with Result do
    Add('result'); // c-result
end;

procedure TJob.Indexed(Box: TBox);
begin
  with FDyn[0] do
    Add('dyn'); // c-dyn-alias
  with FList[0] do
    Add('default'); // c-default-property
  with Box do
    with Writers[0] do
      Add('outer'); // c-outer-subject
end;

procedure TCollector.Add(const S: string);
begin
end;

procedure TCollector.Gather;
var
  W: TWriter;
begin
  Add('own'); // c-own-add
  with W do
    Add('subject'); // c-shadow
end;

end.
"#),
    ];

    /// links no routine a unit the calling unit does not use declares
    #[test]
    fn links_no_routine_a_unit_the_calling_unit_does_not_use_declares() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Main.pas", "c-max"), strs(&[]));
        assert_eq!(reached(&fx, "Main.pas", "c-min"), strs(&[]));
    }

    /// still links a routine of a unit the calling unit uses
    #[test]
    fn still_links_a_routine_of_a_unit_the_calling_unit_uses() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Editor.pas", "c-used-max"), strs(&["Max(A, B: Integer): Integer"]));
    }

    /// counts the units an include file in a uses clause lists as used
    #[test]
    fn counts_the_units_an_include_file_in_a_uses_clause_lists_as_used() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Bench.dpr", "c-uses-include"), strs(&["Max(A, B: Integer): Integer"]));
    }

    /// links no method of a class the calling class does not descend from
    #[test]
    fn links_no_method_of_a_class_the_calling_class_does_not_descend_from() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "UtilsTests.pas", "c-check"), strs(&[]));
    }

    /// reaches the members of the class a helper helps, and what its methods nest, from the helper
    #[test]
    fn reaches_the_members_of_the_class_a_helper_helps_and_what_its_methods_nest_from_the_helper() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Records.pas", "c-helper-member"), strs(&["TRecord::ExecQuery(const SQL: string): Integer"]));
        assert_eq!(reached(&fx, "Records.pas", "c-helper-nested"), strs(&["TRecordHelper::Count::Twice(N: Integer): Integer"]));
        assert_eq!(reached(&fx, "Records.pas", "c-helper-outside"), strs(&[]));
    }

    /// links out of scope only where the scope is known: in a unit and the include files it includes
    #[test]
    fn links_out_of_scope_only_where_the_scope_is_known_in_a_unit_and_the_include_files_it_includes() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "setup/Project.inc", "c-orphan-inc"), strs(&["ReadNodeText(const Path: string): string"]));
        assert_eq!(reached(&fx, "LayoutImpl.inc", "c-included-inc"), strs(&[]));
    }

    /// links the member of what a constructor called on a class makes, inherited ones too
    #[test]
    fn links_the_member_of_what_a_constructor_called_on_a_class_makes_inherited_ones_too() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-ctor-add"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-ctor-inherited"), strs(&["TBaseWriter::AddDirect(C: Char)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-ctor-settext"), strs(&["TBaseWriter::SetText(var Dest: string)"]));
    }

    /// links the overload of the member its arguments fit
    #[test]
    fn links_the_overload_of_the_member_its_arguments_fit() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-ctor-overload"), strs(&["TWriter::Add(const S: string; Count: Integer)"]));
    }

    /// types a subject that is a local, a field, a parameter, a typecast or an as-cast
    #[test]
    fn types_a_subject_that_is_a_local_a_field_a_parameter_a_typecast_or_an_as_cast() {
        let fx = fixture(FILES);
        for marker in ["c-local", "c-field", "c-typecast", "c-as"] {
            assert_eq!(reached(&fx, "Jobs.pas", marker), strs(&["TWriter::Add(const S: string)"]), "{marker}");
        }
        assert_eq!(reached(&fx, "Jobs.pas", "c-param"), strs(&["TWriter::Add(const S: string)"]));
    }

    /// types a function's Result by the function's result type
    #[test]
    fn types_a_function_s_result_by_the_function_s_result_type() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-result"), strs(&["TWriter::Add(const S: string)"]));
    }

    /// types an element of an array alias and of a default array property, and a member of the subject around
    #[test]
    fn types_an_element_of_an_array_alias_and_of_a_default_array_property_and_a_member_of_the_subject_around() {
        let fx = fixture(FILES);
        for marker in ["c-dyn-alias", "c-default-property", "c-outer-subject"] {
            assert_eq!(reached(&fx, "Jobs.pas", marker), strs(&["TWriter::Add(const S: string)"]), "{marker}");
        }
    }

    /// types an element of a generic list and of an array property
    #[test]
    fn types_an_element_of_a_generic_list_and_of_an_array_property() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-generic-item"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-array-property"), strs(&["TWriter::Add(const S: string)"]));
    }

    /// reaches a record through a pointer to it
    #[test]
    fn reaches_a_record_through_a_pointer_to_it() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-pointer-record"), strs(&["TPoint2::Offset(DX: Integer)"]));
    }

    /// links nothing out of scope through a subject whose type the project does not declare whole
    #[test]
    fn links_nothing_out_of_scope_through_a_subject_whose_type_the_project_does_not_declare_whole() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-rtl-subject"), strs(&[]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-outside-ancestor"), strs(&[]));
    }

    /// still links what the scope declares when the subject does not declare it
    #[test]
    fn still_links_what_the_scope_declares_when_the_subject_does_not_declare_it() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-unit-routine"), strs(&["Note(const S: string)"]));
    }

    /// links the subject member before a member of the calling class
    #[test]
    fn links_the_subject_member_before_a_member_of_the_calling_class() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-own-add"), strs(&["TCollector::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-shadow"), strs(&["TWriter::Add(const S: string)"]));
    }

    /// keeps a name the scope declares when a subject of unknown type comes first
    #[test]
    fn keeps_a_name_the_scope_declares_when_a_subject_of_unknown_type_comes_first() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-in-scope-blocked"), strs(&["TJob::Log(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-own"), strs(&["TJob::Log(const S: string)"]));
    }

    /// looks at the innermost subject first, and stops at one of unknown type
    #[test]
    fn looks_at_the_innermost_subject_first_and_stops_at_one_of_unknown_type() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-nested-typed"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-nested-blocked"), strs(&[]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-pair-blocked"), strs(&[]));
    }

    /// ends the body where the with statement ends
    #[test]
    fn ends_the_body_where_the_with_statement_ends() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Jobs.pas", "c-in"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-after"), strs(&[]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-then"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-else"), strs(&[]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-inner-then"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-inner-else"), strs(&["TWriter::Add(const S: string)"]));
        assert_eq!(reached(&fx, "Jobs.pas", "c-last"), strs(&[]));
    }

    /// ends the body with the case, repeat, try or begin block around it
    #[test]
    fn ends_the_body_with_the_case_repeat_try_or_begin_block_around_it() {
        let fx = fixture(FILES);
        for marker in ["c-case-in", "c-repeat-in", "c-try-in", "c-begin-in"] {
            assert_eq!(reached(&fx, "Jobs.pas", marker), strs(&["TWriter::Add(const S: string)"]), "{marker}");
        }
        for marker in ["c-case-out", "c-repeat-out", "c-except-out", "c-begin-out"] {
            assert_eq!(reached(&fx, "Jobs.pas", marker), strs(&[]), "{marker}");
        }
    }
}

/// Upstream 7fbc66b7: `__tests__/pascal-helpers.test.ts`.
mod pascal_helpers_7fbc66b7 {
    use super::*;

    /// What the calls and references on the line marked `// marker` in `file` reach, as `kind Owner::Name`.
    fn reached(fx: &Fixture, file: &str, marker: &str) -> Vec<String> {
        let tag = format!("// {marker}");
        let line = fx.line_where(file, marker, |l| l.ends_with(&tag));
        let mut out: Vec<String> = fx
            .edges_on(file, line, &[EdgeKind::Calls, EdgeKind::References])
            .into_iter()
            .map(|(k, t)| format!("{} {}", kind_name(k), t.qualified_name))
            .collect();
        out.sort();
        out
    }

    const FILES: &[(&str, &str)] = &[
        ("Records.pas", r#"unit Records;

interface

type
  TRecord = class
  public
    function ExecQuery(const SQL: string): Integer;
    procedure Refresh;
    function Describe: string;
  end;

  TRecordHelper = class helper for TRecord
  public
    function Count: Integer;
    function Total(Scale: Integer): Integer;
    function Describe: string;
  end;

  TMoreHelper = class helper(TRecordHelper) for TRecord
  public
    procedure Touch;
  end;

  // A descendant declaring a method a helper for its ancestor declares too.
  TSpecial = class(TRecord)
  public
    function Total(Scale: Integer): Integer;
  end;

  TPoint2 = record
    X, Y: Integer;
  end;

  TPoint2Helper = record helper for TPoint2
    procedure Offset(DX: Integer);
    procedure Add(DX, DY: Integer);
  end;

  // Overloads a call's argument count alone can't tell apart.
  TNodeList = class
    function Add(Value: TObject): Integer; overload;
    function Add(Kind: Integer = 0): TObject; overload;
  end;

  TStringsHelper = class helper for TStrings
    procedure AddAll;
  end;

implementation

function TRecord.ExecQuery(const SQL: string): Integer;
begin
  Result := 0;
end;

procedure TRecord.Refresh;
begin
  Total(2); // c-own-class-to-helper
  Describe; // c-own-describe
end;

function TRecord.Describe: string;
begin
  Result := 'record';
end;

function TSpecial.Total(Scale: Integer): Integer;
begin
  Result := Scale;
end;

function TRecordHelper.Describe: string;
begin
  Result := 'helper';
end;

function TRecordHelper.Count: Integer;

  function Twice(N: Integer): Integer;
  begin
    Result := N * 2;
  end;

begin
  Result := Twice(ExecQuery('select count(*)')); // c-helper-body
end;

function TRecordHelper.Total(Scale: Integer): Integer;
begin
  Result := Count * Scale; // c-helper-own-parenless
end;

procedure TMoreHelper.Touch;
begin
  Total(1); // c-parent-helper
  Refresh; // c-helped-parenless
end;

procedure TPoint2Helper.Offset(DX: Integer);
begin
  Inc(X, DX);
end;

procedure TPoint2Helper.Add(DX, DY: Integer);
begin
end;

function TNodeList.Add(Value: TObject): Integer;
begin
  Result := 0;
end;

function TNodeList.Add(Kind: Integer): TObject;
begin
  Result := nil;
end;

procedure TStringsHelper.AddAll;
begin
  Add('x'); // c-rtl-helped
end;

end.
"#),
        ("Ledger.pas", r#"unit Ledger;

interface

type
  TLedger = class
    function Total(Scale: Integer): Integer;
    function Count: Integer;
    procedure Offset(DX: Integer);
  end;

implementation

function TLedger.Total(Scale: Integer): Integer;
begin
  Result := Scale;
end;

function TLedger.Count: Integer;
begin
  Result := 0;
end;

procedure TLedger.Offset(DX: Integer);
begin
end;

end.
"#),
        ("Client.pas", r#"unit Client;

interface

uses
  Records, Ledger;

procedure Use(R: TRecord; var P: TPoint2);

implementation

procedure Use(R: TRecord; var P: TPoint2);
var
  N: Integer;
  S: string;
  Sp: TSpecial;
  List: TNodeList;
begin
  N := List.Add(R); // c-exact-arity
  N := Sp.Total(5); // c-descendant-own
  N := TSpecial(R).Total(6); // c-descendant-cast
  S := R.Describe(); // c-value-hides
  N := R.Total(3); // c-value-call
  N := R.Count; // c-value-parenless
  P.Offset(1); // c-record-value
  with R do
    N := Total(4); // c-with-subject
end;

end.
"#),
        ("JsonLib.pas", r#"unit JsonLib;

interface

type
  TJsonObject = class
    procedure Clear;
  end;

implementation

procedure TJsonObject.Clear;
begin
end;

end.
"#),
        ("JsonHelpers.pas", r#"unit JsonHelpers;

interface

uses
  System.JSON;

type
  TJsonObjectHelper = class helper for TJsonObject
    procedure Reset;
  end;

implementation

procedure TJsonObjectHelper.Reset;
begin
  Clear(); // c-outside-helped
end;

end.
"#),
        ("Controls2.pas", r#"unit Controls2;

interface

uses
  Vcl.Controls;

type
  TWinControlHelper = class helper for TWinControl
    procedure TrySetFocus;
  end;

implementation

procedure TWinControlHelper.TrySetFocus;
begin
end;

end.
"#),
        ("Trees.pas", r#"unit Trees;

interface

uses
  Vcl.Controls;

type
  TTree = class(TCustomControl)
    procedure TrySetFocus;
  end;

  TMemoX = class(TCustomControl)
    procedure Paint2;
  end;

implementation

procedure TTree.TrySetFocus;
begin
end;

procedure TMemoX.Paint2;
begin
end;

end.
"#),
        ("Form1.pas", r#"unit Form1;

interface

uses
  Trees, Controls2;

type
  TForm1 = class
    Tree: TTree;
    Memo: TMemoX;
    procedure Go;
  end;

implementation

procedure TForm1.Go;
begin
  Tree.TrySetFocus; // c-own-beside-outside-helper
  Memo.TrySetFocus; // c-outside-helper-unknown
end;

end.
"#),
        ("FmxHelpers.pas", r#"unit FmxHelpers;

interface

uses
  FMX.Graphics;

type
  TFmxCanvasHelper = class helper for TCanvas
    procedure FillRect(const R: TRect);
  end;

implementation

procedure TFmxCanvasHelper.FillRect(const R: TRect);
begin
end;

end.
"#),
        ("Painter.pas", r#"unit Painter;

interface

uses
  Vcl.Controls, Vcl.Graphics;

type
  TBox = class(TCustomControl)
    procedure PaintBox(const R: TRect);
  end;

implementation

procedure TBox.PaintBox(const R: TRect);
begin
  Canvas.FillRect(R); // c-helper-unit-unused
end;

end.
"#),
        ("Extras.pas", r#"unit Extras;

interface

uses
  Records;

type
  TRecordExtras = class helper for TRecord
    function Archive(Days: Integer): Integer;
  end;

implementation

function TRecordExtras.Archive(Days: Integer): Integer;
begin
  Result := Days;
end;

end.
"#),
        ("Client2.pas", r#"unit Client2;

interface

uses
  Records;

procedure Use2(R: TRecord);

implementation

procedure Use2(R: TRecord);
var
  N: Integer;
begin
  with R do
    N := Archive(1); // c-helper-not-in-scope
end;

end.
"#),
    ];

    /// indexes a helper as a class whose signature says what it helps
    #[test]
    fn indexes_a_helper_as_a_class_whose_signature_says_what_it_helps() {
        let fx = fixture(FILES);
        assert_eq!(fx.node("TRecordHelper").kind, NodeKind::Class);
        assert_eq!(fx.node("TRecordHelper").signature.as_deref(), Some("class helper for TRecord"));
        assert_eq!(fx.node("TPoint2Helper").signature.as_deref(), Some("record helper for TPoint2"));
        assert_eq!(fx.node("TMoreHelper").signature.as_deref(), Some("class helper(TRecordHelper) for TRecord"));
    }

    /// indexes a helper's methods at their bodies, nested routines inside them
    #[test]
    fn indexes_a_helper_s_methods_at_their_bodies_nested_routines_inside_them() {
        let fx = fixture(FILES);
        let count = fx.node("TRecordHelper::Count");
        assert_eq!(count.kind, NodeKind::Method);
        let lines: Vec<&str> = fx.text("Records.pas").split('\n').collect();
        assert!(lines[count.start_line as usize - 1].starts_with("function TRecordHelper.Count: Integer;"), "{}", lines[count.start_line as usize - 1]);
        assert_eq!(fx.node("TRecordHelper::Count::Twice").kind, NodeKind::Function);
        assert_eq!(fx.node("TPoint2Helper::Offset").kind, NodeKind::Method);
    }

    /// references the type a helper helps and extends the helper it descends from
    #[test]
    fn references_the_type_a_helper_helps_and_extends_the_helper_it_descends_from() {
        let fx = fixture(FILES);
        let edges = |qn: &str| -> Vec<String> {
            let mut out: Vec<String> = fx
                .cg
                .get_outgoing_edges(&fx.node(qn).id)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == EdgeKind::References || e.kind == EdgeKind::Extends)
                .map(|e| format!("{} {}", kind_name(e.kind), fx.cg.get_node(&e.target).unwrap().expect("edge target").qualified_name))
                .collect();
            out.sort();
            out
        };
        assert_eq!(edges("TRecordHelper"), strs(&["references TRecord"]));
        assert_eq!(edges("TMoreHelper"), strs(&["extends TRecordHelper", "references TRecord"]));
    }

    /// calls from a helper's method reach its nested routines and the helped type's members
    #[test]
    fn calls_from_a_helper_s_method_reach_its_nested_routines_and_the_helped_type_s_members() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Records.pas", "c-helper-body"), strs(&["calls TRecord::ExecQuery", "calls TRecordHelper::Count::Twice"]));
        assert_eq!(reached(&fx, "Records.pas", "c-helper-own-parenless"), strs(&["calls TRecordHelper::Count"]));
    }

    /// a helper descending from another reaches its members, then the helped type
    #[test]
    fn a_helper_descending_from_another_reaches_its_members_then_the_helped_type() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Records.pas", "c-parent-helper"), strs(&["calls TRecordHelper::Total"]));
        assert_eq!(reached(&fx, "Records.pas", "c-helped-parenless"), strs(&["calls TRecord::Refresh"]));
    }

    /// the helped type's own methods reach a helper its unit declares
    #[test]
    fn the_helped_type_s_own_methods_reach_a_helper_its_unit_declares() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Records.pas", "c-own-class-to-helper"), strs(&["calls TRecordHelper::Total"]));
    }

    /// a value of the helped type reaches the methods of the helper in scope
    #[test]
    fn a_value_of_the_helped_type_reaches_the_methods_of_the_helper_in_scope() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Client.pas", "c-value-call"), strs(&["calls TRecordHelper::Total"]));
        assert_eq!(reached(&fx, "Client.pas", "c-value-parenless"), strs(&["calls TRecordHelper::Count"]));
        assert_eq!(reached(&fx, "Client.pas", "c-record-value"), strs(&["calls TPoint2Helper::Offset"]));
        assert_eq!(reached(&fx, "Client.pas", "c-with-subject"), strs(&["calls TRecordHelper::Total"]));
    }

    /// a helper's method hides the type's own of its name on a value, not in the type's own methods
    #[test]
    fn a_helper_s_method_hides_the_type_s_own_of_its_name_on_a_value_not_in_the_type_s_own_methods() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Client.pas", "c-value-hides"), strs(&["calls TRecordHelper::Describe"]));
        assert_eq!(reached(&fx, "Records.pas", "c-own-describe"), strs(&["calls TRecord::Describe"]));
    }

    /// a descendant's own method comes before a helper for its ancestor
    #[test]
    fn a_descendant_s_own_method_comes_before_a_helper_for_its_ancestor() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Client.pas", "c-descendant-own"), strs(&["calls TSpecial::Total"]));
        // The typecast is a use of the type as well.
        assert_eq!(reached(&fx, "Client.pas", "c-descendant-cast"), strs(&["calls TSpecial::Total", "references TSpecial"]));
    }

    /// a helper the unit neither declares nor uses adds nothing
    #[test]
    fn a_helper_the_unit_neither_declares_nor_uses_adds_nothing() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Client2.pas", "c-helper-not-in-scope"), strs(&[]));
        // Nor is its method a guess by name: the VCL canvas's FillRect is no FireMonkey helper's.
        assert_eq!(reached(&fx, "Painter.pas", "c-helper-unit-unused"), strs(&[]));
    }

    /// a call a helper's name settles by its receiver's type reaches the overload taking its arguments exactly
    #[test]
    fn a_call_a_helper_s_name_settles_by_its_receiver_s_type_reaches_the_overload_taking_its_arguments_exactly() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Client.pas", "c-exact-arity"), strs(&["calls TNodeList::Add"]));
        let add = fx
            .cg
            .get_outgoing_edges(&fx.node("Use").id)
            .unwrap()
            .into_iter()
            .map(|e| (e.kind, fx.cg.get_node(&e.target).unwrap().expect("edge target")))
            .find(|(k, t)| *k == EdgeKind::Calls && t.qualified_name == "TNodeList::Add")
            .expect("a call of TNodeList::Add from Use");
        assert_eq!(add.1.signature.as_deref(), Some("(Value: TObject): Integer"));
    }

    /// a helper for a type outside the project reaches nothing of the project's by name
    #[test]
    fn a_helper_for_a_type_outside_the_project_reaches_nothing_of_the_project_s_by_name() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Records.pas", "c-rtl-helped"), strs(&[]));
        // `TJsonObject` is System.JSON's there, not JsonLib's, which the unit doesn't use.
        assert_eq!(reached(&fx, "JsonHelpers.pas", "c-outside-helped"), strs(&[]));
    }

    /// a receiver's type decides a name a helper for an outside type also declares
    #[test]
    fn a_receiver_s_type_decides_a_name_a_helper_for_an_outside_type_also_declares() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "Form1.pas", "c-own-beside-outside-helper"), strs(&["calls TTree::TrySetFocus"]));
        // TMemoX declares none; the helper for the VCL's TWinControl may well be the one, which nothing here shows.
        assert_eq!(reached(&fx, "Form1.pas", "c-outside-helper-unknown"), strs(&[]));
    }
}

/// Upstream f4c37e4e: `__tests__/pascal-inscope-calls.test.ts`.
mod pascal_inscope_calls_f4c37e4e {
    use super::*;

    /// The calls on the line holding `// marker` in `file`, as `kind Owner::Name @file`.
    fn reached(fx: &Fixture, marker: &str, file: &str) -> Vec<String> {
        let tag = format!("// {marker}");
        let line = fx.line_where(file, marker, |l| l.contains(&tag));
        let mut out: Vec<String> = fx
            .edges_on(file, line, &[EdgeKind::Calls])
            .into_iter()
            .map(|(_, t)| format!("{} {} @{}", t.kind.as_str(), t.qualified_name, t.file_path))
            .collect();
        out.sort();
        out
    }

    const FILES: &[(&str, &str)] = &[
        ("MathUnit.pas", r#"unit MathUnit;

interface

function Max(A, B: Integer): Integer;
procedure Log(const S: string);
procedure Hook(N: Integer);
function TColorRec(R, G, B: Byte): Integer;

implementation

function Max(A, B: Integer): Integer;
begin
  if A > B then Result := A else Result := B;
end;

procedure Log(const S: string);
begin
end;

procedure Hook(N: Integer);
begin
end;

function TColorRec(R, G, B: Byte): Integer;
begin
  Result := R;
end;

end.
"#),
        ("Say1.pas", r#"unit Say1;

interface

procedure Say(const S: string);

implementation

procedure Say(const S: string);
begin
end;

procedure Secret(N: Integer);
begin
end;

end.
"#),
        ("Say2.pas", r#"unit Say2;

interface

procedure Say(const Fmt: string; const Args: array of const);

implementation

procedure Say(const Fmt: string; const Args: array of const);
begin
end;

end.
"#),
        ("Talk.pas", r#"unit Talk;

interface

uses
  Say1, Say2;

type
  TNoise = class
    procedure Say(const S: string);
    procedure Secret(N: Integer);
  end;

procedure Speak;

implementation

procedure TNoise.Say(const S: string);
begin
end;

procedure TNoise.Secret(N: Integer);
begin
end;

procedure Speak;
begin
  Say('x'); // c-overload-one
  Say('%d', [1]); // c-overload-two
  Secret(1); // c-private
end;

end.
"#),
        ("FastUnit.pas", r#"unit FastUnit;

interface

{$ifdef PUREPASCAL}
var
  MoveFast: procedure(const Source; var Dest; Count: Integer) = nil;
{$else}
procedure MoveFast(const Source; var Dest; Count: Integer);
{$endif}

{$ifdef NOINLINE}
type
  ToByte = Byte;
{$else}
function ToByte(Value: Cardinal): Cardinal;
{$endif}

implementation

{$ifndef PUREPASCAL}
  {$I FastUnit.asm.inc}
{$endif}

{$ifndef NOINLINE}
function ToByte(Value: Cardinal): Cardinal;
begin
  Result := Value and 255;
end;
{$endif}

end.
"#),
        ("FastUnit.asm.inc", r#"procedure MoveFast(const Source; var Dest; Count: Integer);
begin
end;
"#),
        ("Sections.pas", r#"unit Sections;

interface

{ The routines below are documented in the
  implementation. }

procedure Visible(N: Integer);

implementation

procedure Visible(N: Integer);
begin
end;

end.
"#),
        ("Native.pas", r#"unit Native;

interface

{$ifdef OSPOSIX}

implementation // do-nothing unit on POSIX

{$else}

procedure NativeCall(N: Integer);

implementation

procedure NativeCall(N: Integer);
begin
end;

{$endif}

end.
"#),
        ("Headers.pas", r#"unit Headers;

interface

{$I Headers.decl.inc}

implementation

procedure FromInclude(N: Integer);
begin
end;

end.
"#),
        ("Headers.decl.inc", r#"procedure FromInclude(N: Integer);
"#),
        ("SysInfo.pas", r#"unit SysInfo;

interface

var
  Ready: Boolean;

{$ifdef LINUX} function {$endif} CpuCount: Cardinal;

implementation

{$ifdef LINUX}
function CpuCount: Cardinal;
begin
  Result := 1;
end;
{$endif}

end.
"#),
        ("Consumer.pas", r#"unit Consumer;

interface

uses
  FastUnit, Sections, Native, Headers, SysInfo;

procedure Consume;

implementation

procedure Consume;
var
  A, B: Integer;
  C: Cardinal;
begin
  MoveFast(A, B, 4); // c-alt-variable
  C := ToByte(C); // c-alt-type
  Visible(1); // c-comment-implementation
  NativeCall(2); // c-ifdef-implementation
  FromInclude(3); // c-interface-include
  C := CpuCount(); // c-directive-in-header
end;

end.
"#),
        ("Caller.pas", r#"unit Caller;

interface

uses
  MathUnit;

type
  // Namesakes in the calling file, which a guess by name prefers.
  TOther = class
    function Max(A, B: Integer): Integer;
    procedure Log(const S: string);
    procedure Hook(N: Integer);
    function Fact(N: Integer): Integer;
  end;

  TColorRec = record
    R, G, B: Byte;
  end;

  TWorker = class
    procedure Log(const S: string);
    procedure Run;
  end;

var
  Hook: procedure(N: Integer);

procedure UseMax;
procedure Show(Log: TProc<string>);
function Fact(N: Integer): Integer;

implementation

function TOther.Max(A, B: Integer): Integer;
begin
  Result := A;
end;

procedure TOther.Log(const S: string);
begin
end;

procedure TOther.Hook(N: Integer);
begin
end;

function TOther.Fact(N: Integer): Integer;
begin
  Result := N;
end;

procedure TWorker.Log(const S: string);
begin
end;

procedure TWorker.Run;
begin
  Log('working'); // c-class-member
end;

procedure UseMax;
var
  C: Integer;
begin
  C := Max(1, 2); // c-used-unit
  Hook(3); // c-procedural-variable
  C := TColorRec(C); // c-typecast
end;

procedure Show(Log: TProc<string>);
begin
  Log('x'); // c-parameter
end;

function Fact(N: Integer): Integer;
begin
  if N > 1 then
    Result := N * Fact(N - 1) // c-recursion
  else
    Result := 1;
end;

end.
"#),
    ];

    /// links the used unit's routine, not a namesake method in the calling file
    #[test]
    fn links_the_used_unit_s_routine_not_a_namesake_method_in_the_calling_file() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-used-unit", "Caller.pas"), strs(&["function Max @MathUnit.pas"]));
    }

    /// links the calling class's own method before a routine of a unit it uses
    #[test]
    fn links_the_calling_class_s_own_method_before_a_routine_of_a_unit_it_uses() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-class-member", "Caller.pas"), strs(&["method TWorker::Log @Caller.pas"]));
    }

    /// links the unit's own data holding a routine, which the call runs
    #[test]
    fn links_the_unit_s_own_data_holding_a_routine_which_the_call_runs() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-procedural-variable", "Caller.pas"), strs(&["variable Hook @Caller.pas"]));
    }

    /// links no routine where the name is a type: a typecast
    #[test]
    fn links_no_routine_where_the_name_is_a_type_a_typecast() {
        let fx = fixture(FILES);
        let routines: Vec<String> = reached(&fx, "c-typecast", "Caller.pas")
            .into_iter()
            .filter(|r| r.starts_with("function") || r.starts_with("method"))
            .collect();
        assert_eq!(routines, strs(&[]));
    }

    /// links no routine where the name is a parameter of the calling routine
    #[test]
    fn links_no_routine_where_the_name_is_a_parameter_of_the_calling_routine() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-parameter", "Caller.pas"), strs(&[]));
    }

    /// keeps a routine calling itself
    #[test]
    fn keeps_a_routine_calling_itself() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-recursion", "Caller.pas"), strs(&["function Fact @Caller.pas"]));
    }

    /// takes overloads of one name from all the units in scope, by the call's arguments
    #[test]
    fn takes_overloads_of_one_name_from_all_the_units_in_scope_by_the_call_s_arguments() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-overload-one", "Talk.pas"), strs(&["function Say @Say1.pas"]));
        assert_eq!(reached(&fx, "c-overload-two", "Talk.pas"), strs(&["function Say @Say2.pas"]));
    }

    /// links no routine a used unit's implementation alone declares
    #[test]
    fn links_no_routine_a_used_unit_s_implementation_alone_declares() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-private", "Talk.pas"), strs(&[]));
    }

    /// links the routine of a name its unit also declares as data, under another {$ifdef}
    #[test]
    fn links_the_routine_of_a_name_its_unit_also_declares_as_data_under_another_ifdef() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-alt-variable", "Consumer.pas"), strs(&["function MoveFast @FastUnit.asm.inc"]));
    }

    /// links the routine of a name its unit also declares as a type, under another {$ifdef}
    #[test]
    fn links_the_routine_of_a_name_its_unit_also_declares_as_a_type_under_another_ifdef() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-alt-type", "Consumer.pas"), strs(&["function ToByte @FastUnit.pas"]));
    }

    /// finds a used unit's interface past a comment line starting with "implementation"
    #[test]
    fn finds_a_used_unit_s_interface_past_a_comment_line_starting_with_implementation() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-comment-implementation", "Consumer.pas"), strs(&["function Visible @Sections.pas"]));
    }

    /// finds the interface an {$ifdef} branch declares after another branch opened the implementation
    #[test]
    fn finds_the_interface_an_ifdef_branch_declares_after_another_branch_opened_the_implementation() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-ifdef-implementation", "Consumer.pas"), strs(&["function NativeCall @Native.pas"]));
    }

    /// reads the name of an interface routine past a directive in its header
    #[test]
    fn reads_the_name_of_an_interface_routine_past_a_directive_in_its_header() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-directive-in-header", "Consumer.pas"), strs(&["function CpuCount @SysInfo.pas"]));
    }

    /// counts a routine an include file in the interface declares as exported
    #[test]
    fn counts_a_routine_an_include_file_in_the_interface_declares_as_exported() {
        let fx = fixture(FILES);
        // Its declaration there or its body in the unit's file: one routine.
        let got = reached(&fx, "c-interface-include", "Consumer.pas");
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0] == "function FromInclude @Headers.pas" || got[0] == "function FromInclude @Headers.decl.inc", "{got:?}");
    }
}

/// Upstream b9285eb7: `__tests__/pascal-inherited-calls.test.ts`.
mod pascal_inherited_calls_b9285eb7 {
    use super::*;

    /// The calls on the line marked `// marker` in `file`, as `kind Owner::Name(signature) @file`.
    fn reached(fx: &Fixture, marker: &str, file: &str) -> Vec<String> {
        let tag = format!("// {marker}");
        let line = fx.line_where(file, marker, |l| l.trim_end().ends_with(&tag));
        let mut out: Vec<String> = fx
            .edges_on(file, line, &[EdgeKind::Calls])
            .into_iter()
            .map(|(_, t)| format!("{} {}{} @{}", t.kind.as_str(), t.qualified_name, t.signature.unwrap_or_default(), t.file_path))
            .collect();
        out.sort();
        out
    }

    const FILES: &[(&str, &str)] = &[
        ("Base.pas", r#"unit Base;

interface

type
  TBase = class
  private
    function GetItem(I: Integer): Integer;
  public
    constructor Create; overload; virtual;
    constructor Create(AOwner: TObject); overload; virtual;
    procedure Run(N: Integer); virtual;
    procedure Stop; virtual;
    function Value: Integer; virtual;
    procedure Put(const S: string); overload; virtual;
    procedure Put(N: Integer); overload; virtual;
    procedure Log(const S: string; N: Integer); overload; virtual;
    property Items[I: Integer]: Integer read GetItem;
  end;

  IRunner = interface
    procedure Walk(N: Integer);
  end;

implementation

constructor TBase.Create;
begin
end;

constructor TBase.Create(AOwner: TObject);
begin
end;

function TBase.GetItem(I: Integer): Integer;
begin
  Result := I;
end;

procedure TBase.Run(N: Integer);
begin
end;

procedure TBase.Stop;
begin
end;

function TBase.Value: Integer;
begin
  Result := 0;
end;

procedure TBase.Put(const S: string);
begin
end;

procedure TBase.Put(N: Integer);
begin
end;

procedure TBase.Log(const S: string; N: Integer);
begin
end;

end.
"#),
        ("Mid.pas", r#"unit Mid;

interface

uses Classes, Base;

type
  TMid = class(TBase)
  public
    class constructor Create;
    procedure Stop; override;
    procedure Log(const S: string); overload;
  end;

  TPlain = class(TPersistent)
  public
    procedure Idle;
  end;

implementation

class constructor TMid.Create;
begin
end;

procedure TMid.Stop;
begin
end;

procedure TMid.Log(const S: string);
begin
end;

procedure TPlain.Idle;
begin
end;

end.
"#),
        ("Other.pas", r#"unit Other;

interface

type
  TComponent = class
  public
    constructor Create(AOwner: TComponent); virtual;
  end;

implementation

constructor TComponent.Create(AOwner: TComponent);
begin
end;

end.
"#),
        ("Child.pas", r#"unit Child;

interface

uses Classes, Base, Mid;

type
  TChild = class(TMid)
  private
    FList: TObject;
  public
    constructor Create(AOwner: TObject); override;
    constructor CreateEmpty;
    procedure Run(N: Integer); override;
    procedure Stop; override;
    function Value: Integer; override;
    procedure Put(N: Integer); override;
    procedure Go;
  end;

  TImpl = class(TPlain, IRunner)
  public
    procedure Walk(N: Integer);
  end;

  TOutside = class(TComponent)
  public
    constructor Create(AOwner: TComponent); override;
  end;

  TBaseHelper = class helper for TBase
  public
    procedure Run(N: Integer);
  end;

function Compute(N: Integer): Integer;

implementation

function Compute(N: Integer): Integer;
begin
  Result := N;
end;

constructor TChild.Create(AOwner: TObject);
begin
  inherited; // c-bare-overload
end;

constructor TChild.CreateEmpty;
begin
  inherited Create; // c-named-overload
end;

procedure TChild.Run(N: Integer);
begin
  inherited Run(N); // c-named
  inherited; // c-bare
end;

procedure TChild.Stop;
begin
  inherited Stop; // c-nearest
end;

function TChild.Value: Integer;
begin
  Result := inherited Value + 1; // c-read
end;

procedure TChild.Put(N: Integer);
begin
  inherited; // c-bare-types
end;

procedure TChild.Go;
var
  X: Integer;
begin
  inherited Run(1); // c-other-name
  Run(2); // c-self
  inherited Log('a', 1); // c-overload-up
  X := inherited Items[0]; // c-property
  with FList do inherited Run(3); // c-with
  inherited Run(Compute(4)); // c-args
end;

procedure TImpl.Walk(N: Integer);
begin
  inherited Walk(N); // c-interface
end;

constructor TOutside.Create(AOwner: TComponent);
begin
  inherited Create(AOwner); // c-outside
end;

procedure TBaseHelper.Run(N: Integer);
begin
  inherited Run(N); // c-helper
end;

end.
"#),
    ];

    /// links `inherited Name(…)` to the ancestor's method, from the overriding method
    #[test]
    fn links_inherited_name_to_the_ancestor_s_method_from_the_overriding_method() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-named", "Child.pas"), strs(&["method TBase::Run(N: Integer) @Base.pas"]));
    }

    /// links a bare `inherited` to the ancestor's method of the routine's own name
    #[test]
    fn links_a_bare_inherited_to_the_ancestor_s_method_of_the_routine_s_own_name() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-bare", "Child.pas"), strs(&["method TBase::Run(N: Integer) @Base.pas"]));
    }

    /// links the nearest ancestor that declares the name, not one further up
    #[test]
    fn links_the_nearest_ancestor_that_declares_the_name_not_one_further_up() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-nearest", "Child.pas"), strs(&["method TMid::Stop @Mid.pas"]));
    }

    /// links an inherited method of another name than the calling one
    #[test]
    fn links_an_inherited_method_of_another_name_than_the_calling_one() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-other-name", "Child.pas"), strs(&["method TBase::Run(N: Integer) @Base.pas"]));
    }

    /// leaves a plain call to the class's own method as it was
    #[test]
    fn leaves_a_plain_call_to_the_class_s_own_method_as_it_was() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-self", "Child.pas"), strs(&["method TChild::Run(N: Integer) @Child.pas"]));
    }

    /// links an inherited function read for its value
    #[test]
    fn links_an_inherited_function_read_for_its_value() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-read", "Child.pas"), strs(&["method TBase::Value: Integer @Base.pas"]));
    }

    /// picks the overload a bare call passes its own parameters to
    #[test]
    fn picks_the_overload_a_bare_call_passes_its_own_parameters_to() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-bare-overload", "Child.pas"), strs(&["method TBase::Create(AOwner: TObject) @Base.pas"]));
    }

    /// picks the overload a named call passes its arguments to, never a class constructor
    #[test]
    fn picks_the_overload_a_named_call_passes_its_arguments_to_never_a_class_constructor() {
        let fx = fixture(FILES);
        // TMid's `class constructor Create` takes no arguments either, but only the runtime runs it.
        assert_eq!(reached(&fx, "c-named-overload", "Child.pas"), strs(&["method TBase::Create @Base.pas"]));
    }

    /// picks, for a bare call, the overload with the routine's own parameter types
    #[test]
    fn picks_for_a_bare_call_the_overload_with_the_routine_s_own_parameter_types() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-bare-types", "Child.pas"), strs(&["method TBase::Put(N: Integer) @Base.pas"]));
    }

    /// goes on up an overload set when the nearest overload takes other arguments
    #[test]
    fn goes_on_up_an_overload_set_when_the_nearest_overload_takes_other_arguments() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-overload-up", "Child.pas"), strs(&["method TBase::Log(const S: string; N: Integer) @Base.pas"]));
    }

    /// links nothing where the nearest declaration of the name is a property
    #[test]
    fn links_nothing_where_the_nearest_declaration_of_the_name_is_a_property() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-property", "Child.pas"), strs(&[]));
    }

    /// links the ancestor in a `with` body, whatever the subject
    #[test]
    fn links_the_ancestor_in_a_with_body_whatever_the_subject() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-with", "Child.pas"), strs(&["method TBase::Run(N: Integer) @Base.pas"]));
    }

    /// still links the calls in an inherited call's arguments
    #[test]
    fn still_links_the_calls_in_an_inherited_call_s_arguments() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-args", "Child.pas"), strs(&["function Compute(N: Integer): Integer @Child.pas", "method TBase::Run(N: Integer) @Base.pas"]));
    }

    /// links no method of an interface the class implements
    #[test]
    fn links_no_method_of_an_interface_the_class_implements() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-interface", "Child.pas"), strs(&[]));
    }

    /// links nothing for an ancestor outside the project, nor a namesake the class cannot see
    #[test]
    fn links_nothing_for_an_ancestor_outside_the_project_nor_a_namesake_the_class_cannot_see() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-outside", "Child.pas"), strs(&[]));
    }

    /// links a helper's inherited call to the method of the type it helps
    #[test]
    fn links_a_helper_s_inherited_call_to_the_method_of_the_type_it_helps() {
        let fx = fixture(FILES);
        assert_eq!(reached(&fx, "c-helper", "Child.pas"), strs(&["method TBase::Run(N: Integer) @Base.pas"]));
    }
}

/// Upstream 73c6cff6: `__tests__/pascal-conditional-blocks.test.ts` — a conditional whose branches
/// each open a block for the code after it to close: the routine around it ends at its own end.
mod pascal_conditional_blocks_73c6cff6 {
    use super::*;

    fn pre_parse(code: &str) -> String {
        codegraph_extract::pre_parse("Demo.pas", code, Language::Pascal)
    }

    /// Whether the unit parses whole: a `unit` node and no error anywhere.
    fn parses_whole(code: &str) -> bool {
        let grammar = codegraph_extract::grammar_for("pascal").expect("the pascal grammar");
        let tree = codegraph_extract::ts::parse(&grammar, "pascal", &pre_parse(code)).expect("a parse");
        let root = tree.root_node();
        let mut cursor = root.walk();
        let has_unit = root.named_children(&mut cursor).any(|c| c.kind() == "unit");
        !root.has_error() && has_unit
    }

    /// Every routine's calls as `Caller->Callee`, sorted, and each routine's lines as `Name:start-end`.
    fn extract_of(code: &str, file: &str) -> (Vec<String>, Vec<String>) {
        let result = extract_from_source(file, code, Language::Pascal, &[], &[]);
        let name_of = |id: &str| result.nodes.iter().find(|n| n.id == id).map_or("undefined".to_string(), |n| n.name.clone());
        let mut calls: Vec<String> = result
            .unresolved_references
            .iter()
            .filter(|r| r.reference_kind.as_str() == "calls")
            .map(|r| format!("{}->{}", name_of(&r.from_node_id), r.reference_name))
            .collect();
        calls.sort();
        let mut routines: Vec<&Node> = result
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Method | NodeKind::Function) && n.start_line != n.end_line)
            .collect();
        routines.sort_by_key(|n| n.start_line);
        let routines = routines.iter().map(|n| format!("{}:{}-{}", n.name, n.start_line, n.end_line)).collect();
        (calls, routines)
    }

    // mORMot2's shape: on x86 a `case` whose `else` the shared code ends, elsewhere a `begin` that it ends, with
    // conditionals of its own in that branch.
    const CASE_OR_BEGIN: &str = r#"unit Fakes;

interface

type
  TFake = class
    procedure GetParams(var Ctxt: TContext);
    function Find(const Name: string): Integer;
  end;

implementation

procedure TFake.GetParams(var Ctxt: TContext);
var
  V: Pointer;
  Arg: Integer;
begin
  for Arg := 1 to Ctxt.Count do
  begin
    V := nil;
    {$ifdef CPUX86}
    case Ctxt.Reg[Arg] of
      1:
        RaiseError(Ctxt);
      2:
        V := @Ctxt.EDX;
    else
    {$else}
    {$ifdef HAS_FPREG}
    if Ctxt.FPReg[Arg] > 0 then
      V := @Ctxt.FPRegs[Arg]
    else
    {$endif HAS_FPREG}
      if Ctxt.Reg[Arg] > 0 then
        V := @Ctxt.Regs[Arg];
    if V = nil then
    begin
    {$endif CPUX86}
      if Ctxt.OnStack[Arg] then
        V := @Ctxt.Stack[Arg]
      else
        V := @Ctxt.Vars[Arg];
    end;
    Ctxt.Value[Arg] := Deref(V);
  end;
  Finish(Ctxt);
end;

function TFake.Find(const Name: string): Integer;
begin
  Result := LockedFind(Name);
end;

end.
"#;

    // mORMot's lock idiom: a `try` where the compiler makes it cheap, else a plain block, the same `end` closing either.
    const TRY_OR_BEGIN: &str = r#"unit Queues;

interface

type
  TQueue = class
    function Pop(out Value: Integer): Boolean;
    procedure Push(Value: Integer);
  end;

implementation

function TQueue.Pop(out Value: Integer): Boolean;
begin
  Lock(fSafe);
  {$ifdef HASFASTTRYFINALLY}
  try
  {$else}
  begin
  {$endif HASFASTTRYFINALLY}
    Result := Take(Value);
  {$ifdef HASFASTTRYFINALLY}
  finally
  {$endif HASFASTTRYFINALLY}
    Unlock(fSafe);
  end;
end;

procedure TQueue.Push(Value: Integer);
begin
  Store(Value);
end;

end.
"#;

    // DWScript's shape: a Pascal body beside an assembler one right after the header, the Pascal one holding a
    // conditional of its own.
    const PASCAL_OR_ASM: &str = r#"unit Atomics;

interface

function AtomicInc(var Value: Integer): Integer;
function AtomicDec(var Value: Integer): Integer;

implementation

function AtomicInc(var Value: Integer): Integer;
{$ifndef WIN32_ASM}
begin
  {$ifdef WINDOWS}
  Result := WinIncrement(Value);
  {$else}
  Result := PortableIncrement(Value);
  {$endif}
{$else}
asm
  mov ecx, eax
  mov eax, 1
  lock xadd [ecx], eax
  inc eax
{$endif}
end;

function AtomicDec(var Value: Integer): Integer;
begin
  Result := PortableDecrement(Value);
end;

end.
"#;

    // Two branches that each open a `begin` (which the preParse handled) but hold a conditional of their own.
    const BEGINS_WITH_NESTED: &str = r#"unit Macs;

interface

procedure Scan(Info: PInfo);
procedure After;

implementation

procedure Scan(Info: PInfo);
begin
  while Info <> nil do
  begin
    {$ifdef OSDARWIN}
    if Info^.Family = AF_LINK then
    begin
      {$ifdef OSIOS}
      if Info^.Len <> 2 then
      {$endif OSIOS}
        AddLinkMac(Info);
    {$else}
    if Info^.Family = AF_PACKET then
    begin
      AddPacketMac(Info);
    {$endif OSDARWIN}
      Count(Info);
    end;
    Info := Info^.Next;
  end;
end;

procedure After;
begin
  Finish(1);
end;

end.
"#;

    // DWScript's dwsSHA512 shape: the conditional right after the header holds, at its start, one whose branches
    // each open the body. With the outer directives blanked, the inner conditional came right after the header,
    // where the grammar reads alternative bodies only.
    const NESTED_AT_BODY_START: &str = r#"unit Swaps;

interface

procedure Swap64(const A: PUInt64; var R: UInt64);
procedure After;

implementation

procedure Swap64(const A: PUInt64; var R: UInt64);
{$ifndef WIN32_ASM}
{$ifndef CPUX64}
  function Swap32(V: Cardinal): Cardinal;
  begin
    Result := Rotate(V);
  end;

begin
  R := Swap32(A^);
{$else CPUX64}
begin
  R := Shuffle(A^)
{$endif CPUX64}
{$else WIN32_ASM}
asm
  mov ecx, eax
  bswap ecx
{$endif WIN32_ASM}
end;

procedure After;
begin
  Finish(1);
end;

end.
"#;

    // DWScript's dwsXXHash shape: assembler first, then a conditional holding another assembler version beside the
    // Pascal body. With both assembler branches blanked, the inner conditional comes right after the header.
    const ASSEMBLER_FIRST: &str = r#"unit Hashes;

interface

function Tail(Data: Pointer; Size: Cardinal): Cardinal;
function After: Cardinal;

implementation

function Tail(Data: Pointer; Size: Cardinal): Cardinal;
{$ifdef WIN32_ASM}
asm
  push ebx
  pop ebx
{$else}{$ifdef WIN64_ASM}
asm
  push rbx
  pop rbx
{$else}
var
  I: Integer;
begin
  Result := Mix(Data, Size);
{$endif}{$endif}
end;

function After: Cardinal;
begin
  Result := Finish(1);
end;

end.
"#;

    const FIXTURES: [(&str, &str); 6] = [
        ("a case on one branch and a begin on the other", CASE_OR_BEGIN),
        ("a try on one branch and a begin on the other", TRY_OR_BEGIN),
        ("a Pascal body holding a conditional beside an assembler one", PASCAL_OR_ASM),
        ("two begins on branches that hold conditionals", BEGINS_WITH_NESTED),
        ("a conditional that opens the body nested at its start, after the header", NESTED_AT_BODY_START),
        ("a Pascal body nested after two assembler ones", ASSEMBLER_FIRST),
    ];

    /// parses a unit whole past %s
    #[test]
    fn parses_a_unit_whole_past_each_conditional_shape() {
        for (name, code) in FIXTURES {
            assert!(parses_whole(code), "{name}");
        }
    }

    /// ends the routine at its own end, and gives the routine after it its node and calls
    #[test]
    fn ends_the_routine_at_its_own_end_and_gives_the_routine_after_it_its_node_and_calls() {
        let (calls, routines) = extract_of(CASE_OR_BEGIN, "Fakes.pas");
        assert_eq!(routines, strs(&["GetParams:13-47", "Find:49-52"]));
        assert_eq!(calls, strs(&["Find->LockedFind", "GetParams->Deref", "GetParams->Finish", "GetParams->RaiseError"]));
    }

    /// reads a try kept where another branch opens a begin, finally and all
    #[test]
    fn reads_a_try_kept_where_another_branch_opens_a_begin_finally_and_all() {
        let (calls, routines) = extract_of(TRY_OR_BEGIN, "Queues.pas");
        assert_eq!(routines, strs(&["Pop:13-27", "Push:29-32"]));
        assert_eq!(calls, strs(&["Pop->Lock", "Pop->Take", "Pop->Unlock", "Push->Store"]));
    }

    /// reads the Pascal body when it holds a conditional of its own
    #[test]
    fn reads_the_pascal_body_when_it_holds_a_conditional_of_its_own() {
        let (calls, routines) = extract_of(PASCAL_OR_ASM, "Atomics.pas");
        assert_eq!(routines, strs(&["AtomicInc:10-25", "AtomicDec:27-30"]));
        assert_eq!(calls, strs(&["AtomicDec->PortableDecrement", "AtomicInc->PortableIncrement", "AtomicInc->WinIncrement"]));
    }

    /// keeps one begin of two when the branches hold conditionals of their own
    #[test]
    fn keeps_one_begin_of_two_when_the_branches_hold_conditionals_of_their_own() {
        let (calls, routines) = extract_of(BEGINS_WITH_NESTED, "Macs.pas");
        assert_eq!(routines, strs(&["Scan:10-30", "After:32-35"]));
        assert_eq!(calls, strs(&["After->Finish", "Scan->AddLinkMac", "Scan->AddPacketMac", "Scan->Count"]));
    }

    /// reads the body when the conditional that opens it ends up right after the header
    #[test]
    fn reads_the_body_when_the_conditional_that_opens_it_ends_up_right_after_the_header() {
        let (calls, routines) = extract_of(NESTED_AT_BODY_START, "Swaps.pas");
        assert_eq!(routines, strs(&["Swap64:10-29", "Swap32:13-16", "After:31-34"]));
        assert_eq!(calls, strs(&["After->Finish", "Swap32->Rotate", "Swap64->Shuffle", "Swap64->Swap32"]));
        let (calls, routines) = extract_of(ASSEMBLER_FIRST, "Hashes.pas");
        assert_eq!(routines, strs(&["Tail:10-25", "After:27-30"]));
        assert_eq!(calls, strs(&["After->Finish", "Tail->Mix"]));
    }

    /// keeps every offset and line, CRLF included
    #[test]
    fn keeps_every_offset_and_line_crlf_included() {
        let breaks = |s: &str| -> Vec<usize> { s.match_indices("\r\n").map(|(i, _)| i).collect() };
        for (name, code) in FIXTURES {
            let crlf = code.replace('\n', "\r\n");
            let out = pre_parse(&crlf);
            assert_eq!(out.len(), crlf.len(), "{name}");
            assert_eq!(breaks(&out), breaks(&crlf), "{name}");
        }
    }

    /// blanks only the begin of the branch that is not kept
    #[test]
    fn blanks_only_the_begin_of_the_branch_that_is_not_kept() {
        let line = |code: &str, n: usize| -> String { pre_parse(code).split('\n').nth(n - 1).unwrap_or_default().to_string() };
        // The case and the try stay; the begin beside each goes.
        assert_eq!(line(CASE_OR_BEGIN, 22), "    case Ctxt.Reg[Arg] of");
        assert_eq!(line(CASE_OR_BEGIN, 37), "         ");
        assert_eq!(line(TRY_OR_BEGIN, 17), "  try");
        assert_eq!(line(TRY_OR_BEGIN, 19), "       ");
        // Of two begins, the first stays.
        assert_eq!(line(BEGINS_WITH_NESTED, 16), "    begin");
        assert_eq!(line(BEGINS_WITH_NESTED, 23), "         ");
        // The assembler branches go whole, and the conditional they leave right after the header loses its directives.
        assert_eq!(line(PASCAL_OR_ASM, 13), "  {$ifdef WINDOWS}");
        assert_eq!(line(PASCAL_OR_ASM, 21).trim(), "");
        assert_eq!(line(ASSEMBLER_FIRST, 15).trim(), "");
        assert_eq!(line(ASSEMBLER_FIRST, 19).trim(), "");
        assert_eq!(line(ASSEMBLER_FIRST, 24).trim(), "");
    }

    /// leaves alone branches it cannot tell one of to keep
    #[test]
    fn leaves_alone_branches_it_cannot_tell_one_of_to_keep() {
        // Each branch opens a case: neither can be read as the other's statements.
        let two_cases = r#"unit Keep;

interface

procedure Pick(K: Integer);

implementation

procedure Pick(K: Integer);
begin
  {$ifdef A}
  case K of
    1: Foo;
  else
  {$else}
  case K + 1 of
    2: Bar;
  else
  {$endif}
    Baz;
  end;
end;

end.
"#;
        assert_eq!(pre_parse(two_cases), two_cases);
        // The branches open different numbers of blocks, and code under the same condition closes the extra one:
        // which branch's blocks the code after them closes, the count can't tell.
        let uneven = r#"unit Keep;

interface

procedure Run;

implementation

procedure Run;
begin
  {$ifdef A}
  with Y do
  begin
    if X then
    begin
  {$else}
  if Z then
  begin
  {$endif A}
    Go;
  {$ifdef A}
    end;
  {$endif A}
  end;
end;

end.
"#;
        assert_eq!(pre_parse(uneven), uneven);
    }

    /// leaves a conditional it did not settle right after a header to the grammar
    #[test]
    fn leaves_a_conditional_it_did_not_settle_right_after_a_header_to_the_grammar() {
        // mORMot's BlowFishCtrInc: whole assembler bodies for two CPUs inside the conditional after the header,
        // which loses its directives. Blanked too, the inner directives would leave `nostackframe; assembler; asm …
        // end; nostackframe; assembler; asm … end;` as plain code; the grammar reads them as alternative bodies.
        let code = r#"unit Ctr;

interface

procedure CtrInc(Iv: PQWord);
function Pop(out Value: Integer): Boolean;

implementation

procedure CtrInc(Iv: PQWord);
{$ifdef ASMINTEL}
{$ifdef ASMX64}
{$ifdef FPC}nostackframe; assembler; asm {$else} asm .noframe {$endif FPC}
  mov rax, qword ptr [Iv]
end;
{$else}
{$ifdef FPC}nostackframe; assembler;{$endif}
asm
  mov ecx, dword ptr [eax]
end;
{$endif ASMX64}
{$else}
begin
  Iv^ := Swap64(Iv^);
end;
{$endif ASMINTEL}

function Pop(out Value: Integer): Boolean;
begin
  {$ifdef HASFASTTRYFINALLY}
  try
  {$else}
  begin
  {$endif HASFASTTRYFINALLY}
    Result := Take(Value);
  {$ifdef HASFASTTRYFINALLY}
  finally
  {$endif HASFASTTRYFINALLY}
    Unlock(1);
  end;
end;

end.
"#;
        let parsed = pre_parse(code);
        let out: Vec<&str> = parsed.split('\n').collect();
        assert_eq!(out[10].trim(), ""); // the conditional after the header: its directives go
        assert_eq!(out[11], "{$ifdef ASMX64}");
        assert_eq!(out[12], "{$ifdef FPC}nostackframe; assembler; asm {$else} asm .noframe {$endif FPC}");
        assert_eq!(out[15], "{$else}");
        // The other routine's begin went, which is what has this pass look again after the header.
        assert_eq!(out[32].trim(), "");
        let pops: Vec<String> = extract_of(code, "Ctr.pas").0.into_iter().filter(|c| c.starts_with("Pop->")).collect();
        assert_eq!(pops, strs(&["Pop->Take", "Pop->Unlock"]));
    }

    /// links a call in the routine after the conditional to that routine
    #[test]
    fn links_a_call_in_the_routine_after_the_conditional_to_that_routine() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("Lib.pas"),
            "unit Lib;\n\ninterface\n\nfunction LockedFind(const Name: string): Integer;\nfunction Deref(P: Pointer): Pointer;\n\nimplementation\n\nfunction LockedFind(const Name: string): Integer; begin Result := 0; end;\nfunction Deref(P: Pointer): Pointer; begin Result := P; end;\n\nend.\n",
        )
        .unwrap();
        fs::write(dir.path().join("Fakes.pas"), CASE_OR_BEGIN.replacen("implementation\n", "implementation\n\nuses Lib;\n", 1)).unwrap();
        let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
        let callers = |name: &str| -> Vec<String> {
            let Some(target) = cg
                .get_nodes_by_kind(NodeKind::Function)
                .unwrap()
                .into_iter()
                .find(|n| n.qualified_name == name && n.file_path == "Lib.pas")
            else {
                return Vec::new();
            };
            cg.get_incoming_edges(&target.id)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == EdgeKind::Calls)
                .map(|e| cg.get_node(&e.source).unwrap().map(|n| n.qualified_name).unwrap_or_default())
                .collect()
        };
        assert_eq!(callers("LockedFind"), strs(&["TFake::Find"]));
        assert_eq!(callers("Deref"), strs(&["TFake::GetParams"]));
    }
}

/// The cases these commits changed in upstream test files that predate them, as the commits leave
/// them: 06803b28 moved `pascal-param-attributes`' method lines to the implementations and added a
/// `pascal-reference-boundaries` case; 8763586c had `pascal-nested-routines`' broken-parse script
/// use the unit it calls into.
mod pascal_edited_cases {
    use super::*;

    // The issue's own unit (#2545), with its bodies calling `Self.Before`.
    const MIN_PAS: &str = r#"unit Min;

interface

type
  TMin = class
  public
    procedure Before;
    procedure WithRef(const [ref] AValue: Integer; const AOther: string);
    procedure After;
  end;

  TNext = class
  public
    procedure Other;
  end;

const
  CAfterClass = 1;

implementation

procedure TMin.Before;
begin
end;

procedure TMin.WithRef(const [ref] AValue: Integer; const AOther: string);
begin
  Self.Before;
end;

procedure TMin.After;
begin
  Self.Before;
end;

procedure TNext.Other;
begin
end;

end.
"#;

    /// `qualifiedName:startLine` of each node of `kind`, sorted.
    fn members(code: &str, kind: NodeKind) -> Vec<String> {
        let result = extract_from_source("Min.pas", code, Language::Pascal, &[], &[]);
        let mut out: Vec<String> =
            result.nodes.iter().filter(|n| n.kind == kind).map(|n| format!("{}:{}", n.qualified_name, n.start_line)).collect();
        out.sort();
        out
    }

    /// 06803b28, pascal-param-attributes: keeps every class member after a `const [ref]` parameter
    #[test]
    fn param_attributes_keeps_every_class_member_after_a_const_ref_parameter() {
        assert_eq!(
            members(MIN_PAS, NodeKind::Method),
            strs(&["TMin::After:32", "TMin::Before:23", "TMin::WithRef:27", "TNext::Other:37"])
        );
        // The parameter after the attribute is not a field of the class.
        assert!(members(MIN_PAS, NodeKind::Field).is_empty());
        assert_eq!(members(MIN_PAS, NodeKind::Constant), strs(&["CAfterClass:19"]));
    }

    /// 06803b28, pascal-param-attributes: keeps the member after a `[ref]` parameter that ends its
    /// list on its own line
    #[test]
    fn param_attributes_keeps_the_member_after_a_ref_parameter_that_ends_its_list() {
        let code = MIN_PAS
            .replace(
                "procedure WithRef(const [ref] AValue: Integer; const AOther: string);",
                "procedure WithRef(const [ref] AValue: Integer);",
            )
            .replace(
                "procedure TMin.WithRef(const [ref] AValue: Integer; const AOther: string);",
                "procedure TMin.WithRef(const [ref] AValue: Integer);",
            );
        assert_eq!(
            members(&code, NodeKind::Method),
            strs(&["TMin::After:32", "TMin::Before:23", "TMin::WithRef:27", "TNext::Other:37"])
        );
    }

    /// The calls and references a routine makes, as `kind:Target`, once each, sorted.
    fn dependencies(cg: &CodeGraph, qualified: &str) -> Vec<String> {
        let mut routines = cg.get_nodes_by_kind(NodeKind::Method).unwrap();
        routines.extend(cg.get_nodes_by_kind(NodeKind::Function).unwrap());
        let node = routines.into_iter().find(|n| n.qualified_name == qualified).unwrap_or_else(|| panic!("{qualified}"));
        let mut out: Vec<String> = cg
            .get_outgoing_edges(&node.id)
            .unwrap()
            .into_iter()
            .filter(|e| matches!(e.kind, EdgeKind::Calls | EdgeKind::References))
            .map(|e| format!("{}:{}", e.kind.as_str(), cg.get_node(&e.target).unwrap().unwrap().qualified_name))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// 06803b28, pascal-reference-boundaries: keeps inherited field receiver calls after relocating
    /// method ranges: %s
    #[test]
    fn reference_boundaries_keeps_inherited_field_receiver_calls_after_relocating_method_ranges() {
        for call in ["Receiver.Run;", "Receiver.Run();"] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(
                dir.path().join("Main.pas"),
                format!(
                    "unit Main;\ninterface\ntype\n TField = class procedure Run; end;\n TBase = class Receiver: TField; end;\n TConsumer = class(TBase) procedure UseField; end;\nimplementation\nprocedure TField.Run; begin end;\nprocedure TConsumer.UseField;\nbegin {call} end;\nend."
                ),
            )
            .unwrap();
            let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
            assert_eq!(dependencies(&cg, "TConsumer::UseField"), strs(&["calls:TField::Run"]), "{call}");
            cg.close();
        }
    }

    /// 8763586c, pascal-nested-routines: takes a routine a broken parse nests, at the start of its
    /// line, for one of the unit
    #[test]
    fn nested_routines_takes_a_routine_a_broken_parse_nests_for_one_of_the_unit() {
        // The missing `;` after `procedure First` leaves `Second` inside it in the tree.
        let script = r#"uses Lib;

procedure First
begin
end;

function Second : Integer
var
   i : Integer;
begin
   i := 1;
   Result := Helper(i);
end;

type
   TThing = class
      method Run : String;
      method Stop;
   end;

method TThing.Run : String
begin
   Result := '';
end;

method TThing.Stop
const
   c = 2;
begin
end;
"#;
        let lib = "unit Lib;\n\ninterface\n\nfunction Helper(N: Integer): Integer;\n\nimplementation\n\nfunction Helper(N: Integer): Integer; begin Result := N; end;\n\nend.\n";
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Lib.pas"), lib).unwrap();
        fs::write(dir.path().join("Script.pas"), script).unwrap();
        let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
        let functions = cg.get_nodes_by_kind(NodeKind::Function).unwrap();
        let names: Vec<&str> =
            functions.iter().filter(|n| n.file_path == "Script.pas").map(|n| n.qualified_name.as_str()).collect();
        assert!(names.contains(&"Second"), "{names:?}");
        assert!(!names.contains(&"First::Second"), "{names:?}");
        let second = functions.iter().find(|n| n.qualified_name == "Second").unwrap();
        let mut calls: Vec<String> = cg
            .get_outgoing_edges(&second.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .map(|e| {
                let n = cg.get_node(&e.target).unwrap().unwrap();
                let base = n.file_path.rsplit('/').next().unwrap_or(&n.file_path).to_string();
                format!("{base}:{}", n.qualified_name)
            })
            .collect();
        calls.sort();
        calls.dedup();
        assert_eq!(calls, strs(&["Lib.pas:Helper"]));
        cg.close();
    }
}
