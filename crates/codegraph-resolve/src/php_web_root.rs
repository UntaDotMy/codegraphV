//! PHP `$_SERVER['DOCUMENT_ROOT']` web-root inference (upstream #3298).
//! A root is taken only on clear evidence; a missing link beats a wrong one.

use std::collections::{BTreeMap, BTreeSet};

/// Different paths a candidate must place on files before it can win.
pub const MIN_WEB_ROOT_EVIDENCE: usize = 3;
/// How many times any rival candidate's evidence the winner's must be.
pub const WEB_ROOT_LEAD: usize = 2;
/// What a snapshot reads while `codegraph.json` names the web root itself.
pub const CONFIGURED_WEB_ROOT: &str = "webRoot";

/// One include's file and the path it appends to the web root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhpWebRootInclude<'a> {
    pub file_path: &'a str,
    pub written: &'a str,
}

/// The folder a project file is in, `/`-separated; `""` is the project root.
/// @param file project-relative file path.
pub fn folder_of(file: &str) -> String {
    let file = file.replace('\\', "/");
    match file.rfind('/') {
        Some(i) if i > 0 => file[..i].to_string(),
        _ => String::new(),
    }
}

/// `folder` and each folder above it, the project root (`""`) last.
/// @param folder folder to start from.
fn folders_above(folder: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut dir = folder.to_string();
    loop {
        let done = dir.is_empty();
        out.push(dir.clone());
        if done {
            return out;
        }
        dir = folder_of(&dir);
    }
}

/// `written` placed under web root `root`, or `None` when it leaves the project.
/// @param root web root folder; @param written path appended to it.
pub fn under_web_root(root: &str, written: &str) -> Option<String> {
    let joined = if root.is_empty() {
        written.to_string()
    } else {
        format!("{root}/{written}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => match parts.last() {
                Some(&"..") | None => parts.push(".."),
                Some(_) => {
                    parts.pop();
                }
            },
            _ => parts.push(part),
        }
    }
    if parts.first() == Some(&"..") {
        return None;
    }
    Some(if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    })
}

/// Each folder holding such an include mapped to its inferred root, or `None`.
/// @param includes the includes; @param is_file whether a path names a project file.
pub fn infer_php_web_roots(
    includes: &[PhpWebRootInclude<'_>],
    is_file: impl Fn(&str) -> bool,
) -> BTreeMap<String, Option<String>> {
    let mut by_folder: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for include in includes {
        by_folder
            .entry(folder_of(include.file_path))
            .or_default()
            .insert(include.written);
    }
    let mut written_under: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let mut above: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (folder, paths) in &by_folder {
        let candidates = folders_above(folder);
        for candidate in &candidates {
            written_under
                .entry(candidate.clone())
                .or_default()
                .extend(paths.iter().copied());
        }
        above.insert(folder.clone(), candidates);
    }
    let evidence: BTreeMap<String, usize> = written_under
        .iter()
        .map(|(candidate, paths)| {
            let n = paths
                .iter()
                .filter(|p| under_web_root(candidate, p).is_some_and(|t| is_file(&t)))
                .count();
            (candidate.clone(), n)
        })
        .collect();
    above
        .into_iter()
        .map(|(folder, candidates)| {
            let (mut best, mut best_n, mut rival_n) = (None, 0, 0);
            for candidate in candidates {
                let n = evidence.get(&candidate).copied().unwrap_or(0);
                if n > best_n {
                    rival_n = best_n;
                    best = Some(candidate);
                    best_n = n;
                } else if n > rival_n {
                    rival_n = n;
                }
            }
            let clear = best.is_some()
                && best_n >= MIN_WEB_ROOT_EVIDENCE
                && best_n >= WEB_ROOT_LEAD * rival_n;
            (folder, if clear { best } else { None })
        })
        .collect()
}

/// Snapshot of the web roots resolution used, for a later sync to compare.
/// @param configured configured root; @param inferred inferred roots by folder.
pub fn php_web_root_snapshot(
    configured: Option<&str>,
    inferred: &BTreeMap<String, Option<String>>,
) -> String {
    if configured.is_some() {
        return CONFIGURED_WEB_ROOT.to_string();
    }
    serde_json::to_string(inferred).unwrap_or_else(|_| "{}".to_string())
}

/// Whether roots moved for folders both snapshots know, or configuration came/went.
/// @param before earlier snapshot; @param now current snapshot.
pub fn php_web_roots_moved(before: &str, now: &str) -> bool {
    if before == now {
        return false;
    }
    if before == CONFIGURED_WEB_ROOT || now == CONFIGURED_WEB_ROOT {
        return true;
    }
    let (Some(was), Some(is)) = (parse_snapshot(before), parse_snapshot(now)) else {
        return true;
    };
    is.iter()
        .any(|(folder, root)| was.get(folder).is_some_and(|old| old != root))
}

/// The folder-to-root object a snapshot holds, or `None` when it is not one.
/// @param s snapshot text.
fn parse_snapshot(s: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
    serde_json::from_str::<serde_json::Value>(s)
        .ok()
        .and_then(|v| v.as_object().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Infer roots for `includes` against the project `files`.
    /// @param includes file/written pairs; @param files project file paths.
    fn infer(
        includes: &[(&str, &str)],
        files: &[&str],
    ) -> BTreeMap<String, Option<String>> {
        let includes: Vec<_> = includes
            .iter()
            .map(|&(file_path, written)| PhpWebRootInclude { file_path, written })
            .collect();
        infer_php_web_roots(&includes, |p| files.contains(&p))
    }

    /// Expected roots from folder/root pairs.
    /// @param pairs folder and root, `None` for no root.
    fn roots(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        pairs
            .iter()
            .map(|&(folder, root)| (folder.to_string(), root.map(str::to_string)))
            .collect()
    }

    #[test]
    fn counts_different_paths_not_include_sites() {
        let pages: Vec<_> = (0..50)
            .map(|i| (format!("p{i}.php"), "inc/header.php"))
            .collect();
        let includes: Vec<_> = pages.iter().map(|(f, w)| (f.as_str(), *w)).collect();
        assert_eq!(infer(&includes, &["inc/header.php"]), roots(&[("", None)]));
    }

    #[test]
    fn wants_the_winner_at_twice_any_rival_above_the_same_folder() {
        let includes = [
            ("public/index.php", "a.php"),
            ("public/index.php", "b.php"),
            ("public/index.php", "c.php"),
            ("public/index.php", "d.php"),
        ];
        let in_public = ["public/a.php", "public/b.php", "public/c.php", "public/d.php"];
        let mut files = in_public.to_vec();
        files.extend(["a.php", "b.php"]);
        assert_eq!(infer(&includes, &files), roots(&[("public", Some("public"))]));
        files.push("c.php");
        assert_eq!(infer(&includes, &files), roots(&[("public", None)]));
    }

    #[test]
    fn never_counts_a_path_that_leaves_the_project() {
        let includes = [
            ("index.php", "../a.php"),
            ("index.php", "../b.php"),
            ("index.php", "../c.php"),
        ];
        assert_eq!(
            infer(&includes, &["a.php", "b.php", "c.php"]),
            roots(&[("", None)])
        );
        assert_eq!(under_web_root("", "../a.php"), None);
        assert_eq!(under_web_root("public", "../lib/a.php").as_deref(), Some("lib/a.php"));
    }

    #[test]
    fn places_a_climb_out_of_the_web_root_that_stays_in_the_project() {
        let includes = [
            ("public/index.php", "../lib/a.php"),
            ("public/index.php", "../lib/b.php"),
            ("public/index.php", "../lib/c.php"),
        ];
        assert_eq!(
            infer(&includes, &["lib/a.php", "lib/b.php", "lib/c.php"]),
            roots(&[("public", Some("public"))])
        );
    }

    #[test]
    fn answers_for_every_folder_holding_such_an_include() {
        let includes = [
            ("index.php", "a.php"),
            ("index.php", "b.php"),
            ("index.php", "c.php"),
            ("x/y/page.php", "a.php"),
        ];
        assert_eq!(
            infer(&includes, &["a.php", "b.php", "c.php"]),
            roots(&[("", Some("")), ("x/y", Some(""))])
        );
    }

    #[test]
    fn gives_each_site_its_own_root_and_leaves_outside_folders_alone() {
        let includes = [
            ("sites/a/index.php", "lib/f1.php"),
            ("sites/a/index.php", "lib/f2.php"),
            ("sites/a/index.php", "lib/f3.php"),
            ("sites/b/index.php", "lib/f1.php"),
            ("sites/b/index.php", "lib/f2.php"),
            ("sites/b/index.php", "lib/f3.php"),
            ("includes/db.php", "lib/f1.php"),
        ];
        let files = [
            "sites/a/lib/f1.php",
            "sites/a/lib/f2.php",
            "sites/a/lib/f3.php",
            "sites/b/lib/f1.php",
            "sites/b/lib/f2.php",
            "sites/b/lib/f3.php",
            "lib/f1.php",
        ];
        assert_eq!(
            infer(&includes, &files),
            roots(&[
                ("includes", None),
                ("sites/a", Some("sites/a")),
                ("sites/b", Some("sites/b")),
            ])
        );
    }

    /// Snapshot text for folder/root `pairs` with no configured root.
    /// @param pairs folder and root, `None` for no root.
    fn snap(pairs: &[(&str, Option<&str>)]) -> String {
        php_web_root_snapshot(None, &roots(pairs))
    }

    #[test]
    fn snapshot_moves_only_for_known_folders_or_configuration() {
        assert!(php_web_roots_moved(&snap(&[("", None)]), &snap(&[("", Some(""))])));
        assert!(php_web_roots_moved(
            &snap(&[("public", Some("public"))]),
            &snap(&[("public", None)])
        ));
        let configured = php_web_root_snapshot(Some("public"), &BTreeMap::new());
        assert!(php_web_roots_moved(&snap(&[("", Some(""))]), &configured));
        assert!(php_web_roots_moved(&configured, &snap(&[("", Some(""))])));
        assert!(!php_web_roots_moved(
            &snap(&[("", Some(""))]),
            &snap(&[("", Some("")), ("news", Some(""))])
        ));
        assert!(!php_web_roots_moved(
            &snap(&[("", Some("")), ("old", Some(""))]),
            &snap(&[("", Some(""))])
        ));
        assert_eq!(snap(&[("b", Some("")), ("a", Some(""))]), snap(&[("a", Some("")), ("b", Some(""))]));
        assert!(php_web_roots_moved("not json", &snap(&[("", Some(""))])));
    }
}
