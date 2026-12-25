//! Pure `.gitignore` matcher shared by Mars and `@meridian-flow/mars-schema` (WASM).
//!
//! Evaluates every covering `.gitignore` file with git's precedence rules:
//! - Deeper `.gitignore` files override shallower ones.
//! - Within one `.gitignore`, later lines override earlier ones.
//! - Patterns without a `/` (other than a trailing `/`) match at any depth below the file's
//!   directory; patterns with a leading or middle `/` are anchored to that directory.
//! - A trailing `/` matches directories only.
//! - A leading `!` negates a previous match, except files inside an ignored parent directory
//!   cannot be re-included unless that parent directory itself is re-included.
//! - There is no built-in default ignore list.

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};

/// One `.gitignore` file in a repository or package tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoreFile {
    /// Repository-relative POSIX directory holding this `.gitignore` (`""` for the root).
    pub dir: String,
    /// Raw text of the `.gitignore` file.
    pub content: String,
}

#[derive(Debug, Clone)]
struct CompiledLayer {
    dir: String,
    matcher: Gitignore,
}

/// Compiled `.gitignore` layers covering a tree.
#[derive(Debug, Clone, Default)]
pub struct IgnoreRules {
    /// Layers sorted from deepest `dir` to shallowest `dir` so the first match wins at each
    /// path prefix. Equal `dir` entries keep later inputs ahead of earlier ones.
    layers: Vec<CompiledLayer>,
}

impl IgnoreRules {
    /// Compile `.gitignore` files into a matcher. Invalid individual lines are skipped, matching
    /// git's behavior.
    pub fn compile(files: &[IgnoreFile]) -> Self {
        let mut indexed: Vec<(usize, String, Gitignore)> = files
            .iter()
            .enumerate()
            .filter_map(|(order, file)| {
                let dir = normalize_rel(&file.dir);
                let mut builder = GitignoreBuilder::new("");
                let content = file
                    .content
                    .strip_prefix('\u{feff}')
                    .unwrap_or(&file.content);
                for line in content.lines() {
                    // Git treats `{` and `}` literally whereas `globset` expands brace groups.
                    let escaped = escape_gitignore_braces(line);
                    // Match git: skip malformed lines instead of discarding the whole file.
                    let _ = builder.add_line(None, &escaped);
                }
                let matcher = builder.build().ok()?;
                if matcher.is_empty() {
                    return None;
                }
                Some((order, dir, matcher))
            })
            .collect();

        // Deepest directory first (more path components, then longer path), and for identical
        // directories later inputs first so caller-appended layers override earlier ones.
        indexed.sort_by(|(ord_a, dir_a, _), (ord_b, dir_b, _)| {
            depth(dir_b)
                .cmp(&depth(dir_a))
                .then_with(|| dir_b.len().cmp(&dir_a.len()))
                .then_with(|| ord_b.cmp(ord_a))
        });

        let layers = indexed
            .into_iter()
            .map(|(_, dir, matcher)| CompiledLayer { dir, matcher })
            .collect();

        Self { layers }
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Whether `path` (repository-relative POSIX path) is ignored.
    ///
    /// Walks every parent directory prefix top-down before checking `path` itself: if any parent
    /// directory is ignored, `path` is ignored regardless of negations below it.
    ///
    /// When `scope_root` is `Some(root)`, prefixes at or above `root` are not checked for
    /// exclusion. This lets a package or personal item whose own directory is gitignored in an
    /// enclosing repo (such as `.mars-src/skills/personal/`) still evaluate rules from ancestor
    /// `.gitignore` files for entries *inside* the item.
    pub fn is_ignored(&self, path: &str, is_dir: bool, scope_root: Option<&str>) -> bool {
        if self.layers.is_empty() {
            return false;
        }
        let path = normalize_rel(path);
        if path.is_empty() {
            return false;
        }
        let scope = scope_root.map(normalize_rel).filter(|s| !s.is_empty());

        // Check each strict parent directory prefix top-down first.
        for (idx, byte) in path.bytes().enumerate() {
            if byte == b'/' {
                let prefix = &path[..idx];
                if within_skipped_scope(prefix, scope.as_deref()) {
                    continue;
                }
                if self.match_single(prefix, true) {
                    return true;
                }
            }
        }

        if within_skipped_scope(&path, scope.as_deref()) {
            return false;
        }
        self.match_single(&path, is_dir)
    }

    /// Evaluate all covering layers (deepest first) for one exact path without walking parents.
    fn match_single(&self, path: &str, is_dir: bool) -> bool {
        for layer in &self.layers {
            let Some(rel) = relative_to_dir(path, &layer.dir) else {
                continue;
            };
            match layer.matcher.matched(rel, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        false
    }
}

/// Evaluate a batch of paths against `.gitignore` files.
///
/// A path with a trailing `/` is checked as a directory; all other paths are checked as files
/// (with all of their parent prefixes checked as directories). Returns a parallel boolean vector
/// where `true` means ignored.
pub fn match_ignored(
    ignore_files: &[IgnoreFile],
    paths: &[String],
    scope_root: Option<&str>,
) -> Vec<bool> {
    let rules = IgnoreRules::compile(ignore_files);
    paths
        .iter()
        .map(|raw| {
            let is_dir = raw.ends_with('/');
            rules.is_ignored(raw, is_dir, scope_root)
        })
        .collect()
}

/// Normalize a POSIX relative path: strip leading `./` or `/`, strip trailing `/`, collapse `//`.
pub fn normalize_rel(path: &str) -> String {
    let trimmed = path.trim_matches('/');
    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        parts.push(part);
    }
    parts.join("/")
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.bytes().filter(|&b| b == b'/').count() + 1
    }
}

fn relative_to_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(dir)?.strip_prefix('/')
    }
}

/// Escape unescaped `{` and `}` outside `[...]` character classes so `globset` matches git's
/// literal treatment of braces in `.gitignore` patterns.
fn escape_gitignore_braces(line: &str) -> String {
    if !line.contains('{') && !line.contains('}') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len() + 4);
    let mut escaped = false;
    let mut in_class = false;
    for ch in line.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            continue;
        }
        if in_class {
            if ch == ']' {
                in_class = false;
            }
            out.push(ch);
            continue;
        }
        match ch {
            '[' => {
                in_class = true;
                out.push(ch);
            }
            '{' | '}' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Whether `prefix` is at or above `scope` (so `scope_root` skips checking it).
fn within_skipped_scope(prefix: &str, scope: Option<&str>) -> bool {
    let Some(scope) = scope else {
        return false;
    };
    prefix == scope
        || scope
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &str, content: &str) -> IgnoreFile {
        IgnoreFile {
            dir: dir.to_owned(),
            content: content.to_owned(),
        }
    }

    #[test]
    fn empty_rules_ignore_nothing() {
        let rules = IgnoreRules::compile(&[]);
        assert!(!rules.is_ignored("node_modules/a.js", false, None));
        assert!(!rules.is_ignored("__pycache__/a.pyc", false, None));
        assert!(!rules.is_ignored("dist/run.js", false, None));
    }

    #[test]
    fn basic_and_directory_only_patterns() {
        let rules = IgnoreRules::compile(&[file("", "__pycache__/\n*.pyc\n/root-only.txt\n")]);
        assert!(rules.is_ignored("scripts/__pycache__", true, None));
        assert!(rules.is_ignored("scripts/__pycache__/mod.pyc", false, None));
        assert!(rules.is_ignored("scripts/__pycache__/other.txt", false, None));
        assert!(!rules.is_ignored("__pycache__", false, None));
        assert!(rules.is_ignored("a/b/foo.pyc", false, None));
        assert!(rules.is_ignored("root-only.txt", false, None));
        assert!(!rules.is_ignored("sub/root-only.txt", false, None));
    }

    #[test]
    fn negations_and_parent_directory_lockout() {
        // Negation of a file inside a non-ignored directory works.
        let rules = IgnoreRules::compile(&[file("", "*.log\n!important.log\n")]);
        assert!(rules.is_ignored("a/debug.log", false, None));
        assert!(!rules.is_ignored("a/important.log", false, None));

        // Negation of a file inside an ignored directory does NOT re-include it.
        let rules = IgnoreRules::compile(&[file("", "build/\n!build/keep.js\n")]);
        assert!(rules.is_ignored("build", true, None));
        assert!(rules.is_ignored("build/keep.js", false, None));

        // Re-including the directory allows re-including files inside it.
        let rules = IgnoreRules::compile(&[file("", "build/*\n!build/keep.js\n")]);
        assert!(rules.is_ignored("build/drop.js", false, None));
        assert!(!rules.is_ignored("build/keep.js", false, None));
    }

    #[test]
    fn nested_gitignore_overrides_parent_and_scopes_to_subdir() {
        let rules = IgnoreRules::compile(&[
            file("", "*.tmp\nbuild/\n"),
            file("skills/a", "!keep.tmp\n!build/\nlocal.dat\n"),
        ]);
        assert!(rules.is_ignored("skills/a/drop.tmp", false, None));
        assert!(!rules.is_ignored("skills/a/keep.tmp", false, None));
        assert!(!rules.is_ignored("skills/a/build/out.js", false, None));
        assert!(rules.is_ignored("skills/a/local.dat", false, None));
        // Sibling skill is unaffected by skills/a/.gitignore.
        assert!(rules.is_ignored("skills/b/keep.tmp", false, None));
        assert!(rules.is_ignored("skills/b/build/out.js", false, None));
        assert!(!rules.is_ignored("skills/b/local.dat", false, None));
    }

    #[test]
    fn scope_root_skips_rules_matching_item_root_itself() {
        let rules = IgnoreRules::compile(&[file("", ".mars-src/skills/personal/\n__pycache__/\n")]);
        let scope = Some(".mars-src/skills/personal");
        assert!(!rules.is_ignored(".mars-src/skills/personal/SKILL.md", false, scope));
        assert!(!rules.is_ignored(".mars-src/skills/personal/ref.md", false, scope));
        assert!(rules.is_ignored(
            ".mars-src/skills/personal/scripts/__pycache__/a.pyc",
            false,
            scope,
        ));
    }

    #[test]
    fn bom_crlf_comments_and_escaped_prefixes() {
        let rules = IgnoreRules::compile(&[file(
            "",
            "\u{feff}# comment\r\n\\#hash.txt\r\n\\!bang.txt\r\ntrail\\ \r\n",
        )]);
        assert!(!rules.is_ignored("# comment", false, None));
        assert!(rules.is_ignored("#hash.txt", false, None));
        assert!(rules.is_ignored("!bang.txt", false, None));
        assert!(rules.is_ignored("trail ", false, None));
    }

    #[test]
    fn braces_match_literally_like_git() {
        let rules = IgnoreRules::compile(&[file("", "*.{log,tmp}\n\\{exact\\}\n")]);
        assert!(!rules.is_ignored("app.log", false, None));
        assert!(!rules.is_ignored("app.tmp", false, None));
        assert!(rules.is_ignored("app.{log,tmp}", false, None));
        assert!(rules.is_ignored("{exact}", false, None));
    }

    #[test]
    fn match_ignored_handles_trailing_slash_as_dir() {
        let out = match_ignored(
            &[file("", "cache/\n")],
            &[
                "cache".to_owned(),
                "cache/".to_owned(),
                "cache/file.bin".to_owned(),
            ],
            None,
        );
        assert_eq!(out, vec![false, true, true]);
    }
}
