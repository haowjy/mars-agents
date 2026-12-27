//! What the checks share: git, repository paths (always with `/`), and where they print.

use std::io::Write;
use std::path::Path;
use std::process::Command;

/// Where a check prints: progress and results on `out`, problems on `err`.
pub struct Log<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
}

impl<'a> Log<'a> {
    pub fn new(out: &'a mut dyn Write, err: &'a mut dyn Write) -> Self {
        Self { out, err }
    }

    pub fn info(&mut self, line: impl AsRef<str>) {
        // A reader that closed the pipe, such as `head`, has what it wanted.
        let _ = writeln!(self.out, "{}", line.as_ref());
    }

    pub fn problem(&mut self, line: impl AsRef<str>) {
        let _ = writeln!(self.err, "{}", line.as_ref());
    }
}

/// What git prints for `args` in `root`.
pub fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.args(args).current_dir(root);
    // A git hook exports these, and they would win over `root`.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_PREFIX",
    ] {
        command.env_remove(name);
    }
    let output = command
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim_end()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The NUL-separated paths git prints for `args`.
pub fn git_paths(root: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let listed = git(root, args)?;
    let paths = listed.split('\0').filter(|path| !path.is_empty());
    Ok(paths.map(str::to_owned).collect())
}

pub fn read(root: &Path, file: &str) -> Result<String, String> {
    match std::fs::read(root.join(file)) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) => Err(format!("{file}: {error}")),
    }
}

/// The folder of a repository path, `.` at the top.
pub fn dirname(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(dir, _)| dir)
}

/// `path` below `dir`, with `.` and `..` resolved. A trailing `/` stays.
pub fn join(dir: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return ".".to_owned();
    }
    let mut joined = parts.join("/");
    if path.ends_with('/') {
        joined.push('/');
    }
    joined
}

/// The 1-based line of the byte `at`.
pub fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

#[cfg(test)]
pub mod testing {
    use super::{Log, git};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A git repository in a temporary folder that goes when this is dropped.
    pub struct TempRepo {
        pub root: PathBuf,
    }

    impl TempRepo {
        pub fn new(files: &[(&str, &str)]) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("mars-xtask-{}-{id}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let repo = Self { root };
            repo.git(&["init", "-q"]);
            repo.write(files);
            repo
        }

        pub fn git(&self, args: &[&str]) -> String {
            git(&self.root, args).unwrap()
        }

        pub fn write(&self, files: &[(&str, &str)]) {
            for (name, text) in files {
                let path = self.root.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
        }

        pub fn commit(&self) -> String {
            self.git(&["add", "-A"]);
            self.git(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "c",
                "--no-verify",
            ]);
            self.git(&["rev-parse", "HEAD"]).trim().to_owned()
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// What `check` returns, and what it printed: stdout, then stderr.
    pub fn capture<T>(check: impl FnOnce(&mut Log) -> T) -> (T, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let result = check(&mut Log::new(&mut out, &mut err));
        out.append(&mut err);
        (result, String::from_utf8(out).unwrap())
    }
}
