//! Python: upstream 195462e8, 4d198948, 6f0fa222, e645e429 and the Python half of 932ed66b.

/// Upstream 195462e8 (`python-local-scope-calls.test.ts`, #3037, #3230, #3231): a bare call of a
/// name the code around it binds is a call of that binding, never of a module-level namesake.
mod local_scope_calls {
    use crate::*;

    #[test]
    fn the_issues_repro_and_the_assignment_parameter_and_loop_forms() {
        let p = index(&[(
            "t.py",
            &lines(&[
                "import re",
                "",
                "",
                "def flat(html):",
                "    return html.strip()",
                "",
                "",
                "def test_one(plain):",
                r#"    flat = lambda h: re.sub(r"\s+", " ", h)"#,
                "    return flat(plain)",
                "",
                "",
                "def test_attr(x, plain):",
                "    flat = x.upper",
                "    return flat(plain)",
                "",
                "",
                "def test_param(flat, plain):",
                "    return flat(plain)",
                "",
                "",
                "def test_loop(fs, plain):",
                "    for flat in fs:",
                "        flat(plain)",
                "",
                "",
                "def control(plain):",
                "    return flat(plain)",
                "",
            ]),
        )]);
        for f in ["test_one", "test_attr", "test_param", "test_loop"] {
            assert_eq!(p.callees(f), Vec::<String>::new(), "{f}");
        }
        assert_eq!(p.callees("control"), strs(&["flat@t.py"]));
    }

    #[test]
    fn keeps_the_modules_def_when_only_the_module_rebinds_the_name_or_a_calls_keyword_does() {
        let p = index(&[(
            "m.py",
            &lines(&[
                "def wrap(f):",
                "    return f",
                "",
                "",
                "def callback(x):",
                "    return x",
                "",
                "",
                "def register(name, handler, callback=None):",
                "    return name",
                "",
                "",
                "def setup(handler):",
                "    return register(\"evt\",",
                "                    handler, callback=callback)",
                "",
                "",
                "def fire():",
                "    return callback(1)",
                "",
                "",
                "def handler(evt):",
                "    return evt",
                "",
                "",
                "handler = wrap(handler)",
                "",
                "",
                "def go():",
                "    return handler(1)",
                "",
            ]),
        )]);
        assert_eq!(p.callees("fire"), strs(&["callback@m.py"]));
        assert_eq!(p.callees("go"), strs(&["handler@m.py"]));
    }

    #[test]
    fn keeps_a_same_file_pytest_fixture_a_test_takes_as_a_parameter_and_a_nested_def() {
        let p = index(&[(
            "test_x.py",
            &lines(&[
                "import pytest",
                "",
                "",
                "@pytest.fixture",
                "def flat():",
                "    return lambda h: h",
                "",
                "",
                "def test_fixture(flat):",
                "    return flat(\"x\")",
                "",
                "",
                "def outer():",
                "    def helper():",
                "        return 1",
                "    return helper()",
                "",
                "",
                "def helper():",
                "    return 2",
                "",
            ]),
        )]);
        assert_eq!(p.callees("test_fixture"), strs(&["flat@test_x.py"]));
        assert_eq!(p.callees("outer"), strs(&["outer::helper@test_x.py"]));
    }

    #[test]
    fn doesnt_hide_the_modules_def_behind_a_class_attribute_of_the_name() {
        let p = index(&[("c.py", "def helper():\n    return 1\n\n\nclass C:\n    helper = 1\n\n    def m(self):\n        return helper()\n")]);
        assert_eq!(p.callees("C::m"), strs(&["helper@c.py"]));
    }

    #[test]
    fn a_comprehensions_variable_or_a_lambdas_parameter_links_no_other_files_symbol_of_that_name() {
        let cases = [
            ("a list comprehension", "def comp(polys):\n    return [p(0) for p in polys]\n"),
            ("a comprehension over lines", "def comp(polys):\n    return [\n        p(0)\n        for p in polys\n    ]\n"),
            ("a generator expression", "def comp(polys):\n    return sum(p(0) for p in polys)\n"),
            ("a dict comprehension", "def comp(polys):\n    return {i: p(0) for i, p in enumerate(polys)}\n"),
            ("a lambda", "def comp(polys):\n    f = lambda p: p(0)\n    return f(polys)\n"),
        ];
        let mut failures = Vec::new();
        for (label, code) in cases {
            let p = index(&[("other/far.py", "p = object()\n\n\ndef p2():\n    return 1\n"), ("t.py", code)]);
            let far: Vec<String> = p.callees("comp").into_iter().filter(|e| e.contains("other/far.py")).collect();
            if !far.is_empty() {
                failures.push(format!("{label}: {far:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn an_enclosing_functions_binding_is_the_nested_functions_too() {
        let p = index(&[
            ("other/far.py", "def evaluate(path):\n    return path\n"),
            (
                "t.py",
                &lines(&[
                    "def closure(make):",
                    "    evaluate = make()",
                    "",
                    "    def inner(path):",
                    "        return evaluate(path)",
                    "    return inner",
                    "",
                    "",
                    "def param_closure(evaluate):",
                    "    def inner(path):",
                    "        return evaluate(path)",
                    "    return inner",
                    "",
                    "",
                    "def two_up(make):",
                    "    evaluate = make()",
                    "",
                    "    def mid():",
                    "        def inner(path):",
                    "            return evaluate(path)",
                    "        return inner",
                    "    return mid",
                    "",
                ]),
            ),
        ]);
        assert_eq!(p.callees("closure::inner"), Vec::<String>::new());
        assert_eq!(p.callees("param_closure::inner"), Vec::<String>::new());
        assert_eq!(p.callees("two_up::mid::inner"), Vec::<String>::new());
    }
}

/// Upstream 4d198948 (`python-declared-import-roots.test.ts`, #3470): the import roots a project
/// declares for pytest (`pythonpath`) and Pyright (`extraPaths`). The cases of upstream's
/// `declaredPythonImportPaths` reader are in `declared_import_paths`, which lands with the fix,
/// since the reader is new API.
mod declared_import_roots {
    use crate::*;
    use codegraph_core::IndexOptions;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    const MODULE: &str = "def check(x):\n    return x\n";

    /// A test file that reaches `module` both ways an import can name it.
    fn tests(service: &str, module: &str) -> String {
        format!(
            "import {module}\nfrom {module} import check\n\n\ndef test_{service}_attr():\n    assert {module}.check(1) == 1\n\n\ndef test_{service}_name():\n    assert check(1) == 1\n"
        )
    }

    /// A folder `name` with `code/mod_<name>.py`, tests that import it, and the config files given.
    fn service(out: &mut Vec<(String, String)>, name: &str, config: &[(&str, &str)]) {
        out.push((format!("{name}/code/mod_{name}.py"), MODULE.to_string()));
        out.push((format!("{name}/tests/test_{name}.py"), tests(name, &format!("mod_{name}"))));
        for (file, content) in config {
            out.push((format!("{name}/{file}"), content.to_string()));
        }
    }

    /// Every way a root is declared, one folder each; then the cases that must make no edge.
    fn declared_files() -> Vec<(String, String)> {
        let mut out = Vec::new();
        service(
            &mut out,
            "p_array",
            &[(
                "pyproject.toml",
                "[project]\nname = \"p-array\"\n\n[tool.pytest.ini_options]\naddopts = \"-q\"\npythonpath = [\n  \"code\",  # where the modules are\n  'extra',\n]\n",
            )],
        );
        service(&mut out, "p_string", &[("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = \"code extra\"\n")]);
        service(&mut out, "p_native", &[("pyproject.toml", "[tool.pytest]\npythonpath = [\"code\"]\n")]);
        // No build config beside these three: the folder is known only by pytest's own file.
        service(&mut out, "ini", &[("pytest.ini", "[pytest]\naddopts = -q\npythonpath = code other\n")]);
        service(&mut out, "dotini", &[(".pytest.ini", "[pytest]\npythonpath=code\n")]);
        service(&mut out, "ptoml", &[("pytest.toml", "[pytest]\npythonpath = [\"code\"]\n")]);
        service(&mut out, "tox", &[("tox.ini", "[tox]\nenvlist = py\n\n[pytest]\npythonpath = code\n")]);
        service(&mut out, "cfg", &[("setup.cfg", "[metadata]\nname = cfg\n\n[tool:pytest]\npythonpath =\n    # the modules\n    code\n    other\n")]);
        service(&mut out, "pyright", &[("pyproject.toml", "[tool.pyright]\nextraPaths = [\"code\"]\n")]);
        service(&mut out, "based", &[("pyproject.toml", "[tool.basedpyright]\nextraPaths = ['code']\n")]);
        service(&mut out, "pjson", &[("pyrightconfig.json", "{\n  // where the modules are\n  \"extraPaths\": [\"code\",],\n}\n")]);
        service(
            &mut out,
            "crlf",
            &[("pyproject.toml", "[project]\r\nname = \"crlf\"\r\n\r\n[tool.pytest.ini_options]\r\npythonpath = [\"code\"]\r\n")],
        );
        // A config in the tests folder, naming a folder beside it.
        out.push(("up/code/mod_up.py".into(), MODULE.into()));
        out.push(("up/tests/unit/test_up.py".into(), tests("up", "mod_up")));
        out.push(("up/tests/pytest.ini".into(), "[pytest]\npythonpath = ../code\n".into()));
        // Roots that name nothing usable, beside one that does.
        service(
            &mut out,
            "harmless",
            &[("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = [\".\", \"missing\", \"../../outside\", \"/abs\", \"~/code\", \"code\"]\n")],
        );
        // No config: nothing says `code/` is on the path.
        service(&mut out, "none", &[]);
        // Pyright's extraPaths of one execution environment are that environment's, not the project's.
        service(
            &mut out,
            "env",
            &[(
                "pyproject.toml",
                "[tool.pyright]\ntypeCheckingMode = \"basic\"\n\n[[tool.pyright.executionEnvironments]]\nroot = \"tests\"\nextraPaths = [\"code\"]\n",
            )],
        );
        // pytest reads pytest.ini and stops, though it sets no pythonpath.
        service(
            &mut out,
            "first_ini",
            &[("pytest.ini", "[pytest]\naddopts = -q\n"), ("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = [\"code\"]\n")],
        );
        // Pyright reads pyrightconfig.json and ignores the table in pyproject.toml.
        service(
            &mut out,
            "first_json",
            &[("pyrightconfig.json", "{ \"extraPaths\": [\"elsewhere\"] }\n"), ("pyproject.toml", "[tool.pyright]\nextraPaths = [\"code\"]\n")],
        );
        // A key of that name in a table of another tool.
        service(&mut out, "other_table", &[("pyproject.toml", "[tool.something]\npythonpath = [\"code\"]\nextraPaths = [\"code\"]\n")]);
        // Two declared roots with a module of one name: neither is taken.
        out.push(("dup/pyproject.toml".into(), "[tool.pytest.ini_options]\npythonpath = [\"one\", \"two\"]\n".into()));
        out.push(("dup/one/mod_dup.py".into(), MODULE.into()));
        out.push(("dup/two/mod_dup.py".into(), MODULE.into()));
        out.push(("dup/two/mod_only.py".into(), MODULE.into()));
        out.push(("dup/tests/test_dup.py".into(), tests("dup", "mod_dup")));
        out.push(("dup/tests/test_only.py".into(), tests("only", "mod_only")));
        // Two services that each declare `lib`, with a module of one name: each keeps its own.
        out.push(("ta/pyproject.toml".into(), "[tool.pytest.ini_options]\npythonpath = [\"lib\"]\n".into()));
        out.push(("ta/lib/mod_twin.py".into(), MODULE.into()));
        out.push(("ta/tests/test_ta.py".into(), tests("ta", "mod_twin")));
        out.push(("tb/pyproject.toml".into(), "[tool.pytest.ini_options]\npythonpath = [\"lib\"]\n".into()));
        out.push(("tb/lib/mod_twin.py".into(), MODULE.into()));
        out.push(("tb/tests/test_tb.py".into(), tests("tb", "mod_twin")));
        // Code no config governs does not get a service's root.
        out.push(("outside/test_outside.py".into(), tests("outside", "mod_p_array")));
        out
    }

    /// The issue's own project: the config at the top of the repo.
    const AT_THE_TOP: &[(&str, &str)] = &[
        ("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = [\"server\", \"tests/support\"]\n[tool.pyright]\nextraPaths = [\"server\"]\n"),
        ("server/helpers.py", MODULE),
        ("server/app.py", "import helpers\n\n\ndef serve():\n    return helpers.check(2)\n"),
        ("tests/test_attr.py", "import helpers\n\n\ndef test_attr():\n    assert helpers.check(1) == 1\n"),
        ("tests/test_name.py", "from helpers import check\n\n\ndef test_name():\n    assert check(1) == 1\n"),
        // The whole project is what a config at the top governs.
        ("tools/deep/run.py", "import helpers\n\n\ndef run():\n    return helpers.check(3)\n"),
        // A root inside the tests is the tests' own: their helpers, not the application's modules.
        ("tests/support/fake.py", MODULE),
        ("tests/unit/test_fake.py", "import fake\n\n\ndef test_fake():\n    assert fake.check(1) == 1\n"),
        ("tools/deep/use_fake.py", "import fake\n\n\ndef use_fake():\n    return fake.check(4)\n"),
    ];

    /// What the first function named `name` calls, as `target@file`.
    fn calls(p: &Project, name: &str) -> Vec<String> {
        let from = p.by_kinds(&[NodeKind::Function]).into_iter().find(|n| n.name == name).unwrap_or_else(|| panic!("{name} indexed"));
        let mut out: Vec<String> =
            p.out(&from.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.target)).map(|n| format!("{}@{}", n.name, n.file_path)).collect();
        out.sort();
        out
    }

    /// Every function's calls, by name, of one indexed project.
    fn all_calls(p: &Project) -> HashMap<String, Vec<String>> {
        p.by_kinds(&[NodeKind::Function]).into_iter().map(|n| (n.name.clone(), calls(p, &n.name))).collect()
    }

    fn declared() -> &'static HashMap<String, Vec<String>> {
        static D: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
        D.get_or_init(|| {
            let files = declared_files();
            let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            all_calls(&index(&refs))
        })
    }

    /// The top project's calls by function name, and the files `tests/test_attr.py` imports.
    fn top() -> &'static (HashMap<String, Vec<String>>, Vec<String>) {
        static T: OnceLock<(HashMap<String, Vec<String>>, Vec<String>)> = OnceLock::new();
        T.get_or_init(|| {
            let p = index(AT_THE_TOP);
            let file = p.in_file("tests/test_attr.py").into_iter().find(|n| n.kind == NodeKind::File).expect("file node");
            let imported: Vec<String> = p.out(&file.id, &[EdgeKind::Imports]).iter().map(|e| p.node_of(&e.target).file_path).collect();
            (all_calls(&p), imported)
        })
    }

    fn top_calls(name: &str) -> Vec<String> {
        top().0.get(name).cloned().unwrap_or_else(|| panic!("{name} indexed"))
    }

    /// Both tests of a service: through `import mod` and through `from mod import check`.
    fn reached(name: &str) -> Vec<Vec<String>> {
        let d = declared();
        [format!("test_{name}_attr"), format!("test_{name}_name")]
            .iter()
            .map(|f| d.get(f).cloned().unwrap_or_else(|| panic!("{f} indexed")))
            .collect()
    }

    fn both(target: &str) -> Vec<Vec<String>> {
        vec![strs(&[target]), strs(&[target])]
    }

    fn neither() -> Vec<Vec<String>> {
        vec![vec![], vec![]]
    }

    #[test]
    fn the_top_config_links_a_test_to_the_module_under_the_declared_root_by_import_and_by_from_import() {
        assert_eq!(top_calls("test_attr"), strs(&["check@server/helpers.py"]));
        assert_eq!(top_calls("test_name"), strs(&["check@server/helpers.py"]));
    }

    #[test]
    fn the_top_config_draws_the_import_itself() {
        assert_eq!(top().1, strs(&["server/helpers.py"]));
    }

    #[test]
    fn the_top_config_answers_code_anywhere_in_the_project_and_the_root_keeps_answering_its_own_files() {
        assert_eq!(top_calls("run"), strs(&["check@server/helpers.py"]));
        assert_eq!(top_calls("serve"), strs(&["check@server/helpers.py"]));
    }

    #[test]
    fn the_top_config_keeps_a_root_declared_inside_tests_to_the_tests() {
        assert_eq!(top_calls("test_fake"), strs(&["check@tests/support/fake.py"]));
        assert_eq!(top_calls("use_fake"), Vec::<String>::new());
    }

    #[test]
    fn where_pytest_reads_pythonpath() {
        let mut failures = Vec::new();
        for (what, name) in [
            ("an array in [tool.pytest.ini_options], over several lines with a comment", "p_array"),
            ("a space-separated string in [tool.pytest.ini_options]", "p_string"),
            ("[tool.pytest]", "p_native"),
            ("pytest.ini", "ini"),
            (".pytest.ini", "dotini"),
            ("pytest.toml", "ptoml"),
            ("[pytest] in tox.ini", "tox"),
            ("[tool:pytest] in setup.cfg, one folder a line", "cfg"),
            ("a pyproject.toml with Windows line endings", "crlf"),
        ] {
            let got = reached(name);
            if got != both(&format!("check@{name}/code/mod_{name}.py")) {
                failures.push(format!("{what}: {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn where_pytest_reads_pythonpath_a_folder_beside_the_config_named_through_dot_dot() {
        assert_eq!(reached("up"), both("check@up/code/mod_up.py"));
    }

    #[test]
    fn where_pyright_reads_extra_paths() {
        let mut failures = Vec::new();
        for (what, name) in [
            ("[tool.pyright]", "pyright"),
            ("[tool.basedpyright]", "based"),
            ("pyrightconfig.json, with a comment and a trailing comma", "pjson"),
        ] {
            let got = reached(name);
            if got != both(&format!("check@{name}/code/mod_{name}.py")) {
                failures.push(format!("{what}: {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn what_makes_no_root() {
        let mut failures = Vec::new();
        for (what, name) in [
            ("a folder no config names", "none"),
            ("the paths of one Pyright execution environment", "env"),
            ("a pyproject.toml table pytest does not read once pytest.ini is there", "first_ini"),
            ("a pyproject.toml table Pyright does not read once pyrightconfig.json is there", "first_json"),
            ("a key of the same name in another tool's table", "other_table"),
        ] {
            let got = reached(name);
            if got != neither() {
                failures.push(format!("{what}: {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn dot_a_missing_folder_a_path_out_of_the_project_an_absolute_one_and_tilde_beside_a_root_that_is_kept() {
        assert_eq!(reached("harmless"), both("check@harmless/code/mod_harmless.py"));
    }

    #[test]
    fn takes_neither_of_two_declared_roots_that_both_hold_the_module() {
        assert_eq!(reached("dup"), neither());
        // A module only one of them holds is that one's.
        assert_eq!(reached("only"), both("check@dup/two/mod_only.py"));
    }

    #[test]
    fn keeps_each_services_root_to_the_service_that_declares_it() {
        assert_eq!(reached("ta"), both("check@ta/lib/mod_twin.py"));
        assert_eq!(reached("tb"), both("check@tb/lib/mod_twin.py"));
    }

    #[test]
    fn does_not_answer_code_outside_the_folder_its_config_is_in() {
        assert_eq!(reached("outside"), neither());
    }

    const SYNC_FILES: &[(&str, &str)] =
        &[("server/helpers.py", MODULE), ("tests/test_attr.py", "import helpers\n\n\ndef test_attr():\n    assert helpers.check(1) == 1\n")];

    #[test]
    fn a_sync_links_the_test_once_a_config_that_declares_the_root_is_added_and_drops_the_link_when_it_goes() {
        let mut p = index(SYNC_FILES);
        assert_eq!(calls(&p, "test_attr"), Vec::<String>::new());
        write(p.root.path(), &[("pytest.ini", "[pytest]\npythonpath = server\n")]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert_eq!(calls(&p, "test_attr"), strs(&["check@server/helpers.py"]));
        std::fs::remove_file(p.root.path().join("pytest.ini")).unwrap();
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert_eq!(calls(&p, "test_attr"), Vec::<String>::new());
    }

    #[test]
    fn a_sync_sees_a_config_added_to_a_subfolder_with_the_next_file_that_changes() {
        let mut p = index(&[
            ("backend/app/helpers.py", MODULE),
            ("backend/app/other.py", "def other():\n    return 1\n"),
            ("backend/tests/test_attr.py", "import helpers\n\n\ndef test_attr():\n    assert helpers.check(1) == 1\n"),
        ]);
        assert_eq!(calls(&p, "test_attr"), Vec::<String>::new());
        // Not the importer and not the module: any file of the project.
        write(p.root.path(), &[("backend/pytest.ini", "[pytest]\npythonpath = app\n"), ("backend/app/other.py", "def other():\n    return 2\n")]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert_eq!(calls(&p, "test_attr"), strs(&["check@backend/app/helpers.py"]));
    }

    #[test]
    fn a_sync_follows_an_edit_that_moves_the_root() {
        let mut files = SYNC_FILES.to_vec();
        files.push(("lib/helpers.py", "def check(x):\n    return -x\n"));
        files.push(("pyrightconfig.json", "{ \"extraPaths\": [\"server\"] }\n"));
        let mut p = index(&files);
        assert_eq!(calls(&p, "test_attr"), strs(&["check@server/helpers.py"]));
        write(p.root.path(), &[("pyrightconfig.json", "{ \"extraPaths\": [\"lib\"] }\n")]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert_eq!(calls(&p, "test_attr"), strs(&["check@lib/helpers.py"]));
    }

    #[test]
    fn a_build_config_with_windows_line_endings_has_its_setuptools_where_read() {
        let p = index(&[
            ("pyproject.toml", "[project]\r\nname = \"x\"\r\n\r\n[tool.setuptools.packages.find]\r\nwhere = [\"lib\"]\r\n"),
            ("lib/nsp/tools.py", "def go():\n    return 1\n"),
            ("tests/test_tools.py", "import nsp.tools\n\n\ndef test_go():\n    nsp.tools.go()\n"),
        ]);
        assert_eq!(calls(&p, "test_go"), strs(&["go@lib/nsp/tools.py"]));
    }
}

/// The methods the first function named `name` calls, as `Class::method`, sorted.
pub fn method_callees(p: &crate::Project, name: &str) -> Vec<String> {
    use codegraph_types::{EdgeKind, NodeKind};
    let from = p.by_kinds(&[NodeKind::Function]).into_iter().find(|n| n.name == name).unwrap_or_else(|| panic!("{name} should be indexed"));
    let mut out: Vec<String> = p
        .out(&from.id, &[EdgeKind::Calls])
        .iter()
        .map(|e| p.node_of(&e.target))
        .filter(|n| n.kind == NodeKind::Method)
        .map(|n| n.qualified_name)
        .collect();
    out.sort();
    out
}

/// Upstream 6f0fa222 (`python-call-result-locals.test.ts`, #3038, #3240): a local bound from a
/// call has the type the callee's `-> T` declares. (Its edit of `sync-removed-competitor.test.ts`
/// rides with the fix, in `sync_removed_competitor.rs`.)
mod call_result_locals {
    use super::method_callees;
    use crate::*;

    const ARM: &str = "class Arm:\n    def stat(self, field: str) -> float:\n        return 1.0\n\n    def casefold(self):\n        return \"\"\n\n    def removeprefix(self, p):\n        return \"\"\n";

    #[test]
    fn the_issues_repro_a_path_result_calls_no_project_stat() {
        let p = index(&[
            ("arm.py", ARM),
            (
                "use.py",
                &lines(&[
                    "from pathlib import Path",
                    "",
                    "",
                    "def make(p: Path) -> Path:",
                    "    return p",
                    "",
                    "",
                    "def size(p: Path) -> int:",
                    "    return p.stat().st_size",
                    "",
                    "",
                    "def size_of_made(q: Path) -> int:",
                    "    made = make(q)",
                    "    return made.stat().st_size",
                    "",
                ]),
            ),
        ]);
        assert_eq!(method_callees(&p, "size"), Vec::<String>::new());
        assert_eq!(method_callees(&p, "size_of_made"), Vec::<String>::new());
    }

    #[test]
    fn nor_does_a_pathlib_path_or_a_str_result_or_a_parameter_annotated_str() {
        let p = index(&[
            ("arm.py", ARM),
            (
                "use.py",
                &lines(&[
                    "import pathlib",
                    "",
                    "",
                    "def make2(p) -> pathlib.Path:",
                    "    return p",
                    "",
                    "",
                    "def name_of(p) -> str:",
                    "    return str(p)",
                    "",
                    "",
                    "def via_qualified(q):",
                    "    made = make2(q)",
                    "    return made.stat().st_size",
                    "",
                    "",
                    "def via_str(q):",
                    "    s = name_of(q)",
                    "    return s.casefold() + s.removeprefix(\"x\")",
                    "",
                    "",
                    "def param_str(s: str):",
                    "    return s.removeprefix(\"x\")",
                    "",
                ]),
            ),
        ]);
        for f in ["via_qualified", "via_str", "param_str"] {
            assert_eq!(method_callees(&p, f), Vec::<String>::new(), "{f}");
        }
    }

    #[test]
    fn a_project_classs_annotation_gives_its_own_method_though_another_class_has_one_of_the_name() {
        let p = index(&[(
            "m.py",
            &lines(&[
                "class Stager:",
                "    def push(self, rows):",
                "        return rows",
                "",
                "class Decoy:",
                "    def push(self, rows):",
                "        return rows",
                "",
                "def make() -> Stager:",
                "    return Stager()",
                "",
                "def via_function():",
                "    s = make()",
                "    s.push([1])",
                "",
            ]),
        )]);
        assert_eq!(method_callees(&p, "via_function"), strs(&["Stager::push"]));
    }

    #[test]
    fn reads_a_value_wrapped_in_parentheses_as_the_expression_inside_not_a_tuple() {
        let p = index(&[(
            "t.py",
            &lines(&[
                "class Timeout:",
                "    def as_dict(self):",
                "        return {}",
                "",
                "",
                "def go(t):",
                "    timeout = (",
                "        Timeout(t)",
                "        if t",
                "        else Timeout(1)",
                "    )",
                "    return timeout.as_dict()",
                "",
            ]),
        )]);
        assert_eq!(method_callees(&p, "go"), strs(&["Timeout::as_dict"]));
    }

    #[test]
    fn leaves_a_local_whose_factory_says_nothing_readable_to_the_strategies_that_guessed_before() {
        let p = index(&[(
            "w.py",
            &lines(&[
                "import lib",
                "",
                "",
                "class Widget:",
                "    def render(self):",
                "        return 1",
                "",
                "",
                "def build():",
                "    return lib.make()",
                "",
                "",
                "def use():",
                "    widget = build()",
                "    return widget.render()",
                "",
            ]),
        )]);
        assert_eq!(method_callees(&p, "use"), strs(&["Widget::render"]));
    }

    const STORE: &str = "class Stager:\n    def add(self, rows):\n        return rows\n\n    def push(self, rows):\n        return rows\n\nclass Decoy:\n    def push(self, rows):\n        return rows\n\nclass Store:\n    def stage(self) -> Stager:\n        return Stager()\n";

    #[test]
    fn the_methods_return_annotation_types_a_local_bound_from_another_locals_method_call() {
        let p = index(&[(
            "m.py",
            &lines(&[
                STORE,
                "def via_method():",
                "    store = Store()",
                "    s = store.stage()",
                "    s.add([2])",
                "",
                "def via_param_method(store: Store):",
                "    s = store.stage()",
                "    s.add([3])",
                "",
                "def pushes(store: Store):",
                "    s = store.stage()",
                "    s.push([4])",
                "",
            ]),
        )]);
        assert_eq!(method_callees(&p, "via_method"), strs(&["Stager::add", "Store::stage"]));
        assert_eq!(method_callees(&p, "via_param_method"), strs(&["Stager::add", "Store::stage"]));
        assert_eq!(method_callees(&p, "pushes"), strs(&["Stager::push", "Store::stage"]));
    }
}

/// Every function's and method's method calls (`Class::method`, sorted), keyed by
/// `file qualifiedName`, of one indexed project. A key indexed twice maps to `None`.
pub fn method_calls_by_file(p: &crate::Project, files: &[&str]) -> std::collections::HashMap<String, Option<Vec<String>>> {
    use codegraph_types::{EdgeKind, NodeKind};
    let mut out: std::collections::HashMap<String, Option<Vec<String>>> = std::collections::HashMap::new();
    for file in files {
        for n in p.in_file(file).into_iter().filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method)) {
            let mut calls: Vec<String> = p
                .out(&n.id, &[EdgeKind::Calls])
                .iter()
                .map(|e| p.node_of(&e.target))
                .filter(|t| t.kind == NodeKind::Method)
                .map(|t| t.qualified_name)
                .collect();
            calls.sort();
            let key = format!("{file} {}", n.qualified_name);
            let twice = out.contains_key(&key);
            out.insert(key, if twice { None } else { Some(calls) });
        }
    }
    out
}

/// Look `file qualified` up in [`method_calls_by_file`]'s map: indexed once, or a panic.
pub fn once(map: &std::collections::HashMap<String, Option<Vec<String>>>, file: &str, qualified: &str) -> Vec<String> {
    match map.get(&format!("{file} {qualified}")) {
        Some(Some(calls)) => calls.clone(),
        _ => panic!("{qualified} should be indexed once in {file}"),
    }
}

/// Upstream e645e429, first of its three files (`python-element-and-decorator-types.test.ts`,
/// #3445): a loop or comprehension variable holds an element of what it runs over, and a name a
/// decorated `def` binds holds what the decorator returned.
mod element_and_decorator_types {
    use super::{method_calls_by_file, once};
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    const FILES: &[(&str, &str)] = &[
        // The issue's three files, as written there.
        (
            "src/models.py",
            r#"class Widget:
    def describe(self):
        return "widget"


class Parameter:
    def describe(self):
        return "param"


def get_params() -> "list[Parameter]":
    return [Parameter()]
"#,
        ),
        (
            "src/use.py",
            r#"from models import Parameter, get_params


def loop_annotated(items: list[Parameter]):
    for widget in items:
        widget.describe()


def loop_returned():
    for widget in get_params():
        widget.describe()


def comprehension():
    return [widget.describe() for widget in get_params()]


def other_name(items: list[Parameter]):
    for p in items:
        p.describe()
"#,
        ),
        (
            "src/cmd.py",
            r#"class Command:
    def invoke(self, ctx):
        return ctx


class CliRunner:
    def invoke(self, cli):
        return cli


def command(f) -> Command:
    return Command()


@command
def cli():
    pass


def run():
    cli.invoke(None)
"#,
        ),
        (
            "src/more.py",
            r#"import functools
import typing as t
from collections.abc import Sequence

from cmd import Command, CliRunner, cli, command
from models import Parameter, Widget, get_params


class Group:
    def get_params(self, ctx) -> list[Parameter]:
        return []

    def to_info(self, ctx):
        return [widget.describe() for widget in self.get_params(ctx)]


def loop_local_call():
    widgets = get_params()
    for widget in widgets:
        widget.describe()


def loop_sequence(widgets: Sequence["Parameter"]):
    for widget in widgets:
        widget.describe()


def loop_iterator(widgets: t.Iterator[Parameter]):
    return [widget.describe() for widget in widgets]


def loop_tuple(widgets: tuple[Parameter, ...]):
    for widget in widgets:
        widget.describe()


def loop_strings(widgets: list[str]):
    for widget in widgets:
        widget.describe()


def loop_dict(widgets: dict[str, Parameter]):
    for widget in widgets:
        widget.describe()


def loop_untyped(widgets):
    for widget in widgets:
        widget.describe()


def loop_union(widgets: list[Parameter | Widget]):
    for widget in widgets:
        widget.describe()


def loop_rebound(widgets: list[Parameter]):
    widgets = load()
    for widget in widgets:
        widget.describe()


def imported_def():
    cli.invoke(None)


def nested_def():
    @command
    def cli():
        pass

    cli.invoke(None)


def factory():
    return lambda f: Command()


@factory()
def made():
    pass


@functools.cache
def cached():
    pass


def widget():
    pass


def defs_nothing_types():
    made.invoke(None)
    cached.invoke(None)
    widget.describe()


def nested_factory():
    @factory()
    def cli():
        pass

    cli.invoke(None)


class Registry:
    def only_here(self):
        pass


def one_method_of_the_name():
    made.only_here()


def param_named_cli(cli):
    cli.invoke(None)


def local_named_cli():
    cli = CliRunner()
    cli.invoke(None)
"#,
        ),
    ];

    fn calls(file: &str, qualified: &str) -> Vec<String> {
        static M: OnceLock<HashMap<String, Option<Vec<String>>>> = OnceLock::new();
        let map = M.get_or_init(|| method_calls_by_file(&index(FILES), &["src/models.py", "src/use.py", "src/cmd.py", "src/more.py"]));
        once(map, file, qualified)
    }

    #[test]
    fn the_issues_repro_a_loop_over_an_annotated_list_over_an_annotated_return_and_a_comprehension_over_one() {
        assert_eq!(calls("src/use.py", "loop_annotated"), strs(&["Parameter::describe"]));
        assert_eq!(calls("src/use.py", "loop_returned"), strs(&["Parameter::describe"]));
        assert_eq!(calls("src/use.py", "comprehension"), strs(&["Parameter::describe"]));
    }

    #[test]
    fn the_issues_repro_a_variable_named_after_no_class_is_typed_the_same_way() {
        assert_eq!(calls("src/use.py", "other_name"), strs(&["Parameter::describe"]));
    }

    #[test]
    fn the_issues_repro_a_decorated_function_is_what_its_decorators_return_names() {
        assert_eq!(calls("src/cmd.py", "run"), strs(&["Command::invoke"]));
    }

    #[test]
    fn an_element_type_from_a_method_of_the_class_around_the_call_and_a_call_assigned_to_a_local() {
        assert_eq!(calls("src/more.py", "Group::to_info"), strs(&["Group::get_params", "Parameter::describe"]));
        assert_eq!(calls("src/more.py", "loop_local_call"), strs(&["Parameter::describe"]));
    }

    #[test]
    fn an_element_type_from_sequence_iterator_and_tuple() {
        assert_eq!(calls("src/more.py", "loop_sequence"), strs(&["Parameter::describe"]));
        assert_eq!(calls("src/more.py", "loop_iterator"), strs(&["Parameter::describe"]));
        assert_eq!(calls("src/more.py", "loop_tuple"), strs(&["Parameter::describe"]));
    }

    #[test]
    fn a_builtin_element_has_no_project_method() {
        assert_eq!(calls("src/more.py", "loop_strings"), Vec::<String>::new());
    }

    #[test]
    fn a_dict_no_annotation_a_union_of_two_classes_and_a_rebound_parameter_are_guessed_for_as_before() {
        for f in ["loop_dict", "loop_untyped", "loop_union", "loop_rebound"] {
            assert_eq!(calls("src/more.py", f), strs(&["Widget::describe"]), "{f}");
        }
    }

    #[test]
    fn a_parameter_or_a_local_named_like_the_decorated_function_is_not_that_function() {
        assert_eq!(calls("src/more.py", "param_named_cli"), strs(&["CliRunner::invoke"]));
        assert_eq!(calls("src/more.py", "local_named_cli"), strs(&["CliRunner::invoke"]));
    }

    #[test]
    fn a_receiver_that_names_a_def_is_typed_by_its_decorator_from_another_module_and_inside_a_function() {
        assert_eq!(calls("src/more.py", "imported_def"), strs(&["Command::invoke"]));
        assert_eq!(calls("src/more.py", "nested_def"), strs(&["Command::invoke"]));
    }

    #[test]
    fn a_receiver_that_names_a_def_is_no_class_named_like_it() {
        assert_eq!(calls("src/more.py", "defs_nothing_types"), Vec::<String>::new());
        assert_eq!(calls("src/more.py", "nested_factory"), Vec::<String>::new());
    }

    #[test]
    fn a_receiver_that_names_a_def_still_takes_the_one_project_method_of_a_name() {
        assert_eq!(calls("src/more.py", "one_method_of_the_name"), strs(&["Registry::only_here"]));
    }
}

/// Every non-import symbol's `calls` and `references` (`kind qualifiedName@file`, sorted), keyed
/// by `file qualifiedName`, of one indexed project. A key indexed twice maps to `None`.
pub fn links_by_file(p: &crate::Project, files: &[&str]) -> std::collections::HashMap<String, Option<Vec<String>>> {
    use codegraph_types::{EdgeKind, NodeKind};
    let mut out: std::collections::HashMap<String, Option<Vec<String>>> = std::collections::HashMap::new();
    for file in files {
        for n in p.in_file(file).into_iter().filter(|n| n.kind != NodeKind::Import) {
            let mut links: Vec<String> = p
                .out(&n.id, &[EdgeKind::Calls, EdgeKind::References])
                .iter()
                .map(|e| {
                    let t = p.node_of(&e.target);
                    format!("{} {}@{}", e.kind, t.qualified_name, t.file_path)
                })
                .collect();
            links.sort();
            let key = format!("{file} {}", n.qualified_name);
            let twice = out.contains_key(&key);
            out.insert(key, if twice { None } else { Some(links) });
        }
    }
    out
}

/// Upstream e645e429, second file (`python-function-value-shadowed-import.test.ts`, #3430): a
/// name read as a value is what is in scope where it is written; a parameter or local of the
/// function around it hides the function the file imports under that name.
mod function_value_shadowed_import {
    use super::{links_by_file, once};
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    const FILES: &[(&str, &str)] = &[
        ("pkg/__init__.py", ""),
        (
            "pkg/termui.py",
            r#"def prompt(text):
    return input(text)


def confirm(text):
    return input(text)


class Style:
    pass
"#,
        ),
        // The issue's file, as written there.
        (
            "pkg/core.py",
            r#"from .termui import prompt


class Option:
    def __init__(self, prompt=False):
        if prompt is True:
            prompt_text = "Value"
        else:
            prompt_text = prompt
        self.prompt = prompt_text

    def prompt_for_value(self):
        assert self.prompt is not None
        return prompt(self.prompt)
"#,
        ),
        (
            "pkg/more.py",
            r#"from .termui import prompt, confirm, Style


def register(value):
    return value


def handed_on():
    return register(prompt)


def assigned():
    prompt = make()
    return register(prompt)


def looped(items):
    for confirm in items:
        register(confirm)


def comprehension(items):
    return [register(confirm) for confirm in items]


def lambda_param():
    return register(lambda confirm: register(confirm))


def with_target(path):
    with open(path) as confirm:
        return register(confirm)


def enclosing(prompt):
    def inner():
        return register(prompt)

    return inner


def declared_global():
    global prompt
    return register(prompt)


def keyword_value():
    return register(value=prompt)


def nested():
    def prompt(text):
        return text

    return register(prompt)


def local_import():
    from .termui import confirm

    return register(confirm)


def class_param(Style):
    return register(Style)


def class_local():
    Style = load_style()
    return register(Style)


def class_value():
    return register(Style)


class Holder:
    handler = prompt

    def method(self, prompt):
        return register(prompt)
"#,
        ),
        ("tests/__init__.py", ""),
        (
            "tests/fixtures.py",
            r#"import pytest


@pytest.fixture
def client():
    return object()


def helper():
    return 1
"#,
        ),
        (
            "tests/test_api.py",
            r#"from .fixtures import client, helper


def use(value):
    return value


def test_get(client):
    return use(client)


def test_helper(helper):
    return use(helper)
"#,
        ),
        // The same shape in JavaScript, which already linked nothing.
        ("js/termui.js", "export function prompt(text) {\n  return text;\n}\n"),
        (
            "js/core.js",
            r#"import { prompt } from './termui.js';

export class Option {
  constructor(prompt = false) {
    let promptText;
    if (prompt === true) {
      promptText = 'Value';
    } else {
      promptText = prompt;
    }
    this.prompt = promptText;
  }

  promptForValue() {
    return prompt(this.prompt);
  }
}
"#,
        ),
    ];

    fn links(file: &str, qualified: &str) -> Vec<String> {
        static M: OnceLock<HashMap<String, Option<Vec<String>>>> = OnceLock::new();
        let map = M.get_or_init(|| {
            links_by_file(&index(FILES), &["pkg/core.py", "pkg/more.py", "tests/test_api.py", "js/core.js"])
        });
        once(map, file, qualified)
    }

    const PROMPT: &str = "prompt@pkg/termui.py";
    const CONFIRM: &str = "confirm@pkg/termui.py";
    const STYLE: &str = "Style@pkg/termui.py";
    const REGISTER: &str = "calls register@pkg/more.py";

    fn register_and(reference: &str) -> Vec<String> {
        vec![REGISTER.to_string(), format!("references {reference}")]
    }

    /// A function handed on as a value also dispatches: the passer gains
    /// a synthesized calls edge beside the references edge.
    fn register_and_calls(reference: &str) -> Vec<String> {
        vec![
            format!("calls {reference}"),
            REGISTER.to_string(),
            format!("references {reference}"),
        ]
    }

    #[test]
    fn the_issues_repro_a_parameter_named_like_an_imported_function_is_not_that_function() {
        assert_eq!(links("pkg/core.py", "Option::__init__"), Vec::<String>::new());
        assert_eq!(links("pkg/core.py", "Option::prompt_for_value"), vec![format!("calls {PROMPT}")]);
    }

    #[test]
    fn an_assignment_a_loop_target_a_comprehension_variable_a_lambda_parameter_and_a_with_target_hide_the_import() {
        for f in ["assigned", "looped", "comprehension", "with_target"] {
            assert_eq!(links("pkg/more.py", f), strs(&[REGISTER]), "{f}");
        }
        assert_eq!(links("pkg/more.py", "lambda_param"), strs(&[REGISTER, REGISTER]));
    }

    #[test]
    fn a_method_parameter_an_enclosing_functions_parameter_and_a_test_parameter_that_is_no_fixture_hide_it_too() {
        assert_eq!(links("pkg/more.py", "Holder::method"), strs(&[REGISTER]));
        assert_eq!(links("pkg/more.py", "enclosing::inner"), strs(&[REGISTER]));
        assert_eq!(links("tests/test_api.py", "test_helper"), strs(&["calls use@tests/test_api.py"]));
    }

    #[test]
    fn a_def_nested_where_the_reference_can_see_it_is_the_value_not_the_import() {
        assert_eq!(links("pkg/more.py", "nested"), strs(&["calls nested::prompt@pkg/more.py", REGISTER, "references nested::prompt@pkg/more.py"]));
    }

    #[test]
    fn a_name_handed_on_a_keyword_argument_value_and_a_class_attribute_are_still_the_import() {
        assert_eq!(links("pkg/more.py", "handed_on"), register_and_calls(PROMPT));
        assert_eq!(links("pkg/more.py", "keyword_value"), register_and_calls(PROMPT));
        assert_eq!(links("pkg/more.py", "Holder"), vec![format!("references {PROMPT}")]);
    }

    #[test]
    fn a_name_the_function_declares_global_and_one_it_imports_itself_are_still_the_import() {
        assert_eq!(links("pkg/more.py", "declared_global"), register_and_calls(PROMPT));
        assert_eq!(links("pkg/more.py", "local_import"), register_and_calls(CONFIRM));
    }

    #[test]
    fn an_imported_class_used_as_a_value_under_a_local_or_a_parameter_of_its_name_too() {
        for f in ["class_value", "class_local", "class_param"] {
            assert_eq!(links("pkg/more.py", f), register_and(STYLE), "{f}");
        }
    }

    #[test]
    fn a_pytest_fixture_a_test_module_imports_is_still_what_its_parameter_receives() {
        assert_eq!(links("tests/test_api.py", "test_get"), strs(&["calls client@tests/fixtures.py", "calls use@tests/test_api.py", "references client@tests/fixtures.py"]));
    }

    #[test]
    fn the_same_shape_in_javascript_links_the_call_and_nothing_for_the_parameter() {
        assert_eq!(links("js/core.js", "Option::constructor"), Vec::<String>::new());
        assert_eq!(links("js/core.js", "Option::promptForValue"), strs(&["calls prompt@js/termui.js"]));
    }
}

/// Upstream e645e429, third file (`python-loop-with-target-types.test.ts`, #3446): a loop or
/// `with` target holds one value of what it is bound from; a standard-library object has no
/// project method.
mod loop_with_target_types {
    use super::{method_calls_by_file, once};
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    const FILES: &[(&str, &str)] = &[
        // The issue's two files, as written there.
        ("src/formatting.py", "class HelpFormatter:\n    def getvalue(self):\n        return \"\"\n\n\nclass Capture:\n    def start(self):\n        pass\n"),
        (
            "src/use.py",
            r#"import io
import threading
from contextlib import contextmanager


@contextmanager
def isolation():
    yield io.BytesIO(), io.BytesIO()


def with_tuple():
    with isolation() as (out, err):
        return err.getvalue()


def loop_threads():
    threads = [threading.Thread(target=print) for _ in range(3)]
    for t in threads:
        t.start()


def direct():
    buf = io.BytesIO()
    buf.getvalue()
    t = threading.Thread(target=print)
    t.start()
"#,
        ),
        (
            "src/runner.py",
            r#"import contextlib
import io
import typing as t


class Runner:
    @contextlib.contextmanager
    def isolation(self) -> t.Iterator[tuple[io.BytesIO, io.BytesIO, io.BytesIO]]:
        yield make_streams()

    @contextlib.contextmanager
    def unannotated(self):
        out = io.BytesIO()
        err = io.BytesIO()
        yield (out, err)

    def run(self):
        with self.unannotated() as (out, err):
            return err.getvalue()
"#,
        ),
        (
            "src/more.py",
            r#"import io
import threading
from contextlib import contextmanager
from typing import Iterator

from formatting import Capture, HelpFormatter
from runner import Runner


@contextmanager
def paired():
    yield Capture(), HelpFormatter()


def with_project_tuple():
    with paired() as (cap, fmt):
        cap.start()
        return fmt.getvalue()


@contextmanager
def capturing():
    cap = Capture()
    yield cap


def with_project_single():
    with capturing() as c:
        c.start()


@contextmanager
def buffered():
    yield io.BytesIO()


def with_stdlib_single():
    with buffered() as b:
        return b.getvalue()


@contextmanager
def annotated() -> Iterator[tuple[io.BytesIO, Capture]]:
    yield make_pair()


def with_annotated():
    with annotated() as (buf, cap):
        buf.getvalue()
        cap.start()


def with_two_items():
    with buffered() as b, capturing() as c:
        b.getvalue()
        c.start()


def with_method_of_local():
    runner = Runner()
    with runner.isolation() as (_, err, _):
        return err.getvalue()


def loop_written_out():
    for t in [threading.Thread(target=print), threading.Thread(target=print)]:
        t.start()


def loop_project():
    caps = [Capture() for _ in range(3)]
    for c in caps:
        c.start()


def comprehension_over_threads():
    threads = [threading.Thread(target=print) for _ in range(3)]
    return [t.start() for t in threads]
"#,
        ),
        // Nothing here says what the target holds: the name strategies decide, as before.
        (
            "src/unknown.py",
            r#"import threading
from contextlib import contextmanager

from formatting import Capture


def with_unknown_manager(make):
    with make() as (a, b):
        return b.getvalue()


def with_class_manager():
    with Capture() as (a, b):
        return b.getvalue()


@contextmanager
def yields_a_call():
    yield make_streams()


def with_unread_yield():
    with yields_a_call() as (a, b):
        return b.getvalue()


def loop_unknown_iterable(make):
    for t in make():
        t.start()


def loop_appended(extra):
    threads = [threading.Thread(target=print) for _ in range(3)]
    threads.append(extra)
    for t in threads:
        t.start()


def loop_rebound(flag):
    threads = [threading.Thread(target=print) for _ in range(3)]
    if flag:
        threads = load()
    for t in threads:
        t.start()


def loop_pairs():
    threads = [threading.Thread(target=print) for _ in range(3)]
    for i, t in enumerate(threads):
        t.start()
"#,
        ),
    ];

    fn calls(file: &str, qualified: &str) -> Vec<String> {
        static M: OnceLock<HashMap<String, Option<Vec<String>>>> = OnceLock::new();
        let map = M.get_or_init(|| method_calls_by_file(&index(FILES), &["src/use.py", "src/runner.py", "src/more.py", "src/unknown.py"]));
        once(map, file, qualified)
    }

    fn none() -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn the_issues_repro_a_with_tuple_target_and_a_loop_over_a_list_of_threads() {
        assert_eq!(calls("src/use.py", "with_tuple"), none());
        assert_eq!(calls("src/use.py", "loop_threads"), none());
    }

    #[test]
    fn the_plain_assignments_beside_them_still_link_nothing() {
        assert_eq!(calls("src/use.py", "direct"), none());
    }

    #[test]
    fn a_single_as_target_a_list_written_out_in_the_loop_and_a_comprehension_over_the_list() {
        for f in ["with_stdlib_single", "loop_written_out", "comprehension_over_threads"] {
            assert_eq!(calls("src/more.py", f), none(), "{f}");
        }
    }

    #[test]
    fn a_context_managers_iterator_of_tuple_on_a_method_of_a_locals_class() {
        assert_eq!(calls("src/more.py", "with_method_of_local"), strs(&["Runner::isolation"]));
    }

    #[test]
    fn a_generator_method_read_through_self_yielding_its_own_locals() {
        assert_eq!(calls("src/runner.py", "Runner::run"), strs(&["Runner::unannotated"]));
    }

    #[test]
    fn each_place_of_a_yielded_tuple_and_a_local_the_generator_yields() {
        assert_eq!(calls("src/more.py", "with_project_tuple"), strs(&["Capture::start", "HelpFormatter::getvalue"]));
        assert_eq!(calls("src/more.py", "with_project_single"), strs(&["Capture::start"]));
    }

    #[test]
    fn each_place_of_an_annotated_tuple_and_each_item_of_one_with() {
        assert_eq!(calls("src/more.py", "with_annotated"), strs(&["Capture::start"]));
        assert_eq!(calls("src/more.py", "with_two_items"), strs(&["Capture::start"]));
    }

    #[test]
    fn the_elements_of_a_comprehension() {
        assert_eq!(calls("src/more.py", "loop_project"), strs(&["Capture::start"]));
    }

    #[test]
    fn a_manager_that_is_a_parameter_a_class_or_a_generator_yielding_a_call_is_decided_as_before() {
        for f in ["with_unknown_manager", "with_class_manager", "with_unread_yield"] {
            assert_eq!(calls("src/unknown.py", f), strs(&["HelpFormatter::getvalue"]), "{f}");
        }
    }

    #[test]
    fn an_iterable_that_is_a_call_a_list_the_def_adds_to_or_rebinds_and_a_tuple_target_are_decided_as_before() {
        for f in ["loop_unknown_iterable", "loop_appended", "loop_rebound", "loop_pairs"] {
            assert_eq!(calls("src/unknown.py", f), strs(&["Capture::start"]), "{f}");
        }
    }
}

/// Upstream 932ed66b (`member-value-module-function.test.ts`): a member value through a receiver
/// nothing types (`option.prompt` handed on) is not the project's one function of that name; the
/// guess stands only when the receiver's last link is the function's module. Python and Go.
mod member_value_module_function {
    use crate::*;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    const PYTHON: &[(&str, &str)] = &[
        ("pkg/__init__.py", "def version():\n    return \"1\"\n"),
        (
            "pkg/termui.py",
            "def prompt(text):\n    return input(text)\n\n\ndef confirm(text):\n    return prompt(text) == \"y\"\n\n\ndef outer():\n    def inner():\n        return 1\n    return inner\n",
        ),
        (
            "pkg/core.py",
            r#"from .termui import prompt
from . import termui


class Option:
    def __init__(self, text):
        self.prompt = text
        self.confirm = False


def ask(option):
    return prompt(option.prompt)


def keep(option):
    other = option.prompt
    return other


def keyword(option, run):
    return run(label=option.prompt, sure=option.confirm)


def returned(option):
    return option.confirm


def listed(options, run):
    return [run(o.prompt) for o in options]


def in_dict(option):
    return {"label": option.prompt}


def through_import(run):
    return run(termui.prompt)
"#,
        ),
        // No import here: the receivers are parameters and fields.
        (
            "pkg/late.py",
            r#"def module_parameter(termui, run):
    return run(termui.prompt)


def package_parameter(pkg, run):
    return run(pkg.version)


def nested_function(termui, run):
    return run(termui.inner)


class Form:
    def __init__(self, option, termui):
        self.option = option
        self.termui = termui

    def field(self, run):
        return run(self.option.prompt)

    def module_field(self, run):
        return run(self.termui.confirm)
"#,
        ),
        // The method rule beside it, unchanged: a lone method stands when the receiver is named
        // after its owner.
        (
            "pkg/store.py",
            "class Store:\n    def fetch(self, ids):\n        return ids\n\n\ndef owner_named(store, run):\n    return run(store.fetch)\n\n\ndef otherwise_named(row, run):\n    return run(row.fetch)\n",
        ),
    ];

    const GO: &[(&str, &str)] = &[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("termui/termui.go", "package termui\n\nfunc Prompt(text string) string { return text }\n"),
        // The folder is not the package's name.
        ("ui-kit/kit.go", "package kit\n\nfunc Render(text string) string { return text }\n"),
        (
            "core/core.go",
            "package core\n\nimport (\n\t\"example.com/app/termui\"\n\t\"example.com/app/ui-kit\"\n\t\"example.com/vendor/opts\"\n)\n\nfunc run(f any) any { return f }\n\nvar global = opts.Load()\n\nvar page = opts.Page()\n\nfunc fromGlobal() any {\n\treturn run(global.Prompt)\n}\n\nfunc fromPage() any {\n\treturn run(page.Render)\n}\n\nfunc throughPackage() any {\n\treturn run(termui.Prompt)\n}\n\nfunc throughPackageClause() any {\n\treturn run(kit.Render)\n}\n",
        ),
    ];

    /// Per function or method name (the first indexed of it): what it refers to as a value,
    /// "target as written", sorted; and the functions it calls.
    type Links = HashMap<String, (Vec<String>, Vec<String>)>;

    fn read(p: &Project) -> Links {
        let mut out = Links::new();
        for n in p.by_kinds(&[NodeKind::Function, NodeKind::Method]) {
            if out.contains_key(&n.name) {
                continue;
            }
            let mut values: Vec<String> = p
                .out(&n.id, &[EdgeKind::References])
                .iter()
                .map(|e| {
                    let written = e.metadata.as_ref().and_then(|m| m.get("refName")).and_then(|v| v.as_str()).unwrap_or("");
                    format!("{} as {written}", p.node_of(&e.target).qualified_name)
                })
                .collect();
            values.sort();
            let mut calls: Vec<String> = p.out(&n.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.target).qualified_name).collect();
            calls.sort();
            out.insert(n.name.clone(), (values, calls));
        }
        out
    }

    fn python() -> &'static Links {
        static P: OnceLock<Links> = OnceLock::new();
        P.get_or_init(|| read(&index(PYTHON)))
    }

    fn go() -> &'static Links {
        static G: OnceLock<Links> = OnceLock::new();
        G.get_or_init(|| read(&index(GO)))
    }

    fn values(links: &Links, name: &str) -> Vec<String> {
        links.get(name).unwrap_or_else(|| panic!("{name} indexed")).0.clone()
    }

    fn none() -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn python_does_not_take_an_attribute_handed_to_a_call_for_the_function_of_its_name() {
        assert_eq!(values(python(), "ask"), none());
        // The call beside it is the function's.
        assert_eq!(python().get("ask").unwrap().1, strs(&["prompt"]));
    }

    #[test]
    fn python_nor_one_assigned_passed_by_keyword_returned_or_placed_in_a_list_or_a_dict() {
        for f in ["keep", "keyword", "returned", "listed", "in_dict"] {
            assert_eq!(values(python(), f), none(), "{f}");
        }
    }

    #[test]
    fn python_nor_one_read_through_a_field_of_self() {
        assert_eq!(values(python(), "field"), none());
    }

    #[test]
    fn python_still_links_a_function_through_the_module_the_file_imports() {
        assert_eq!(values(python(), "through_import"), strs(&["prompt as termui.prompt"]));
    }

    #[test]
    fn python_still_links_a_lone_function_through_a_receiver_named_as_its_module() {
        assert_eq!(values(python(), "module_parameter"), strs(&["prompt as termui.prompt"]));
        assert_eq!(values(python(), "module_field"), strs(&["confirm as self.termui.confirm"]));
    }

    #[test]
    fn python_names_a_packages_init_py_by_its_folder() {
        assert_eq!(values(python(), "package_parameter"), strs(&["version as pkg.version"]));
    }

    #[test]
    fn python_does_not_reach_a_function_declared_inside_another_through_its_module() {
        assert_eq!(values(python(), "nested_function"), none());
    }

    #[test]
    fn python_leaves_a_lone_method_to_the_receiver_named_after_its_owner() {
        assert_eq!(values(python(), "owner_named"), strs(&["Store::fetch as store.fetch"]));
        assert_eq!(values(python(), "otherwise_named"), none());
    }

    #[test]
    fn go_does_not_take_a_field_of_a_value_nothing_types_for_the_function_of_its_name() {
        assert_eq!(values(go(), "fromGlobal"), none());
        assert_eq!(values(go(), "fromPage"), none());
    }

    #[test]
    fn go_still_links_a_function_through_the_package_the_file_imports() {
        assert_eq!(values(go(), "throughPackage"), strs(&["Prompt as termui.Prompt"]));
    }

    #[test]
    fn go_still_links_a_lone_function_through_its_packages_name_where_the_folder_has_another() {
        assert_eq!(values(go(), "throughPackageClause"), strs(&["Render as kit.Render"]));
    }
}
