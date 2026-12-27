//! Which crate and which `src/` module may use which: the rules in `layers.rs`.

use crate::layers::{self, CrateRule, ModuleRules, PurityRule};
use crate::repo::{Log, dirname, join, line_of, read};
use crate::rust_symbols::{read_paths, runtime_tokens};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A package a `Cargo.toml` depends on, renames undone, and the kind of table it is in.
#[derive(Debug)]
struct Dependency {
    name: String,
    kind: &'static str,
}

fn read_dependencies(manifest: &str) -> Vec<Dependency> {
    let mut found: Vec<Dependency> = Vec::new();
    let mut kind = None;
    let mut in_own_table = false;
    for line in manifest.lines() {
        if let Some(table) = table_header(line) {
            let own = table.rsplit_once('.').and_then(|(tables, name)| {
                let name = name.trim_matches(['"', '\'']);
                let kind = dependency_kind(tables)?;
                is_package_name(name).then_some((kind, name))
            });
            in_own_table = own.is_some();
            kind = own.map(|(kind, _)| kind).or_else(|| dependency_kind(table));
            if let Some((kind, name)) = own {
                let name = name.to_owned();
                found.push(Dependency { name, kind });
            }
            continue;
        }
        let Some(kind) = kind else { continue };
        if line.trim_start().starts_with('#') {
            continue;
        }
        let renamed = renamed_package(line);
        if in_own_table {
            if let (Some(name), Some(last)) = (renamed, found.last_mut()) {
                last.name = name.to_owned();
            }
        } else if let Some(key) = dependency_key(line) {
            let name = renamed.unwrap_or(key).to_owned();
            found.push(Dependency { name, kind });
        }
    }
    found
}

/// `a.b` in `[a.b] # comment`.
fn table_header(line: &str) -> Option<&str> {
    let inner = line.trim().strip_prefix('[')?.trim_start_matches('[');
    let is_end = |after: &str| {
        let after = after.trim_start_matches(']').trim_start();
        after.is_empty() || after.starts_with('#')
    };
    let (end, _) = inner
        .match_indices(']')
        .find(|(at, _)| is_end(&inner[*at..]))?;
    Some(inner[..end].trim()).filter(|name| !name.is_empty())
}

/// The kind of a table that lists dependencies, such as `target.'cfg(unix)'.dependencies`.
fn dependency_kind(table: &str) -> Option<&'static str> {
    ["dependencies", "dev-dependencies", "build-dependencies"]
        .into_iter()
        .find(|kind| {
            table
                .strip_suffix(kind)
                .is_some_and(|before| before.is_empty() || before.ends_with('.'))
        })
}

fn is_package_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn is_package_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(is_package_char)
}

/// `real` in `package = "real"`.
fn renamed_package(line: &str) -> Option<&str> {
    line.match_indices("package").find_map(|(at, key)| {
        let before = line[..at].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace() && !matches!(c, '{' | ',' | '.')) {
            return None;
        }
        let value = line[at + key.len()..].trim_start().strip_prefix('=')?;
        let value = value.trim_start().strip_prefix(['"', '\''])?;
        let end = value.find(['"', '\''])?;
        Some(&value[..end]).filter(|name| is_package_name(name))
    })
}

/// `a` in `a = "1"`, `"a" = "1"` and `a.workspace = true`.
fn dependency_key(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let line = line.strip_prefix(['"', '\'']).unwrap_or(line);
    let rest = line.trim_start_matches(is_package_char);
    let key = &line[..line.len() - rest.len()];
    let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest).trim_start();
    (!key.is_empty() && rest.starts_with(['.', '='])).then_some(key)
}

fn check_crates(root: &Path, rules: &[CrateRule]) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    for rule in rules {
        for Dependency { name, kind } in read_dependencies(&read(root, rule.manifest)?) {
            let name = name.as_str();
            let shipped = kind != "dev-dependencies";
            if rule.never.contains(&name) || (shipped && rule.never_shipped.contains(&name)) {
                problems.push(format!(
                    "{}: {} must not depend on {name} ([{kind}])",
                    rule.manifest, rule.name
                ));
            }
        }
    }
    Ok(problems)
}

/// A file a non-test build compiles, with its module and the paths it names.
struct SourceFile {
    file: String,
    module: Vec<String>,
    source: String,
    paths: Vec<UsedPath>,
}

struct UsedPath {
    segments: Vec<String>,
    start: usize,
}

impl SourceFile {
    fn line(&self, path: &UsedPath) -> usize {
        line_of(&self.source, path.start)
    }
}

/// Every file a non-test build of the crate at `root_file` compiles.
fn read_crate(root: &Path, root_file: &str) -> Result<Vec<SourceFile>, String> {
    let mut files = Vec::new();
    let dir = dirname(root_file).to_owned();
    visit(root, root_file.to_owned(), dir, Vec::new(), &mut files)?;
    Ok(files)
}

fn visit(
    root: &Path,
    file: String,
    dir: String,
    module: Vec<String>,
    files: &mut Vec<SourceFile>,
) -> Result<(), String> {
    let source = read(root, &file)?;
    let in_file = |error: String| format!("{file}: {error}");
    let tokens = runtime_tokens(&source).map_err(in_file)?;
    let read = read_paths(&tokens).map_err(in_file)?;
    let inside = |scope: &[&str]| -> Vec<String> {
        let scope = scope.iter().map(|name| name.to_string());
        module.iter().cloned().chain(scope).collect()
    };
    let paths = read.paths.iter().map(|path| UsedPath {
        segments: absolute(&path.segments, inside(&path.scope)),
        start: path.start,
    });
    let paths = paths.collect();

    let mut children = Vec::new();
    for declared in &read.mods {
        let mut child = inside(&declared.scope);
        child.push(declared.name.to_owned());
        let base = join(&dir, &child[module.len()..].join("/"));
        let target = [format!("{base}.rs"), format!("{base}/mod.rs")]
            .into_iter()
            .find(|target| root.join(target).exists())
            .ok_or_else(|| in_file(format!("no file for `mod {}`", declared.name)))?;
        children.push((target, base, child));
    }
    files.push(SourceFile {
        file,
        module,
        source,
        paths,
    });
    for (target, base, child) in children {
        visit(root, target, base, child, files)?;
    }
    Ok(())
}

/// `segments` from the crate root when they start at `self` or `super`, else as written.
fn absolute(segments: &[&str], mut module: Vec<String>) -> Vec<String> {
    let is_relative = |segment: &&&str| matches!(**segment, "self" | "super");
    let relative = segments.iter().take_while(is_relative).count();
    let (relative, rest) = segments.split_at(relative);
    let rest = rest.iter().map(|segment| segment.to_string());
    if relative.is_empty() {
        return rest.collect();
    }
    for _ in relative.iter().filter(|segment| **segment == "super") {
        module.pop();
    }
    std::iter::once("crate".to_owned())
        .chain(module)
        .chain(rest)
        .collect()
}

fn check_purity(root: &Path, rules: &[PurityRule]) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    for rule in rules {
        for file in read_crate(root, rule.root)? {
            for path in &file.paths {
                let written = path.segments.join("::");
                let under = |prefix: &&&str| {
                    written
                        .strip_prefix(**prefix)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
                };
                if let Some(hit) = rule.forbidden.iter().find(under)
                    && !rule.except.iter().any(|except| under(&except))
                {
                    problems.push(format!(
                        "{}:{}: {} must not use {hit} outside tests ({written})",
                        file.file,
                        file.line(path),
                        rule.name
                    ));
                }
            }
        }
    }
    Ok(problems)
}

/// The top-level modules of a crate, and what each imports from another.
struct ModuleGraph {
    modules: BTreeSet<String>,
    /// `(from, to)` to the files that make the import, each with the first line that does.
    edges: BTreeMap<(String, String), BTreeMap<String, usize>>,
}

fn read_module_graph(root: &Path, root_file: &str) -> Result<ModuleGraph, String> {
    let files = read_crate(root, root_file)?;
    let modules: BTreeSet<String> = files
        .iter()
        .filter_map(|file| file.module.first().cloned())
        .collect();
    let mut edges: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
    for file in &files {
        let Some(from) = file.module.first() else {
            continue;
        };
        for path in &file.paths {
            let [head, to, ..] = path.segments.as_slice() else {
                continue;
            };
            if head == "crate" && to != from && modules.contains(to) {
                edges
                    .entry((from.clone(), to.clone()))
                    .or_default()
                    .entry(file.file.clone())
                    .or_insert_with(|| file.line(path));
            }
        }
    }
    Ok(ModuleGraph { modules, edges })
}

/// Groups of nodes that reach each other.
fn cycles<'a>(next: &BTreeMap<&'a str, BTreeSet<&'a str>>) -> Vec<Vec<&'a str>> {
    let mut reach: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for node in next.keys() {
        let mut seen = BTreeSet::new();
        let mut queue = vec![*node];
        while let Some(from) = queue.pop() {
            for to in next.get(from).into_iter().flatten() {
                if seen.insert(*to) {
                    queue.push(to);
                }
            }
        }
        reach.insert(node, seen);
    }
    let reaches = |from: &str, to: &str| reach.get(from).is_some_and(|seen| seen.contains(to));
    let mut grouped = BTreeSet::new();
    let mut found = Vec::new();
    for (node, seen) in &reach {
        if grouped.contains(node) || !seen.contains(node) {
            continue;
        }
        let group: Vec<&str> = seen
            .iter()
            .copied()
            .filter(|other| reaches(other, node))
            .collect();
        grouped.extend(group.iter().copied());
        found.push(group);
    }
    found
}

struct ModuleReport<'a> {
    problems: Vec<String>,
    /// `"from -> to"` to the files that make the upward import.
    upward: BTreeMap<String, &'a BTreeMap<String, usize>>,
    cycles: Vec<Vec<&'a str>>,
}

/// Each module's layer, counted from the lowest.
fn layer_numbers<'a>(layers: &[&[&'a str]]) -> BTreeMap<&'a str, usize> {
    let numbered = layers.iter().rev().enumerate();
    numbered
        .flat_map(|(number, modules)| modules.iter().map(move |module| (*module, number)))
        .collect()
}

fn check_modules<'a>(graph: &'a ModuleGraph, rules: &ModuleRules) -> ModuleReport<'a> {
    let mut problems = Vec::new();
    let mut listed = BTreeSet::new();
    for module in rules.layers.iter().copied().flatten() {
        if !listed.insert(*module) {
            problems.push(format!("MODULE_LAYERS lists `{module}` twice"));
        }
        if !graph.modules.contains(*module) {
            problems.push(format!(
                "MODULE_LAYERS lists `{module}`, which is not a module: remove it"
            ));
        }
    }
    for module in &graph.modules {
        if !listed.contains(module.as_str()) {
            problems.push(format!("`{module}` has no layer: add it to MODULE_LAYERS"));
        }
    }

    let layer_of = layer_numbers(rules.layers);
    let mut upward = BTreeMap::new();
    let mut same_layer: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for ((from, to), files) in &graph.edges {
        let (Some(from_layer), Some(to_layer)) =
            (layer_of.get(from.as_str()), layer_of.get(to.as_str()))
        else {
            continue;
        };
        if to_layer == from_layer {
            same_layer.entry(from).or_default().insert(to);
        }
        if to_layer <= from_layer {
            continue;
        }
        let key = format!("{from} -> {to}");
        let allowed = rules.allowed_upward.iter().find(|(name, _)| *name == key);
        for (file, line) in files {
            if !allowed.is_some_and(|(_, files)| files.contains(&file.as_str())) {
                problems.push(format!(
                    "{file}:{line}: upward import: {from} (L{from_layer}) -> {to} (L{to_layer})"
                ));
            }
        }
        upward.insert(key, files);
    }
    for (key, files) in rules.allowed_upward {
        if files.is_empty() {
            problems.push(format!(
                "ALLOWED_UPWARD_IMPORTS[\"{key}\"] is empty: remove it"
            ));
        }
        for file in *files {
            if !upward
                .get(*key)
                .is_some_and(|made| made.contains_key(*file))
            {
                problems.push(format!(
                    "ALLOWED_UPWARD_IMPORTS[\"{key}\"]: {file} no longer makes this import: remove it"
                ));
            }
        }
    }

    let cycles = cycles(&same_layer);
    for group in &cycles {
        let added: Vec<&str> = group
            .iter()
            .copied()
            .filter(|module| !rules.allowed_cycles.contains(module))
            .collect();
        if !added.is_empty() {
            problems.push(format!(
                "module cycle {}: new here: {}",
                group.join(" <-> "),
                added.join(", ")
            ));
        }
    }
    for module in rules.allowed_cycles {
        if !cycles.iter().flatten().any(|live| live == module) {
            problems.push(format!(
                "ALLOWED_CYCLE_MEMBERS: `{module}` is in no cycle now: remove it"
            ));
        }
    }
    ModuleReport {
        problems,
        upward,
        cycles,
    }
}

/// Lists each import between modules with its layers and the files that make it.
fn print_edges(graph: &ModuleGraph, log: &mut Log) {
    let layer_of = layer_numbers(layers::MODULE_RULES.layers);
    let label = |module: &str| match layer_of.get(module) {
        Some(layer) => format!("{module} (L{layer})"),
        None => format!("{module} (no layer)"),
    };
    for ((from, to), files) in &graph.edges {
        log.info(format!("{} -> {}", label(from), label(to)));
        for (file, line) in files {
            log.info(format!("  {file}:{line}"));
        }
    }
}

pub fn run(root: &Path, edges: bool, log: &mut Log) -> Result<bool, String> {
    let graph = read_module_graph(root, layers::MODULE_ROOT)?;
    if edges {
        print_edges(&graph, log);
    }
    let modules = check_modules(&graph, &layers::MODULE_RULES);
    let mut problems = check_crates(root, layers::CRATE_RULES)?;
    problems.extend(check_purity(root, layers::PURITY_RULES)?);
    problems.extend(modules.problems);
    if !problems.is_empty() {
        for problem in &problems {
            log.problem(format!("check-layers: {problem}"));
        }
        log.problem(format!(
            "check-layers: {} problem(s). The rules are in xtask/src/layers.rs.",
            problems.len()
        ));
        return Ok(false);
    }
    log.info(format!(
        "check-layers: ok: {} modules in {} layers, {} imports between them; \
         ratchet: {} upward imports in {} files, {} modules in {} same-layer cycles",
        graph.modules.len(),
        layers::MODULE_RULES.layers.len(),
        graph.edges.len(),
        modules.upward.len(),
        modules
            .upward
            .values()
            .map(|files| files.len())
            .sum::<usize>(),
        modules.cycles.iter().map(Vec::len).sum::<usize>(),
        modules.cycles.len(),
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::testing::TempRepo;

    #[test]
    fn dependencies_are_read_from_every_table_form() {
        let manifest = r#"
[package]
name = "x"
[dependencies]
a = "1"
"b" = { version = "1", features = [
  "f",
] }
c.workspace = true
d = { package = "real-d", version = "1" }
[dependencies.e]
version = "1"
package = "real-e"
[target.'cfg(unix)'.dependencies]
f = "1"
[target.'cfg(unix)'.build-dependencies.g]
version = "1"
[dev-dependencies] # tests
h = "1"
[features]
i = []
"#;
        let read = read_dependencies(manifest);
        let read: Vec<String> = read
            .iter()
            .map(|Dependency { name, kind }| format!("{kind}:{name}"))
            .collect();
        assert_eq!(
            read,
            [
                "dependencies:a",
                "dependencies:b",
                "dependencies:c",
                "dependencies:real-d",
                "dependencies:real-e",
                "dependencies:f",
                "build-dependencies:g",
                "dev-dependencies:h",
            ]
        );
    }

    #[test]
    fn a_host_crate_is_refused_outside_dev_dependencies_a_workspace_crate_everywhere() {
        let repo = TempRepo::new(&[(
            "Cargo.toml",
            "[dependencies]\nclap = \"4\"\n[dev-dependencies]\ntempfile = \"3\"\napp = \"1\"\n",
        )]);
        let rule = CrateRule {
            name: "core",
            manifest: "Cargo.toml",
            never: &["app"],
            never_shipped: &["clap", "tempfile"],
        };
        assert_eq!(
            check_crates(&repo.root, &[rule]).unwrap(),
            [
                "Cargo.toml: core must not depend on clap ([dependencies])",
                "Cargo.toml: core must not depend on app ([dev-dependencies])",
            ]
        );
    }

    #[test]
    fn host_access_is_refused_in_code_a_normal_build_compiles() {
        let repo = TempRepo::new(&[
            ("src/lib.rs", "mod a;\n#[cfg(test)]\nmod tests;\n"),
            (
                "src/a.rs",
                "use std::{\n    fmt,\n    fs,\n};\nuse std::net::IpAddr;\n#[cfg(test)]\nmod t { use std::env; }\n",
            ),
            ("src/tests.rs", "use std::fs;\n"),
        ]);
        let rule = PurityRule {
            name: "core",
            root: "src/lib.rs",
            forbidden: &["std::fs", "std::net", "std::env"],
            except: &["std::net::IpAddr"],
        };
        assert_eq!(
            check_purity(&repo.root, &[rule]).unwrap(),
            ["src/a.rs:3: core must not use std::fs outside tests (std::fs)"]
        );
    }

    #[test]
    fn layers_upward_imports_and_cycles_are_held_and_stale_entries_fail() {
        let repo = TempRepo::new(&[
            ("src/lib.rs", "mod top; mod low; mod peer; mod other;"),
            ("src/top.rs", "use crate::low::L;"),
            ("src/low/mod.rs", "mod deep;\nuse crate::peer::P;"),
            ("src/low/deep.rs", "fn f() { super::super::top::go() }"),
            ("src/peer.rs", "use super::low::L;"),
            ("src/other.rs", ""),
        ]);
        let graph = read_module_graph(&repo.root, "src/lib.rs").unwrap();
        let edges: Vec<String> = graph
            .edges
            .keys()
            .map(|(from, to)| format!("{from} -> {to}"))
            .collect();
        assert_eq!(
            edges,
            ["low -> peer", "low -> top", "peer -> low", "top -> low"]
        );

        let problems = |rules: ModuleRules| check_modules(&graph, &rules).problems;
        let none = ModuleRules {
            layers: &[&["top"], &["low", "peer", "other"]],
            allowed_upward: &[],
            allowed_cycles: &[],
        };
        let allowed = ModuleRules {
            allowed_upward: &[("low -> top", &["src/low/deep.rs"])],
            allowed_cycles: &["low", "peer"],
            ..none
        };
        let stale = ModuleRules {
            allowed_upward: &[
                ("low -> top", &["src/low/deep.rs", "src/low/mod.rs"]),
                ("peer -> top", &["src/peer.rs"]),
            ],
            allowed_cycles: &["low", "peer", "other"],
            ..none
        };
        let wrong_layers = ModuleRules {
            layers: &[&["top", "gone"], &["low", "peer"]],
            ..allowed
        };
        assert_eq!(
            problems(none),
            [
                "src/low/deep.rs:1: upward import: low (L0) -> top (L1)",
                "module cycle low <-> peer: new here: low, peer",
            ]
        );
        assert_eq!(problems(allowed), [""; 0]);
        assert_eq!(
            problems(stale),
            [
                "ALLOWED_UPWARD_IMPORTS[\"low -> top\"]: src/low/mod.rs no longer makes this import: remove it",
                "ALLOWED_UPWARD_IMPORTS[\"peer -> top\"]: src/peer.rs no longer makes this import: remove it",
                "ALLOWED_CYCLE_MEMBERS: `other` is in no cycle now: remove it",
            ]
        );
        assert_eq!(
            problems(wrong_layers),
            [
                "MODULE_LAYERS lists `gone`, which is not a module: remove it",
                "`other` has no layer: add it to MODULE_LAYERS",
            ]
        );
    }
}
