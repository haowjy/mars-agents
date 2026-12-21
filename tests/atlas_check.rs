//! Automated drift checks for the HTML Architecture Atlas (`docs/atlas/*.html`).
//!
//! Runs with zero external dependencies on Linux, macOS, and Windows so broken
//! `file:line` anchors, dangling page links, or stale module / state-machine
//! counts fail `cargo test` immediately.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn atlas_html_files(root: &Path) -> Vec<PathBuf> {
    let atlas_dir = root.join("docs/atlas");
    let mut files: Vec<PathBuf> = fs::read_dir(&atlas_dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", atlas_dir.display()))
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension().and_then(|s| s.to_str()) == Some("html")).then_some(path)
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "expected at least one HTML file in {}",
        atlas_dir.display()
    );
    files
}

fn file_line_count(cache: &mut BTreeMap<PathBuf, usize>, root: &Path, rel: &str) -> Option<usize> {
    let path = root.join(rel);
    if let Some(&count) = cache.get(&path) {
        return Some(count);
    }
    let text = fs::read_to_string(&path).ok()?;
    let count = text.lines().count();
    cache.insert(path, count);
    Some(count)
}

/// Extract all `file="path:line"` attributes and `- File: path:line` lines from an Atlas HTML file.
fn extract_file_anchors(content: &str) -> Vec<(usize, String, usize)> {
    let mut anchors = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;

        // Pattern 1: `file="path:line"`
        let mut rest = line;
        while let Some(pos) = rest.find("file=\"") {
            let after = &rest[pos + 6..];
            if let Some(end) = after.find('"') {
                let raw = &after[..end];
                if let Some((path, num)) = parse_path_line(raw) {
                    anchors.push((line_no, path, num));
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }

        // Pattern 2: `- File: path:line`
        let trimmed = line.trim();
        if let Some(after) = trimmed.strip_prefix("- File:") {
            let raw = after.trim().trim_matches('`');
            if let Some((path, num)) = parse_path_line(raw) {
                anchors.push((line_no, path, num));
            }
        }
    }
    anchors
}

fn parse_path_line(raw: &str) -> Option<(String, usize)> {
    let (path, num_str) = raw.rsplit_once(':')?;
    let num: usize = num_str.trim().parse().ok()?;
    let path = path.trim();
    if path.is_empty() || path.contains("://") {
        return None;
    }
    Some((path.to_string(), num))
}

/// Extract all `.html` page links from `parent:`, `- Opens:`, and `opens="..."`.
fn extract_html_links(content: &str) -> Vec<(usize, String)> {
    let mut links = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        if let Some(after) = trimmed.strip_prefix("parent:") {
            let target = after.split('|').next().unwrap_or("").trim();
            if target.ends_with(".html") {
                links.push((line_no, target.to_string()));
            }
        }

        if let Some(after) = trimmed.strip_prefix("- Opens:") {
            let target = after.trim().trim_matches('`');
            if target.ends_with(".html") {
                links.push((line_no, target.to_string()));
            }
        }

        let mut rest = line;
        while let Some(pos) = rest.find("opens=\"") {
            let after = &rest[pos + 7..];
            if let Some(end) = after.find('"') {
                let target = after[..end].trim();
                if target.ends_with(".html") {
                    links.push((line_no, target.to_string()));
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
    links
}

/// Parse `.context/state-machines/index.md` for total machine rows and linked `state-machines.md` docs.
fn parse_state_machine_index(root: &Path) -> (usize, BTreeSet<String>) {
    let index_path = root.join(".context/state-machines/index.md");
    let content = fs::read_to_string(&index_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", index_path.display()));
    let mut count = 0usize;
    let mut docs = BTreeSet::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') {
            continue;
        }
        if trimmed.starts_with("| Machine |") || trimmed.starts_with("|---|") {
            continue;
        }
        // Data row in a domain table: links to `../../<path>/state-machines.md`.
        if let Some(start) = trimmed.find("](../../") {
            let after = &trimmed[start + 8..];
            if let Some(end) = after.find(')') {
                let doc = after[..end].trim();
                if doc.ends_with("state-machines.md") {
                    count += 1;
                    docs.insert(doc.to_string());
                }
            }
        }
    }
    (count, docs)
}

/// Count top-level `pub mod` / `pub(...) mod` / `mod` declarations in `src/lib.rs`.
fn count_lib_top_level_modules(root: &Path) -> usize {
    let lib_path = root.join("src/lib.rs");
    let content = fs::read_to_string(&lib_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", lib_path.display()));
    content
        .lines()
        .map(str::trim)
        .filter(|line| {
            (line.starts_with("pub mod ")
                || line.starts_with("pub(crate) mod ")
                || line.starts_with("mod "))
                && line.ends_with(';')
        })
        .count()
}

/// Extract `- **<N>** <needle>` integer stat from an Atlas HTML page.
fn extract_stat_number(content: &str, needle: &str) -> Option<usize> {
    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.contains(needle) {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- **")
            && let Some((num_str, _)) = rest.split_once("**")
            && let Ok(num) = num_str.trim().parse::<usize>()
        {
            return Some(num);
        }
    }
    None
}

#[test]
fn atlas_file_line_anchors_resolve_within_bounds() {
    let root = repo_root();
    let mut line_counts = BTreeMap::new();
    let mut errors = Vec::new();
    let mut total_checked = 0usize;

    for html_path in atlas_html_files(&root) {
        let content = fs::read_to_string(&html_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", html_path.display()));
        let rel_html = html_path.strip_prefix(&root).unwrap_or(&html_path);

        for (html_line, target_rel, target_line) in extract_file_anchors(&content) {
            total_checked += 1;
            match file_line_count(&mut line_counts, &root, &target_rel) {
                None => errors.push(format!(
                    "{}:{}: missing target file `{}`",
                    rel_html.display(),
                    html_line,
                    target_rel
                )),
                Some(max_lines) if target_line == 0 || target_line > max_lines => {
                    errors.push(format!(
                        "{}:{}: line {} out of range for `{}` (1..={})",
                        rel_html.display(),
                        html_line,
                        target_line,
                        target_rel,
                        max_lines
                    ));
                }
                Some(_) => {}
            }
        }
    }

    assert!(
        total_checked > 0,
        "expected to find file:line anchors in docs/atlas/*.html"
    );
    assert!(
        errors.is_empty(),
        "atlas file:line anchor drift detected:\n{}",
        errors.join("\n")
    );
}

#[test]
fn atlas_html_page_links_exist() {
    let root = repo_root();
    let atlas_dir = root.join("docs/atlas");
    let mut errors = Vec::new();
    let mut total_checked = 0usize;

    for html_path in atlas_html_files(&root) {
        let content = fs::read_to_string(&html_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", html_path.display()));
        let rel_html = html_path.strip_prefix(&root).unwrap_or(&html_path);

        for (html_line, target) in extract_html_links(&content) {
            total_checked += 1;
            if !atlas_dir.join(&target).is_file() {
                errors.push(format!(
                    "{}:{}: missing atlas target `{}`",
                    rel_html.display(),
                    html_line,
                    target
                ));
            }
        }
    }

    assert!(
        total_checked > 0,
        "expected to find parent/opens HTML links in docs/atlas/*.html"
    );
    assert!(
        errors.is_empty(),
        "atlas page link drift detected:\n{}",
        errors.join("\n")
    );
}

#[test]
fn atlas_state_machine_count_and_docs_match_index() {
    let root = repo_root();
    let (expected_count, indexed_docs) = parse_state_machine_index(&root);
    assert!(
        expected_count > 0,
        "failed to parse state machines from .context/state-machines/index.md"
    );

    let index_html = fs::read_to_string(root.join("docs/atlas/index.html"))
        .expect("failed to read docs/atlas/index.html");
    let sm_html = fs::read_to_string(root.join("docs/atlas/state-machines.html"))
        .expect("failed to read docs/atlas/state-machines.html");

    let index_stat = extract_stat_number(&index_html, "Documented state machines")
        .expect("missing state machine stat in docs/atlas/index.html");
    assert_eq!(
        index_stat, expected_count,
        "docs/atlas/index.html states {index_stat} state machines, but .context/state-machines/index.md has {expected_count}"
    );

    let sm_stat = extract_stat_number(&sm_html, "Documented state machines")
        .expect("missing state machine stat in docs/atlas/state-machines.html");
    assert_eq!(
        sm_stat, expected_count,
        "docs/atlas/state-machines.html states {sm_stat} state machines, but .context/state-machines/index.md has {expected_count}"
    );

    let all_atlas_text: String = atlas_html_files(&root)
        .into_iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect::<Vec<_>>()
        .join("\n");

    let missing_docs: Vec<String> = indexed_docs
        .into_iter()
        .filter(|doc| !all_atlas_text.contains(doc))
        .collect();
    assert!(
        missing_docs.is_empty(),
        "state-machines.md docs listed in .context/state-machines/index.md are not referenced in docs/atlas/*.html:\n{}",
        missing_docs.join("\n")
    );
}

#[test]
fn atlas_top_level_module_count_matches_lib_rs() {
    let root = repo_root();
    let expected = count_lib_top_level_modules(&root);
    let index_html = fs::read_to_string(root.join("docs/atlas/index.html"))
        .expect("failed to read docs/atlas/index.html");
    let actual = extract_stat_number(&index_html, "Top-level modules")
        .expect("missing Top-level modules stat in docs/atlas/index.html");
    assert_eq!(
        actual, expected,
        "docs/atlas/index.html states {actual} top-level modules, but src/lib.rs declares {expected}"
    );
}

#[test]
fn atlas_mermaid_blocks_are_not_inside_tabs() {
    let root = repo_root();
    let mut violations = Vec::new();

    for html_path in atlas_html_files(&root) {
        let content = fs::read_to_string(&html_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", html_path.display()));
        let rel_html = html_path.strip_prefix(&root).unwrap_or(&html_path);

        let mut container_stack: Vec<bool> = Vec::new(); // true when container is `::: tabs`
        let mut in_fence = false;

        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = line.trim();

            if in_fence {
                if trimmed == "```" {
                    in_fence = false;
                }
                continue;
            }

            if trimmed.starts_with("```") {
                in_fence = true;
                let lang = trimmed.trim_start_matches('`').trim();
                if lang == "mermaid" && container_stack.iter().any(|&is_tabs| is_tabs) {
                    violations.push(format!(
                        "{}:{}: ```mermaid block inside ::: tabs (Atlas v2 tabs do not render Mermaid SVGs)",
                        rel_html.display(),
                        line_no
                    ));
                }
                continue;
            }

            if trimmed == ":::" {
                container_stack.pop();
            } else if let Some(rest) = trimmed.strip_prefix(":::") {
                let kind = rest.split_whitespace().next().unwrap_or("");
                container_stack.push(kind == "tabs");
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Mermaid blocks inside ::: tabs detected:\n{}",
        violations.join("\n")
    );
}
