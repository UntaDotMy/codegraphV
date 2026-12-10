//! Upstream 73d57959 (their #3313): which of a C# extension method's overloads a call binds to.
//! The `this` parameter is the receiver in `path.NormalizePath('/')`, not an argument, so that call
//! is the overload taking a `char`, not the one taking nothing; an `out` or `ref` written at the
//! call site picks the overload that declares it. jellyfin's seven `NormalizePath` calls with an
//! argument all went to the overload without one. Ported from upstream's
//! `__tests__/csharp-extension-overloads.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::collections::HashMap;
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("src/Library/PathExtensions.cs", r#"using System;
using System.Diagnostics.CodeAnalysis;
using System.IO;

namespace App.Library
{
    public static class PathExtensions
    {
        [return: NotNullIfNotNull(nameof(path))]
        public static string? NormalizePath(this string? path)
        {
            return path.NormalizePath(Path.DirectorySeparatorChar);
        }

        [return: NotNullIfNotNull(nameof(path))]
        public static string? NormalizePath(this string? path, [NotNullWhen(true)] out char separator)
        {
            separator = '/';
            return path.NormalizePath(separator);
        }

        public static string? NormalizePath(this string? path, char newSeparator)
        {
            return path;
        }

        public static string Joined(string path, char separator)
        {
            return NormalizePath(path, separator) + NormalizePath(path, out var used);
        }
    }
}
"#),
    ("src/Library/Rules.cs", r#"namespace App.Library
{
    public class Rules
    {
        public string Check(string path, bool normalize)
        {
            return normalize ? path.NormalizePath('/') : path;
        }

        public string Split(string subPath)
        {
            return subPath.NormalizePath(out var sep) + sep;
        }

        public string Plain(string path) => path.NormalizePath();

        public string Named(string path) => path.NormalizePath(separator: out var s);

        public string Static(string path) => PathExtensions.NormalizePath(path, '/');
    }

    public class Plugin
    {
        public string Path = "";
    }

    public class Manager
    {
        public bool Under(Plugin plugin, string full) => full.StartsWith(plugin.Path.NormalizePath('/'));

        public bool Same(Plugin plugin, string full) => full == plugin.Path.NormalizePath();
    }
}
"#),
    ("src/Library/StreamExtensions.cs", r#"using System.Collections.Generic;
using System.IO;
using System.Text;

namespace App.Library
{
    public static class StreamExtensions
    {
        public static string[] ReadAllLines(this Stream stream) => ReadAllLines(stream, Encoding.UTF8);

        public static string[] ReadAllLines(this Stream stream, Encoding encoding)
        {
            using var reader = new StreamReader(stream, encoding);
            return new List<string>(ReadAllLines(reader)).ToArray();
        }

        public static IEnumerable<string> ReadAllLines(this TextReader reader)
        {
            yield break;
        }
    }
}
"#),
    ("src/Users/UserExtensions.cs", r#"namespace App.Users
{
    public class User
    {
    }

    public static class UserExtensions
    {
        public static void SetPreference(this User user, int kind, string[] values)
        {
        }

        public static void SetPreference<T>(this User user, int kind, T[] values)
        {
        }
    }

    public class Service
    {
        public void Save(User user, string[] views)
        {
            user.SetPreference(1, views);
        }
    }
}
"#),
];

fn index() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The overloads (by declaration line) a caller's calls of `reference` reach, with the line of each
/// call: `(call line, target start line)`, sorted.
fn overloads(cg: &CodeGraph, caller: &str, reference: &str) -> Vec<(u32, u32)> {
    let nodes = cg.get_all_nodes().unwrap();
    let by_id: HashMap<&str, u32> = nodes.iter().map(|n| (n.id.as_str(), n.start_line)).collect();
    let mut out = Vec::new();
    for n in nodes.iter().filter(|n| n.qualified_name == caller) {
        for e in cg.get_outgoing_edges(&n.id).unwrap() {
            if e.kind != EdgeKind::Calls {
                continue;
            }
            let ref_name = e.metadata.as_ref().and_then(|m| m.get("refName")).and_then(|v| v.as_str());
            if ref_name != Some(reference) {
                continue;
            }
            let Some(target_line) = by_id.get(e.target.as_str()) else { continue };
            out.push((e.line.unwrap_or(0), *target_line));
        }
    }
    out.sort();
    out
}

// Declaration lines in PathExtensions.cs: no argument 9, `out char` 15, `char` 22. In
// StreamExtensions.cs: (Stream) 9, (Stream, Encoding) 11, (TextReader) 17.
const PATH: &str = "App.Library::PathExtensions::NormalizePath";

#[test]
fn passes_no_this_argument_one_argument_is_the_overload_taking_one_past_the_receiver() {
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Library::Rules::Check", "path.NormalizePath"), [(7, 22)]);
}

#[test]
fn takes_the_overload_declaring_out_when_the_call_writes_it_named_or_not() {
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Library::Rules::Split", "subPath.NormalizePath"), [(12, 15)]);
    assert_eq!(overloads(&cg, "App.Library::Rules::Named", "path.NormalizePath"), [(17, 15)]);
}

#[test]
fn with_no_argument_is_the_overload_taking_none() {
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Library::Rules::Plain", "path.NormalizePath"), [(15, 9)]);
    assert_eq!(overloads(&cg, "App.Library::Manager::Same", "plugin.Path.NormalizePath"), [(31, 9)]);
}

#[test]
fn decides_the_same_on_a_receiver_guessed_by_its_name() {
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Library::Manager::Under", "plugin.Path.NormalizePath"), [(29, 22)]);
}

#[test]
fn from_inside_one_of_the_overloads_is_another_overload_not_the_caller() {
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, PATH, "path.NormalizePath"), [(12, 22), (19, 22)]);
}

#[test]
fn counts_the_this_parameter_when_called_through_its_class_or_bare_in_it() {
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Library::Rules::Static", "PathExtensions.NormalizePath"), [(19, 22)]);
    assert_eq!(overloads(&cg, "App.Library::PathExtensions::Joined", "NormalizePath"), [(29, 15), (29, 22)]);
}

#[test]
fn links_nothing_when_the_overloads_the_arguments_fit_leave_out_the_one_picked() {
    // `ReadAllLines(reader)` fits the (Stream) and the (TextReader) overloads alike, by count; the
    // method making the call takes two.
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Library::StreamExtensions::ReadAllLines", "ReadAllLines"), [(9, 11)]);
}

#[test]
fn keeps_the_one_picked_when_it_is_among_several_the_arguments_fit() {
    // Both overloads take a kind and an array: nothing at the call site tells them apart.
    let (_d, cg) = index();
    assert_eq!(overloads(&cg, "App.Users::Service::Save", "user.SetPreference"), [(22, 9)]);
}
