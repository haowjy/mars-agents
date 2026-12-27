//! Quint specs held to the Rust items they model. A `*.spec.json` names a spec, the items, and the
//! fingerprints of both at the last approval; a change to either fails until it is approved again.

use crate::json::{Json, set};
use crate::repo::{Log, dirname, git, git_paths, join, read};
use crate::rust_symbols::extract_symbols;
use crate::sha256;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

/// npx fetches it on first use, so a checkout without specs installs nothing.
const QUINT_PACKAGE: &str = "@informalsystems/quint@0.35.1";

#[derive(Clone, Copy, Default)]
pub struct Options {
    /// Simulate every spec, not only those the branch touched.
    pub all: bool,
    /// Model-check with Apalache as well.
    pub verify: bool,
}

struct Target {
    file: String,
    symbols: Vec<String>,
}

struct Spec {
    name: String,
    manifest_path: String,
    spec_path: String,
    targets: Vec<Target>,
    /// The whole manifest, with the settings Quint gets.
    manifest: Json,
}

impl Spec {
    fn read(root: &Path, manifest_path: String) -> Result<Self, String> {
        let manifest = Json::parse(&read(root, &manifest_path)?)
            .map_err(|error| format!("{manifest_path}: {error}"))?;
        let invalid = |what: &str| format!("{manifest_path}: {what}");
        let text = |key: &str| {
            let value = manifest.get(key).and_then(Json::as_str);
            value.ok_or_else(|| invalid(&format!("`{key}` must be a string")))
        };
        text("main")?;
        text("invariant")?;
        let name = text("name")?.to_owned();
        let spec_path = join(dirname(&manifest_path), text("spec")?);
        let targets = manifest.get("targets").and_then(Json::as_array);
        let targets = targets
            .and_then(|targets| targets.iter().map(read_target).collect())
            .ok_or_else(|| invalid("`targets` must list objects with a `file` and `symbols`"))?;
        Ok(Self {
            name,
            spec_path,
            targets,
            manifest,
            manifest_path,
        })
    }
}

fn read_target(target: &Json) -> Option<Target> {
    let symbols = target.get("symbols")?.as_array()?.iter();
    Some(Target {
        file: target.get("file")?.as_str()?.to_owned(),
        symbols: symbols
            .map(|name| name.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
    })
}

/// Every `*.spec.json` git tracks or would track, by name.
fn discover_specs(root: &Path) -> Result<Vec<Spec>, String> {
    let listed = git_paths(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.spec.json",
        ],
    )?;
    let mut specs = listed
        .into_iter()
        .filter(|file| root.join(file).exists())
        .map(|file| Spec::read(root, file))
        .collect::<Result<Vec<_>, _>>()?;
    specs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(specs)
}

/// A Quint spec's text without comments and layout.
fn normalize_quint_spec(text: &str) -> String {
    let mut code = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['"', '/']) {
        code.push_str(&rest[..at]);
        rest = &rest[at..];
        let comment = if rest.starts_with("//") {
            Some(rest.find('\n').unwrap_or(rest.len()))
        } else {
            let body = rest.strip_prefix("/*");
            body.and_then(|body| body.find("*/")).map(|len| len + 4)
        };
        if let Some(len) = comment {
            code.push(' ');
            rest = &rest[len..];
            continue;
        }
        let len = if rest.starts_with('"') {
            quoted_len(rest)
        } else {
            1
        };
        code.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    code.push_str(rest);
    code.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The length of the string literal `text` starts with, or of its quote when nothing closes it.
fn quoted_len(text: &str) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    1
}

/// What a spec's targets and text are now, by hash.
struct Fingerprints {
    /// `file#symbol` to the hash of its normalized text.
    symbols: BTreeMap<String, String>,
    code: String,
    spec: String,
}

impl Fingerprints {
    /// Or what a target or `spec` names that isn't there.
    fn compute(spec: &Spec, root: &Path) -> Result<Self, Vec<String>> {
        let mut errors = Vec::new();
        let mut symbols = BTreeMap::new();
        for Target {
            file,
            symbols: names,
        } in &spec.targets
        {
            if !root.join(file).exists() {
                errors.push(format!("missing target file: {file}"));
                continue;
            }
            let found = read(root, file).and_then(|source| {
                extract_symbols(&source).map_err(|error| format!("{file}: {error}"))
            });
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            for name in names {
                let key = format!("{file}#{name}");
                match found.get(name) {
                    Some(text) => {
                        symbols.insert(key, sha256::hex(text));
                    }
                    None => errors.push(format!("missing target symbol: {key}")),
                }
            }
        }
        let mut quint = String::new();
        if root.join(&spec.spec_path).exists() {
            match read(root, &spec.spec_path) {
                Ok(text) => quint = text,
                Err(error) => errors.push(error),
            }
        } else {
            errors.push(format!("missing spec file: {}", spec.spec_path));
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let lines: Vec<String> = symbols
            .iter()
            .map(|(key, hash)| format!("{key}={hash}"))
            .collect();
        Ok(Self {
            code: sha256::hex(&lines.join("\n")),
            spec: sha256::hex(&normalize_quint_spec(&quint)),
            symbols,
        })
    }

    /// What the manifest recorded at the last approval. A field that isn't there matches nothing.
    fn approved(manifest: &Json) -> Option<Self> {
        let approval = manifest.get("approval")?;
        let text = |json: Option<&Json>| json.and_then(Json::as_str).unwrap_or("").to_owned();
        let symbols = match approval.get("symbols") {
            Some(Json::Object(entries)) => entries
                .iter()
                .map(|(key, hash)| (key.clone(), text(Some(hash))))
                .collect(),
            _ => BTreeMap::new(),
        };
        Some(Self {
            symbols,
            code: text(approval.get("fingerprint")),
            spec: text(approval.get("specFingerprint")),
        })
    }

    fn to_json(&self) -> Json {
        let symbols = self.symbols.iter();
        let symbols = symbols.map(|(key, hash)| (key.clone(), Json::String(hash.clone())));
        Json::Object(vec![
            ("symbols".to_owned(), Json::Object(symbols.collect())),
            ("fingerprint".to_owned(), Json::String(self.code.clone())),
            (
                "specFingerprint".to_owned(),
                Json::String(self.spec.clone()),
            ),
        ])
    }

    /// The symbols whose text differs from `other`'s, or that only one of them has.
    fn drifted<'a>(&'a self, other: &'a Self) -> BTreeSet<&'a str> {
        let keys = self.symbols.keys().chain(other.symbols.keys());
        keys.filter(|key| self.symbols.get(*key) != other.symbols.get(*key))
            .map(String::as_str)
            .collect()
    }
}

/// How to start Quint: the first of `commands` that is installed.
pub struct Quint {
    commands: Vec<Vec<OsString>>,
}

impl Quint {
    /// `$QUINT_BIN` when it is set, else `quint` on `PATH`, else the pinned package through `npx`.
    pub fn from_env() -> Self {
        let commands = match std::env::var_os("QUINT_BIN").filter(|path| !path.is_empty()) {
            Some(path) => vec![vec![path]],
            // npm installs `.cmd` scripts on Windows, which only start under their full name.
            None if cfg!(windows) => vec![
                vec!["quint.cmd".into()],
                vec!["npx.cmd".into(), "--yes".into(), QUINT_PACKAGE.into()],
            ],
            None => vec![
                vec!["quint".into()],
                vec!["npx".into(), "--yes".into(), QUINT_PACKAGE.into()],
            ],
        };
        Self { commands }
    }

    /// Whether Quint passes with `args`, and what it printed.
    fn output(&self, root: &Path, args: &[String]) -> Result<(bool, String), String> {
        for command in &self.commands {
            let output = Command::new(&command[0])
                .args(&command[1..])
                .args(args)
                .current_dir(root)
                .stdin(Stdio::null())
                .output();
            match output {
                Ok(output) => {
                    let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
                    printed.push_str(&String::from_utf8_lossy(&output.stderr));
                    return Ok((output.status.success(), printed));
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!("cannot run {}: {error}", command[0].display()));
                }
            }
        }
        let names: Vec<String> = self
            .commands
            .iter()
            .map(|command| command[0].display().to_string())
            .collect();
        Err(format!(
            "cannot run Quint: {} not found",
            names.join(" and ")
        ))
    }

    fn must_pass(&self, root: &Path, args: &[String]) -> Result<(), String> {
        match self.output(root, args)? {
            (true, _) => Ok(()),
            (false, output) => Err(quint_failed(args, &output)),
        }
    }

    /// A mutant must fail by violating the invariant; a type error also exits non-zero.
    fn must_violate(&self, root: &Path, args: &[String]) -> Result<(), String> {
        match self.output(root, args)? {
            (true, _) => Err(format!(
                "quint {} passed, but this mutant must violate the invariant",
                args.join(" ")
            )),
            (false, output) if output.to_lowercase().contains("invariant violated") => Ok(()),
            (false, output) => Err(quint_failed(args, &output)),
        }
    }
}

fn quint_failed(args: &[String], output: &str) -> String {
    format!("quint {} failed:\n{output}", args.join(" "))
}

/// The text of `value`, for a command line.
fn argument(value: &Json) -> Option<&str> {
    match value {
        Json::String(text) | Json::Number(text) => Some(text),
        _ => None,
    }
}

/// Typechecks and simulates a spec and checks that each mutant breaks its invariant. `verify`
/// also model-checks it with Apalache, which needs Java, when the manifest sets
/// `verify.maxSteps`. Returns what ran, for the result line.
fn run_spec_checks(
    spec: &Spec,
    root: &Path,
    verify: bool,
    quint: &Quint,
) -> Result<String, String> {
    let started = Instant::now();
    let manifest = &spec.manifest;
    // `over` is the manifest itself or one of its mutants, which may override it.
    let simulate = |over: &Json| -> Result<Vec<String>, String> {
        let simulation = manifest.get("simulation");
        let limit = |key: &str, default: &str| {
            let set = over.get(key).or_else(|| simulation?.get(key));
            set.and_then(argument).unwrap_or(default).to_owned()
        };
        let main = over.get("main").and_then(Json::as_str);
        let main = main.ok_or_else(|| "a mutant has no `main`".to_owned())?;
        let invariant = over.get("invariant").or_else(|| manifest.get("invariant"));
        let invariant = invariant.and_then(Json::as_str).unwrap_or_default();
        Ok(vec![
            "run".to_owned(),
            format!("--main={main}"),
            format!("--invariant={invariant}"),
            format!("--max-samples={}", limit("maxSamples", "10000")),
            format!("--max-steps={}", limit("maxSteps", "15")),
            "--verbosity=1".to_owned(),
            spec.spec_path.clone(),
        ])
    };

    quint.must_pass(root, &["typecheck".to_owned(), spec.spec_path.clone()])?;
    quint.must_pass(root, &simulate(manifest)?)?;
    let mutants = manifest.get("mutants").and_then(Json::as_array);
    for mutant in mutants.unwrap_or_default() {
        quint.must_violate(root, &simulate(mutant)?)?;
    }

    let max_steps = manifest
        .get("verify")
        .and_then(|settings| argument(settings.get("maxSteps")?))
        .filter(|_| verify);
    if let Some(max_steps) = max_steps {
        let text = |key| manifest.get(key).and_then(Json::as_str).unwrap_or_default();
        let result = quint.must_pass(
            root,
            &[
                "verify".to_owned(),
                format!("--main={}", text("main")),
                format!("--invariant={}", text("invariant")),
                format!("--max-steps={max_steps}"),
                "--verbosity=1".to_owned(),
                spec.spec_path.clone(),
            ],
        );
        let _ = std::fs::remove_dir_all(root.join("_apalache-out"));
        result?;
    }
    Ok(format!(
        "simulation, mutants{}; {}ms",
        if max_steps.is_some() {
            ", Apalache"
        } else {
            ""
        },
        started.elapsed().as_millis()
    ))
}

/// Files changed on this branch or in the working tree; `None` when `origin/main` isn't here.
fn changed_files(root: &Path) -> Option<HashSet<String>> {
    let base = git(root, &["merge-base", "HEAD", "origin/main"]).ok()?;
    let changed = git_paths(root, &["diff", "--name-only", "-z", base.trim()]).ok()?;
    let new = git_paths(root, &["ls-files", "-z", "--others", "--exclude-standard"]).ok()?;
    Some(changed.into_iter().chain(new).collect())
}

/// What `files` changed since the manifest's last commit, which recorded the approval. `None` too
/// when a shallow clone doesn't hold that commit.
fn diff_since_approval(
    root: &Path,
    manifest_path: &str,
    files: &BTreeSet<&str>,
) -> Option<Vec<String>> {
    const SHOWN: usize = 80;
    let log = git(root, &["log", "-1", "--format=%H", "--", manifest_path]).ok()?;
    let commit = Some(log.trim()).filter(|commit| !commit.is_empty())?;
    let mut args = vec!["diff", commit, "--"];
    args.extend(files);
    let diff = git(root, &args).ok()?;
    let diff: Vec<&str> = diff.trim_end().lines().collect();
    if diff.is_empty() {
        return None;
    }
    let mut lines = vec![format!("diff since {commit}:")];
    lines.extend(diff.iter().take(SHOWN).map(|line| format!("  {line}")));
    if diff.len() > SHOWN {
        lines.push(format!("  ... ({} more lines)", diff.len() - SHOWN));
    }
    Some(lines)
}

/// Checks one spec: what passed, for the result line, or what is wrong.
fn check_spec(
    spec: &Spec,
    root: &Path,
    options: Options,
    changed: Option<&HashSet<String>>,
    quint: &Quint,
) -> Result<String, Vec<String>> {
    let approve = format!("cargo xtask spec-approve {}", spec.name);
    let current = Fingerprints::compute(spec, root).map_err(|mut errors| {
        errors.push(format!(
            "Fix the code or {}, then run: {approve}",
            spec.manifest_path
        ));
        errors
    })?;
    let Some(approved) = Fingerprints::approved(&spec.manifest) else {
        return Err(vec![format!("never approved: run {approve}")]);
    };
    if approved.code != current.code || approved.spec != current.spec {
        let mut lines = Vec::new();
        if approved.code != current.code {
            lines.push("code changed since the approval:".to_owned());
            let drifted = approved.drifted(&current);
            lines.extend(drifted.iter().map(|key| format!("  - {key}")));
            let files: BTreeSet<&str> = drifted
                .iter()
                .map(|key| key.split_once('#').map_or(*key, |(file, _)| file))
                .collect();
            if !files.is_empty() {
                let diff = diff_since_approval(root, &spec.manifest_path, &files);
                lines.extend(diff.into_iter().flatten());
            }
        }
        if approved.spec != current.spec {
            lines.push(format!(
                "spec changed since the approval: {}",
                spec.spec_path
            ));
        }
        lines.push(format!(
            "Check that the spec still describes the code, then run: {approve}"
        ));
        return Err(lines);
    }

    let touched = changed.is_none_or(|changed| {
        changed.contains(&spec.spec_path)
            || changed.contains(&spec.manifest_path)
            || spec
                .targets
                .iter()
                .any(|target| changed.contains(&target.file))
    });
    if !options.all && !touched {
        return Ok("fingerprints".to_owned());
    }
    match run_spec_checks(spec, root, options.verify, quint) {
        Ok(ran) => Ok(format!("fingerprints, {ran}")),
        Err(error) => Err(error.lines().map(str::to_owned).collect()),
    }
}

pub fn run(root: &Path, options: Options, quint: &Quint, log: &mut Log) -> Result<bool, String> {
    let specs = discover_specs(root)?;
    if specs.is_empty() {
        log.info("check:specs: no *.spec.json files found.");
        return Ok(true);
    }
    let changed = changed_files(root);
    let mut passed = true;
    for spec in &specs {
        match check_spec(spec, root, options, changed.as_ref(), quint) {
            Ok(checked) => log.info(format!("check:specs: ok {} ({checked})", spec.name)),
            Err(lines) => {
                passed = false;
                log.problem(format!(
                    "check:specs: FAIL {} ({})",
                    spec.name, spec.manifest_path
                ));
                for line in lines {
                    log.problem(format!("  {line}"));
                }
            }
        }
    }
    Ok(passed)
}

/// Runs a spec's checks and records its fingerprints in the manifest.
pub fn approve(
    root: &Path,
    name: Option<&str>,
    verify: bool,
    quint: &Quint,
    log: &mut Log,
) -> Result<bool, String> {
    let mut fail = |lines: &[String]| {
        for line in lines {
            log.problem(format!("spec:approve: {line}"));
        }
        Ok(false)
    };
    let specs = discover_specs(root)?;
    let Some(spec) = specs.iter().find(|spec| Some(spec.name.as_str()) == name) else {
        let names: Vec<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
        return fail(&[
            match name {
                Some(name) => format!("no spec named {name}"),
                None => "usage: cargo xtask spec-approve <spec-name> [--no-verify]".to_owned(),
            },
            match names.as_slice() {
                [] => "specs: (none)".to_owned(),
                names => format!("specs: {}", names.join(", ")),
            },
        ]);
    };
    let fingerprints = match Fingerprints::compute(spec, root) {
        Ok(fingerprints) => fingerprints,
        Err(errors) => return fail(&errors),
    };
    let ran = match run_spec_checks(spec, root, verify, quint) {
        Ok(ran) => ran,
        Err(error) => return fail(&[error]),
    };
    let mut manifest = spec.manifest.clone();
    if let Json::Object(entries) = &mut manifest {
        set(entries, "approval".to_owned(), fingerprints.to_json());
    }
    std::fs::write(
        root.join(&spec.manifest_path),
        format!("{}\n", manifest.pretty()),
    )
    .map_err(|error| format!("{}: {error}", spec.manifest_path))?;
    log.info(format!(
        "spec:approve: approved {} in {} ({ran})",
        spec.name, spec.manifest_path
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::testing::{TempRepo, capture};

    /// A repository with one spec, and a Quint that breaks the invariant only for the mutant.
    struct SpecRepo {
        repo: TempRepo,
        quint: Quint,
    }

    impl SpecRepo {
        fn new(mutant_error: &str) -> Self {
            let script = format!(
                "case \"$*\" in *--main=lease_bad*) echo \"error: {mutant_error}\" >&2; exit 1;; esac\n"
            );
            let repo = TempRepo::new(&[
                (
                    "src/lease.rs",
                    "struct Lease { held: bool }\nimpl Lease { fn take(&mut self) { self.held = true } }\n",
                ),
                ("spec/lease.qnt", "module lease { }\n"),
                (
                    "spec/lease.spec.json",
                    r#"{"name":"lease","spec":"lease.qnt","main":"lease","invariant":"one","mutants":[{"main":"lease_bad"}],"targets":[{"file":"src/lease.rs","symbols":["Lease","Lease::take"]}]}"#,
                ),
                ("bin/quint.sh", &script),
            ]);
            let commands = vec![vec!["sh".into(), "bin/quint.sh".into()]];
            let quint = Quint { commands };
            Self { repo, quint }
        }

        fn check(&self) -> (bool, String) {
            let options = Options::default();
            let (result, output) = capture(|log| run(&self.repo.root, options, &self.quint, log));
            (result.unwrap(), output)
        }

        fn approve(&self) -> (bool, String) {
            let (result, output) =
                capture(|log| approve(&self.repo.root, Some("lease"), true, &self.quint, log));
            (result.unwrap(), output)
        }
    }

    #[test]
    fn no_specs_passes() {
        let repo = TempRepo::new(&[]);
        let quint = Quint { commands: vec![] };
        let (result, output) = capture(|log| run(&repo.root, Options::default(), &quint, log));
        assert_eq!(output, "check:specs: no *.spec.json files found.\n");
        assert_eq!(result, Ok(true));
    }

    #[test]
    fn an_approval_holds_through_formatting_and_fails_on_a_code_or_spec_change() {
        let specs = SpecRepo::new("Invariant violated");
        let write = |file, text| specs.repo.write(&[(file, text)]);
        assert!(specs.check().1.contains("never approved"));
        assert!(specs.approve().0);
        specs.repo.commit();
        assert!(specs.check().0);

        write(
            "src/lease.rs",
            "/// Docs.\nstruct Lease {\n    held: bool,\n}\nimpl Lease {\n    fn take(&mut self) {\n        self.held = true\n    }\n}\n",
        );
        write("spec/lease.qnt", "// A note.\nmodule lease {\n}\n");
        assert!(specs.check().0);

        // Escaped quotes inside a Quint string must not end it early and make `//` a comment.
        write(
            "spec/lease.qnt",
            "module lease { val s = \"a \\\" // b\" }\n",
        );
        assert!(specs.approve().0);
        write(
            "spec/lease.qnt",
            "module lease { val s = \"a \\\" // c\" }\n",
        );
        assert!(!specs.check().0);
        write("spec/lease.qnt", "module lease { }\n");
        assert!(specs.approve().0);
        specs.repo.commit();

        write(
            "src/lease.rs",
            "struct Lease { held: bool }\nimpl Lease { fn take(&mut self) { self.held = false } }\n",
        );
        let (passed, drift) = specs.check();
        assert!(!passed);
        let (_, after) = drift.split_once("code changed").unwrap();
        let (_, diff) = after.split_once("- src/lease.rs#Lease::take\n").unwrap();
        assert!(diff.contains("held = false"));
        assert!(!drift.contains("#Lease\n"));

        write("src/lease.rs", "struct Lease;\n");
        write("spec/lease.qnt", "module lease { val x = 1 }\n");
        let missing = "missing target symbol: src/lease.rs#Lease::take";
        assert!(specs.check().1.contains(missing));
    }

    #[test]
    fn a_mutant_that_fails_for_another_reason_than_the_invariant_is_refused() {
        let (passed, output) = SpecRepo::new("Main module not found").approve();
        assert!(!passed);
        assert!(output.contains("Main module not found"));
    }
}
