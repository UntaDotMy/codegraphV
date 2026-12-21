//! Go wants an implementer's methods identical to the interface's (upstream 608487e2). The
//! parameter and result counts alone let a type with the right number of the wrong types
//! through; the pass now compares what the signature text can settle, each type by its name
//! with the package left off. A true alias, a type parameter and a type that holds a list of its
//! own say nothing.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;
use std::path::Path;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }
}

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    write_files(dir.path(), files);
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

fn implementers(cg: &CodeGraph, iface: &str) -> Vec<String> {
    let node = cg
        .get_nodes_by_kind(NodeKind::Interface)
        .unwrap()
        .into_iter()
        .find(|n| n.name == iface)
        .unwrap_or_else(|| panic!("{iface} not found"));
    let mut names: Vec<String> = cg
        .get_incoming_edges(&node.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Implements)
        .map(|e| cg.get_node(&e.source).unwrap().unwrap().name)
        .collect();
    names.sort();
    names
}

#[test]
fn compares_what_the_signatures_say_of_the_types() {
    let (_dir, cg) = index(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        (
            "httpx/matcher.go",
            "package httpx\n\nimport \"net/http\"\n\ntype RequestMatcher interface {\n\tMatch(*http.Request) bool\n}\n\ntype MatchHost []string\n\nfunc (m MatchHost) Match(r *http.Request) bool { return false }\n\ntype Encode struct{}\n\nfunc (e *Encode) Match(rw *responseWriter) bool { return false }\n\ntype responseWriter struct{}\n",
        ),
        (
            "tlsx/matcher.go",
            "package tlsx\n\nimport \"crypto/tls\"\n\ntype ConnectionMatcher interface {\n\tMatch(*tls.ClientHelloInfo) bool\n}\n\ntype MatchServerName []string\n\nfunc (m MatchServerName) Match(hello *tls.ClientHelloInfo) bool { return false }\n",
        ),
        (
            "core/modules.go",
            "package core\n\ntype Context struct{}\n\ntype Provisioner interface {\n\tProvision(Context) error\n}\n\ntype Own struct{}\n\nfunc (o *Own) Provision(ctx Context) error { return nil }\n",
        ),
        (
            "plugin/plugin.go",
            "package plugin\n\nimport (\n\t\"example.com/app/core\"\n\tmod \"example.com/app/core\"\n)\n\ntype Plugin struct{}\n\nfunc (p *Plugin) Provision(ctx core.Context) error { return nil }\n\ntype Renamed struct{}\n\nfunc (r *Renamed) Provision(ctx mod.Context) error { return nil }\n",
        ),
        (
            "lists/lists.go",
            "package lists\n\ntype Copier interface {\n\tCopy(string, string) (int, error)\n}\n\ntype Grouped struct{}\n\nfunc (g *Grouped) Copy(from, to string) (n int, err error) { return 0, nil }\n\ntype Bytes struct{}\n\nfunc (b *Bytes) Copy(from []byte, to string) (int, error) { return 0, nil }\n",
        ),
        (
            "spelled/spelled.go",
            "package spelled\n\ntype Sink interface {\n\tPut(v any, b []byte)\n}\n\ntype Old struct{}\n\nfunc (o *Old) Put(v interface{}, b []uint8) {}\n",
        ),
        (
            "aliased/aliased.go",
            "package aliased\n\ntype Handle = uint64\n\ntype Store interface {\n\tGet(id uint64) string\n}\n\ntype ByAlias struct{}\n\nfunc (a *ByAlias) Get(id Handle) string { return \"\" }\n\ntype Other uint64\n\ntype ByDefined struct{}\n\nfunc (d *ByDefined) Get(id Other) string { return \"\" }\n",
        ),
        (
            "generic/generic.go",
            "package generic\n\ntype Keyed interface {\n\tKey() string\n\tValue() int\n}\n\ntype Pair[K comparable, V any] struct{}\n\nfunc (p *Pair[K, V]) Key() K   { var k K; return k }\nfunc (p *Pair[K, V]) Value() V { var v V; return v }\n\ntype Tagged[T any] struct{}\n\nfunc (t *Tagged[T]) Key() T       { var k T; return k }\nfunc (t *Tagged[T]) Value() int64 { return 0 }\n\ntype Getter[T any] interface {\n\tGet() T\n}\n\ntype Text struct{}\n\nfunc (t *Text) Get() string { return \"\" }\n",
        ),
        (
            "promoted/promoted.go",
            "package promoted\n\ntype Base[T any] struct{}\n\nfunc (b *Base[T]) Load() T { var v T; return v }\n\ntype Loader interface {\n\tLoad() string\n}\n\ntype Holder struct {\n\tBase[string]\n}\n",
        ),
        (
            "funcs/funcs.go",
            "package funcs\n\nimport \"context\"\n\ntype Runner interface {\n\tRun(fn func(context.Context) error)\n}\n\ntype Job struct{}\n\nfunc (j *Job) Run(fn func(ctx context.Context) error) {}\n",
        ),
        (
            "pb/rpc_grpc.pb.go",
            "package pb\n\nimport (\n\t\"context\"\n\n\t\"google.golang.org/grpc\"\n)\n\ntype RangeRequest struct{}\ntype RangeResponse struct{}\n\ntype KVClient interface {\n\tRange(ctx context.Context, in *RangeRequest, opts ...grpc.CallOption) (*RangeResponse, error)\n}\n",
        ),
        (
            "server/kv.go",
            "package server\n\nimport (\n\t\"context\"\n\n\tpb \"example.com/app/pb\"\n)\n\ntype kvServer struct{}\n\nfunc (s *kvServer) Range(ctx context.Context, r *pb.RangeRequest) (*pb.RangeResponse, error) {\n\treturn nil, nil\n}\n",
        ),
    ]);
    assert_eq!(implementers(&cg, "RequestMatcher"), ["MatchHost"]);
    assert_eq!(implementers(&cg, "ConnectionMatcher"), ["MatchServerName"]);
    assert_eq!(implementers(&cg, "Provisioner"), ["Own", "Plugin", "Renamed"]);
    assert_eq!(implementers(&cg, "Copier"), ["Grouped"]);
    assert_eq!(implementers(&cg, "Sink"), ["Old"]);
    assert_eq!(implementers(&cg, "Store"), ["ByAlias"]);
    assert_eq!(implementers(&cg, "Keyed"), ["Pair"]);
    assert_eq!(implementers(&cg, "Getter"), ["Text"]);
    assert_eq!(implementers(&cg, "Loader"), ["Base", "Holder"]);
    assert_eq!(implementers(&cg, "Runner"), ["Job"]);
    assert_eq!(implementers(&cg, "KVClient"), ["kvServer"]);
}

#[test]
fn distinguishes_named_signature_types_from_different_packages() {
    let (_dir, cg) = index(&[
        ("go.mod", "module example.com/ledger\n\ngo 1.22\n"),
        ("red/ticket.go", "package red\n\ntype Ticket struct { Count int }\n"),
        ("blue/ticket.go", "package blue\n\ntype Ticket struct { Count int }\n"),
        (
            "api/packer.go",
            r#"package api

import fixture "example.com/ledger/red"

type Packer interface {
    Pack(item *fixture.Ticket) *fixture.Ticket
}
"#,
        ),
        (
            "worker/worker.go",
            r#"package worker

import (
    known "example.com/ledger/red"
    other "example.com/ledger/blue"
)

func (Correct) Pack(item *known.Ticket) *known.Ticket { return item }

type WrongParameter struct{}
func (WrongParameter) Pack(item *other.Ticket) *known.Ticket { return nil }

type WrongResult struct{}
func (WrongResult) Pack(item *known.Ticket) *other.Ticket { return nil }

type TicketAlias = known.Ticket
type ViaAlias struct{}
func (ViaAlias) Pack(item *TicketAlias) *TicketAlias { return item }
"#,
        ),
        (
            "worker/same_spelling.go",
            r#"package worker

import fixture "example.com/ledger/blue"

func (SameSpelling) Pack(item *fixture.Ticket) *fixture.Ticket { return item }
"#,
        ),
        (
            "shim/ticket.go",
            r#"package shim

import "example.com/ledger/red"

type Ticket = red.Ticket
"#,
        ),
        (
            "worker/qualified_alias.go",
            r#"package worker

import compat "example.com/ledger/shim"

type ViaQualifiedAlias struct{}
func (ViaQualifiedAlias) Pack(item *compat.Ticket) *compat.Ticket { return item }
"#,
        ),
        (
            "worker/types.go",
            r#"package worker

import (
    fixture "example.com/ledger/red"
    known "example.com/ledger/blue"
)

var _ *fixture.Ticket
var _ *known.Ticket
type Correct struct{}
type SameSpelling struct{}
"#,
        ),
    ]);
    assert_eq!(implementers(&cg, "Packer"), ["Correct", "ViaAlias", "ViaQualifiedAlias"]);
}

#[test]
fn build_variants_are_not_definitive_evidence_of_incompatible_signatures() {
    let (_dir, cg) = index(&[
        ("go.mod", "module example.com/variantledger\n\ngo 1.22\n"),
        (
            "codegraph.json",
            r#"{"exclude":["suffix/ticket_linux.go","tagged/ticket_linux.go","worker/method_linux.go"]}"#,
        ),
        ("red/ticket.go", "package red\n\ntype Ticket struct { Count int }\n"),
        ("other/ticket.go", "package other\n\ntype Ticket struct { Count int }\n"),
        ("suffix/ticket_windows.go", "package suffix\n\ntype Ticket struct { Count int }\n"),
        (
            "suffix/ticket_linux.go",
            r#"package suffix
import "example.com/variantledger/red"
type Ticket = red.Ticket
"#,
        ),
        (
            "tagged/ticket.go",
            r#"//go:build windows

package tagged
type Ticket struct { Count int }
"#,
        ),
        (
            "tagged/ticket_linux.go",
            r#"package tagged
import "example.com/variantledger/red"
type Ticket = red.Ticket
"#,
        ),
        ("twins/ticket_windows.go", "package twins\n\ntype Ticket struct { Count int }\n"),
        (
            "twins/ticket_linux.go",
            r#"package twins
import "example.com/variantledger/red"
type Ticket = red.Ticket
"#,
        ),
        (
            "api/packer.go",
            r#"package api
import "example.com/variantledger/red"
type Packer interface { Pack(*red.Ticket) *red.Ticket }
"#,
        ),
        (
            "worker/variants.go",
            r#"package worker
import (
    "example.com/variantledger/suffix"
    "example.com/variantledger/tagged"
    "example.com/variantledger/twins"
)
type SuffixConstrained struct{}
func (SuffixConstrained) Pack(item *suffix.Ticket) *suffix.Ticket { return item }
type HeaderConstrained struct{}
func (HeaderConstrained) Pack(item *tagged.Ticket) *tagged.Ticket { return item }
type IndexedTwins struct{}
func (IndexedTwins) Pack(item *twins.Ticket) *twins.Ticket { return item }
type MethodConstrained struct{}
"#,
        ),
        (
            "worker/method_windows.go",
            r#"package worker
import "example.com/variantledger/other"
func (MethodConstrained) Pack(item *other.Ticket) *other.Ticket { return item }
"#,
        ),
        (
            "worker/method_linux.go",
            r#"package worker
import "example.com/variantledger/red"
func (MethodConstrained) Pack(item *red.Ticket) *red.Ticket { return item }
"#,
        ),
    ]);
    assert_eq!(
        implementers(&cg, "Packer"),
        ["HeaderConstrained", "IndexedTwins", "MethodConstrained", "SuffixConstrained"]
    );
}

#[test]
fn an_import_path_that_ends_like_the_qualifier_is_not_proof_of_its_package() {
    let (_dir, cg) = index(&[
        ("go.mod", "module example.com/m\n\ngo 1.22\n"),
        ("foo/v1/ticket.go", "package foov1\n\ntype Ticket struct { Count int }\n"),
        ("bar/v1/ticket.go", "package v1\n\ntype Ticket struct { Count int }\n"),
        ("dots/v1/ticket.go", "package dotted\n\ntype Ticket struct { Count int }\n"),
        ("renamed/ticket.go", "package v1\n\ntype Ticket struct { Count int }\n"),
        (
            "api/packer.go",
            r#"package api

import "example.com/m/bar/v1"

type Packer interface { Pack(item *v1.Ticket) *v1.Ticket }
"#,
        ),
        (
            "worker/two_versions.go",
            r#"package worker

import (
    "example.com/m/foo/v1"
    "example.com/m/bar/v1"
)

var _ foov1.Ticket

type Same struct{}
func (Same) Pack(item *v1.Ticket) *v1.Ticket { return item }
"#,
        ),
        (
            "worker/dot.go",
            r#"package worker

import (
    . "example.com/m/dots/v1"
    "example.com/m/bar/v1"
)

var _ Ticket

type BesideDot struct{}
func (BesideDot) Pack(item *v1.Ticket) *v1.Ticket { return item }
"#,
        ),
        (
            "worker/other.go",
            r#"package worker

import other "example.com/m/foo/v1"

type Different struct{}
func (Different) Pack(item *other.Ticket) *other.Ticket { return item }
"#,
        ),
        (
            "worker/clause.go",
            r#"package worker

import "example.com/m/renamed"

type OtherClause struct{}
func (OtherClause) Pack(item *v1.Ticket) *v1.Ticket { return item }
"#,
        ),
    ]);
    assert_eq!(implementers(&cg, "Packer"), ["BesideDot", "Same"]);
}
