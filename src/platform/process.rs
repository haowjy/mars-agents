//! External process invocation.
//!
//! Centralizes git and other external tool execution.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use wait_timeout::ChildExt;

#[cfg(windows)]
mod detached_windows;

/// The child inherits the ambient environment and current directory, but no
/// caller stdio handles. On POSIX it starts a new session and is reaped on a
/// background thread; on Windows it has no inherited handles and its process
/// handles are closed immediately. No exit status is returned to the caller.
pub fn spawn_detached(program: &OsStr, args: &[OsString]) -> io::Result<()> {
    #[cfg(windows)]
    {
        detached_windows::spawn(program, args)
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                });
            }
        }
        // Create the reaper first so a successful spawn never leaves a zombie.
        let (tx, rx) = std::sync::mpsc::sync_channel::<std::process::Child>(1);
        std::thread::Builder::new()
            .name("mars-detached-reaper".to_string())
            .spawn(move || {
                if let Ok(mut child) = rx.recv() {
                    let _ = child.wait();
                }
            })?;
        let child = command.spawn()?;
        if let Err(error) = tx.send(child) {
            let mut child = error.0;
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("detached child reaper exited early"));
        }
        Ok(())
    }
}

use crate::error::MarsError;

/// Suppress creating a visible console window when spawning a subprocess on Windows.
#[cfg(windows)]
pub(crate) fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
}

/// A spawned child whose descendants can be terminated together on timeout or drop.
///
/// On Unix the child leads its own process group (`process_group(0)`). On Windows the child is
/// placed in an anonymous Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so `kill_and_reap`
/// (and `Drop`) terminates any grandchildren (such as Node/CLI wrappers spawned by `.cmd` shims).
pub(crate) struct ProcessTree {
    child: Option<Child>,
    guard: ProcessTreeGuard,
}

impl ProcessTree {
    pub(crate) fn spawn(cmd: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        hide_window(cmd);

        let child = cmd.spawn()?;
        let guard = ProcessTreeGuard::for_child(&child);

        Ok(Self {
            child: Some(child),
            guard,
        })
    }

    pub(crate) fn child_mut(&mut self) -> &mut Child {
        self.child
            .as_mut()
            .expect("ProcessTree child present until into_parts")
    }

    /// Split into the child handle (e.g. for a dedicated waiter thread) and the tree guard
    /// (kept on the coordinating thread to kill descendants on timeout or drop).
    pub(crate) fn into_parts(mut self) -> (Child, ProcessTreeGuard) {
        let child = self
            .child
            .take()
            .expect("ProcessTree child present until into_parts");
        let guard = std::mem::replace(&mut self.guard, ProcessTreeGuard::disarmed());
        (child, guard)
    }

    /// Terminate the child and its descendants, then wait briefly so a wedged process cannot hang
    /// the caller past the timeout.
    pub(crate) fn kill_and_reap(&mut self) {
        if self.guard.killed {
            return;
        }
        self.guard.kill();
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait_timeout(Duration::from_millis(500));
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.kill_and_reap();
        }
    }
}

/// Owns the process-group / Job Object lifetime for a [`ProcessTree`], terminating any remaining
/// descendants on [`Self::kill`] or [`Drop`] unless disarmed via [`Self::release`].
pub(crate) struct ProcessTreeGuard {
    #[cfg(unix)]
    members: Members,
    #[cfg(windows)]
    job: Option<WindowsJob>,
    killed: bool,
}

#[cfg(unix)]
enum Members {
    /// The process group the child leads.
    Group(libc::pid_t),
    /// What the child started, and not the child.
    DescendantsOf(libc::pid_t),
}

impl ProcessTreeGuard {
    fn for_child(child: &Child) -> Self {
        Self {
            #[cfg(unix)]
            members: Members::Group(child.id() as libc::pid_t),
            #[cfg(windows)]
            job: WindowsJob::new_and_assign(child),
            killed: false,
        }
    }

    /// For a child that stays in this process's group, because one in a group of its own is
    /// stopped when it asks the user something on the terminal. On Unix [`Self::kill`] leaves the
    /// child itself, which must not be reaped before it.
    pub(crate) fn for_descendants(child: &Child) -> Self {
        Self {
            #[cfg(unix)]
            members: Members::DescendantsOf(child.id() as libc::pid_t),
            #[cfg(windows)]
            job: WindowsJob::new_and_assign(child),
            killed: false,
        }
    }

    fn disarmed() -> Self {
        Self {
            #[cfg(unix)]
            members: Members::Group(0),
            #[cfg(windows)]
            job: None,
            killed: true,
        }
    }

    /// Terminate the process tree once. Subsequent calls are no-ops.
    pub(crate) fn kill(&mut self) {
        if self.killed {
            return;
        }
        self.killed = true;
        #[cfg(unix)]
        {
            let targets = match self.members {
                // The child leads its own process group (`process_group(0)`), so this reaches any
                // grandchild holding stdout/stderr pipes.
                Members::Group(pgid) => vec![-pgid],
                Members::DescendantsOf(pid) => descendants(pid),
            };
            for target in targets {
                // SAFETY: signalling a process or a group touches no memory of this one.
                unsafe {
                    libc::kill(target, libc::SIGKILL);
                }
            }
        }
        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                job.terminate();
            }
        }
    }

    /// Disarm the guard without terminating descendants, so legitimate background jobs survive
    /// normal exit. On Windows, clears `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` before closing the
    /// job handle.
    pub(crate) fn release(mut self) {
        self.killed = true;
        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                job.release();
            }
        }
    }
}

impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Every process `ps` shows below `pid`, nearest first; none where there is no `ps`.
#[cfg(unix)]
fn descendants(pid: libc::pid_t) -> Vec<libc::pid_t> {
    if pid <= 0 {
        return Vec::new();
    }
    let Ok(output) = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "ppid="])
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let listing = String::from_utf8_lossy(&output.stdout);
    let processes: Vec<(libc::pid_t, libc::pid_t)> = listing
        .lines()
        .filter_map(|line| {
            let (pid, parent) = line.trim().split_once(char::is_whitespace)?;
            let pid: libc::pid_t = pid.parse().ok()?;
            let parent: libc::pid_t = parent.trim().parse().ok()?;
            (pid > 0 && pid != parent).then_some((pid, parent))
        })
        .collect();
    let mut family = vec![pid];
    let mut next = 0;
    while let Some(&parent) = family.get(next) {
        family.extend(processes.iter().filter(|p| p.1 == parent).map(|p| p.0));
        next += 1;
    }
    family.split_off(1)
}

/// Background children that end with their owner: dropping the group, or this process ending in
/// any way at all, kills each one left and whatever it started.
///
/// They have no terminal, so nothing in them can ask the user anything.
pub(crate) struct BackgroundGroup {
    /// Leads the process group. It waits on a pipe only this process holds open, so it outlives a
    /// Ctrl-C or a SIGKILL here by just long enough to kill the group.
    #[cfg(unix)]
    leader: Child,
    #[cfg(windows)]
    jobs: Vec<WindowsJob>,
}

impl BackgroundGroup {
    #[cfg(unix)]
    pub(crate) fn new() -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        let leader = Command::new("/bin/sh")
            .args(["-c", "read -r _; kill -s KILL 0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        Ok(Self { leader })
    }

    #[cfg(windows)]
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self { jobs: Vec::new() })
    }

    #[cfg(unix)]
    pub(crate) fn spawn(&mut self, command: &mut Command) -> io::Result<Child> {
        use std::os::unix::process::CommandExt;
        command.process_group(self.leader.id() as libc::pid_t);
        // Sharing the terminal, `ssh` would ask on `/dev/tty` whatever its stdin is, and be
        // stopped for doing it from the background.
        // SAFETY: `open`, `ioctl` and `close` are async-signal-safe, and nothing is allocated.
        unsafe {
            command.pre_exec(|| {
                let tty = libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
                if tty >= 0 {
                    let detached = libc::ioctl(tty, libc::TIOCNOTTY as _);
                    let error = io::Error::last_os_error();
                    libc::close(tty);
                    if detached == -1 {
                        return Err(error);
                    }
                }
                Ok(())
            });
        }
        command.spawn()
    }

    #[cfg(windows)]
    pub(crate) fn spawn(&mut self, command: &mut Command) -> io::Result<Child> {
        hide_window(command);
        let mut child = command.spawn()?;
        let Some(job) = WindowsJob::new_and_assign(&child) else {
            let _ = child.kill();
            return Err(io::Error::other("no job object to hold the process"));
        };
        self.jobs.push(job);
        Ok(child)
    }
}

#[cfg(unix)]
impl Drop for BackgroundGroup {
    fn drop(&mut self) {
        // SAFETY: the leader is not reaped until the next line, so its group still has its id.
        unsafe {
            libc::kill(-(self.leader.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.leader.wait();
    }
}

#[cfg(windows)]
struct WindowsJob {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// SAFETY: a job handle belongs to the process, not to the thread that opened it.
#[cfg(windows)]
unsafe impl Send for WindowsJob {}

#[cfg(windows)]
impl WindowsJob {
    fn new_and_assign(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use std::ptr;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        // SAFETY: `CreateJobObjectW` with null security/name creates an anonymous job handle.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` matches `JobObjectExtendedLimitInformation` and `handle` is valid.
        let configured = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            unsafe { CloseHandle(handle) };
            return None;
        }
        // SAFETY: `child.as_raw_handle()` is a valid process handle owned by `child`.
        let assigned = unsafe { AssignProcessToJobObject(handle, child.as_raw_handle()) };
        if assigned == 0 {
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Self { handle })
    }

    fn terminate(self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: `self.handle` is a valid job object handle owned by `self`.
        unsafe {
            TerminateJobObject(self.handle, 1);
        }
        // Drop closes the handle.
    }

    fn release(self) {
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: zeroed `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` sets `LimitFlags = 0`, clearing
        // `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so closing the handle leaves surviving descendants
        // running.
        let info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        unsafe {
            SetInformationJobObject(
                self.handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
        }
        // Drop closes the handle.
    }
}

#[cfg(windows)]
impl Drop for WindowsJob {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        // SAFETY: `self.handle` is a valid job object handle owned by `self`.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// Remove repository-scoped Git environment inherited from hooks or parent git commands.
///
/// Git honors variables like `GIT_DIR` over `current_dir`. Leaving them set can make a
/// command intended for a temp repo mutate the caller's checkout instead.
pub(crate) fn remove_git_local_env(command: &mut Command) {
    for var in GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
}

/// Run a git command that stays on this machine; one that contacts a remote goes through
/// `platform::remote_git`, which ends it when the remote goes silent.
pub fn run_git(args: &[&str], cwd: &Path, context: &str) -> Result<String, MarsError> {
    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    let output = command
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(|e| MarsError::GitCli {
            command: display_command(args),
            message: format!(
                "{context} (cwd: {}): failed to execute git: {e}",
                cwd.display()
            ),
        })?;

    git_result(args, context, output.status, &output.stdout, &output.stderr)
}

/// What a finished git command printed, or the error it failed with.
pub(super) fn git_result(
    args: &[&str],
    context: &str,
    status: std::process::ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<String, MarsError> {
    if status.success() {
        Ok(String::from_utf8_lossy(stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(stderr);
        let stdout = String::from_utf8_lossy(stdout);
        let error_output = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };

        Err(MarsError::GitCli {
            command: display_command(args),
            message: format!(
                "{context}: exit {}: {}",
                status.code().unwrap_or(-1),
                error_output
            ),
        })
    }
}

/// The entries of the git configuration in effect at `cwd` whose key matches the regular
/// expression `keys`, as `(key, value)`: none without git, and `None` when git cannot read its
/// configuration. Git gives a key in lowercase, except the part between its first and last dots.
pub(crate) fn git_config(cwd: &Path, keys: &str) -> Option<Vec<(String, String)>> {
    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    let output = match command
        .current_dir(cwd)
        .args(["config", "--null", "--get-regexp", keys])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    // 1 is no match.
    matches!(output.status.code(), Some(0 | 1)).then(|| {
        String::from_utf8_lossy(&output.stdout)
            .split_terminator('\0')
            .map(|entry| entry.split_once('\n').unwrap_or((entry, "")))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    })
}

/// Whether the repository at `cwd` has `commit` as a commit. `git rev-parse --verify --quiet`
/// exits 1, and says nothing, for a name that is no commit there (absent, or not a name at all);
/// any other failure (an unreadable repository, a spawn error) is an error, not an answer.
pub(crate) fn git_has_commit(cwd: &Path, commit: &str) -> Result<bool, MarsError> {
    let peeled = format!("{commit}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", peeled.as_str()];
    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    let output = command
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(|e| MarsError::GitCli {
            command: display_command(&args),
            message: format!("check cached git commit: failed to execute git: {e}"),
        })?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) if output.stderr.is_empty() => Ok(false),
        code => Err(MarsError::GitCli {
            command: display_command(&args),
            message: format!(
                "check cached git commit: exit {}: {}",
                code.unwrap_or(-1),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        }),
    }
}

pub fn display_command(args: &[&str]) -> String {
    if args.is_empty() {
        "git".to_string()
    } else {
        format!("git {}", args.join(" "))
    }
}

/// Tracked paths of a git work tree rooted at `dir` (including initialized submodules).
#[derive(Debug, Clone)]
pub(crate) struct GitWorkTree {
    /// Canonicalized `git rev-parse --show-toplevel` for `dir`.
    pub toplevel: PathBuf,
    /// Tracked file paths under `dir`, relative to `dir` with `/` separators.
    pub tracked_files: std::collections::HashSet<String>,
    /// Strict parent directories of tracked files (plus initialized submodules), relative to `dir`.
    pub tracked_dirs: std::collections::HashSet<String>,
    /// Initialized submodule directories relative to `dir`, sorted deepest-first.
    pub submodules: Vec<String>,
}

/// Canonicalized repository root (`git rev-parse --show-toplevel`) containing the canonical path
/// `dir`, or `None` when `dir` is not in a git work tree or `git` is unavailable.
pub(crate) fn git_toplevel(dir: &Path) -> Option<PathBuf> {
    // `git` finds a repository only at or above `dir`: a `.git` file naming it, or a `HEAD` in a
    // `.git` folder or in the folder itself (`core.worktree` gives such a one a work tree). Most
    // packages (the cache, the user level, a host's bundle) have none, and starting `git` to hear
    // so costs milliseconds each time.
    if !dir.ancestors().any(|folder| {
        let dot_git = folder.join(".git");
        dot_git.is_file()
            || [dot_git, folder.to_path_buf()]
                .iter()
                .any(|repository| repository.join("HEAD").symlink_metadata().is_ok())
    }) {
        return None;
    }
    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    let output = command
        .current_dir(dir)
        .args(["rev-parse", "--show-toplevel"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    Some(dunce::canonicalize(&path).unwrap_or(path))
}

/// Collect git work-tree metadata and tracked paths under `dir` (recursing into initialized
/// submodules). Returns `None` when `dir` is not inside a git work tree or `git` is unavailable.
pub(crate) fn git_tracked_paths(dir: &Path) -> Option<GitWorkTree> {
    let toplevel = git_toplevel(dir)?;
    let mut tracked_files = std::collections::HashSet::new();
    let mut tracked_dirs = std::collections::HashSet::new();
    let mut submodules = Vec::new();
    collect_git_tracked(
        dir,
        "",
        &mut tracked_files,
        &mut tracked_dirs,
        &mut submodules,
    )?;
    submodules.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    Some(GitWorkTree {
        toplevel,
        tracked_files,
        tracked_dirs,
        submodules,
    })
}

fn collect_git_tracked(
    dir: &Path,
    prefix: &str,
    tracked_files: &mut std::collections::HashSet<String>,
    tracked_dirs: &mut std::collections::HashSet<String>,
    submodules: &mut Vec<String>,
) -> Option<()> {
    let join_rel = |rel: &str| {
        if prefix.is_empty() {
            rel.to_owned()
        } else {
            format!("{prefix}/{rel}")
        }
    };
    // One `git ls-files --stage` call lists every tracked path alongside its mode: `160000`
    // marks a submodule (gitlink), which we recurse into when initialized.
    for entry in git_ls_files(dir, &["--stage"])? {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let path = path.trim_end_matches('/');
        if path.is_empty() || path == "." {
            continue;
        }
        let full = join_rel(path);
        insert_parent_dirs(&full, tracked_dirs);
        if meta.starts_with("160000 ") {
            tracked_files.insert(full.clone());
            let sub_dir = dir.join(path);
            // An uninitialized submodule has no `.git` entry; asking git inside it would query the
            // superproject again and recurse on `./`.
            if sub_dir.join(".git").symlink_metadata().is_err() {
                continue;
            }
            tracked_dirs.insert(full.clone());
            submodules.push(full.clone());
            let _ = collect_git_tracked(&sub_dir, &full, tracked_files, tracked_dirs, submodules);
        } else {
            tracked_files.insert(full);
        }
    }
    Some(())
}

fn insert_parent_dirs(path: &str, dirs: &mut std::collections::HashSet<String>) {
    let mut rest = path;
    while let Some((parent, _)) = rest.rsplit_once('/') {
        if parent.is_empty() {
            break;
        }
        if !dirs.insert(parent.to_owned()) {
            break;
        }
        rest = parent;
    }
}

/// Whether the repository of `dir` checks its links out as links: git for Windows writes each one
/// as a file that holds its target, unless told otherwise.
pub(crate) fn git_makes_links(dir: &Path) -> bool {
    let args = ["config", "--type=bool", "--default=true", "core.symlinks"];
    run_git(&args, dir, "read how links are checked out").is_ok_and(|value| value == "true")
}

/// Those of `paths` that carry the git attribute `attribute`, as `.gitattributes` on disk set it.
/// A folder's path ends in `/`, or a pattern for folders does not match it. `None` when git fails.
pub(crate) fn git_paths_with_attribute(
    dir: &Path,
    attribute: &str,
    paths: impl Iterator<Item = String>,
) -> Option<std::collections::HashSet<String>> {
    // A file, not a pipe: git answers while it reads, and either side could fill its pipe.
    let mut asked = tempfile::tempfile().ok()?;
    let list: Vec<u8> = paths.flat_map(|path| (path + "\0").into_bytes()).collect();
    io::Write::write_all(&mut asked, &list).ok()?;
    io::Seek::rewind(&mut asked).ok()?;
    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    let output = command
        .current_dir(dir)
        .args(["check-attr", "-z", "--stdin", attribute])
        .stdin(asked)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    // Each answer is the path, the attribute and its value.
    let answers = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = answers.split_terminator('\0').collect();
    let (answers, _) = fields.as_chunks::<3>();
    let set = answers.iter().filter(|[_, _, value]| *value == "set");
    Some(set.map(|[path, ..]| (*path).to_owned()).collect())
}

/// `git ls-files <args> -z -- .` in `dir`, one entry per path; `None` when git fails.
pub(crate) fn git_ls_files(dir: &Path, args: &[&str]) -> Option<Vec<String>> {
    let mut command = Command::new("git");
    remove_git_local_env(&mut command);
    let output = command
        .current_dir(dir)
        .arg("ls-files")
        .args(args)
        .args(["-z", "--", "."])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        output
            .stdout
            .split(|&b| b == 0)
            .filter(|raw| !raw.is_empty())
            .map(|raw| String::from_utf8_lossy(raw).into_owned())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn run_git_version_succeeds() {
        let tmp = TempDir::new().unwrap();
        let result = run_git(&["--version"], tmp.path(), "test");
        assert!(result.is_ok(), "git --version should succeed: {:?}", result);
        assert!(result.unwrap().contains("git version"));
    }

    #[test]
    fn run_git_invalid_command_fails() {
        let tmp = TempDir::new().unwrap();
        let result = run_git(&["not-a-real-command"], tmp.path(), "test");
        assert!(result.is_err());

        let err = result.unwrap_err();
        let err_str = err.to_string();
        assert!(err_str.contains("test"), "error should include context");
        assert!(
            err_str.contains("not-a-real-command"),
            "error should include command"
        );
    }

    #[test]
    fn run_git_execute_failure_includes_cwd_and_command() {
        let missing = std::env::temp_dir().join("mars-run-git-missing-cwd");
        let result = run_git(&["status", "--short"], &missing, "test");
        let err = result.expect_err("missing cwd should fail before git runs");
        let message = err.to_string();

        assert!(message.contains("git status --short"));
        assert!(message.contains("cwd:"));
        assert!(message.contains(&missing.display().to_string()));
    }

    #[test]
    fn display_command_formats_args() {
        assert_eq!(display_command(&["status", "-s"]), "git status -s");
        assert_eq!(
            display_command(&["log", "--oneline", "-5"]),
            "git log --oneline -5"
        );
    }

    #[test]
    fn detached_launch_reports_missing_executable() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("missing-worker");
        let error = spawn_detached(missing.as_os_str(), &[]).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn detached_launch_passes_argv_without_shell_expansion_and_inherits_cwd() {
        use std::ffi::OsString;
        use std::time::{Duration, Instant};

        let tmp = TempDir::new().unwrap();
        let output = tmp.path().join("child output.txt");
        let literal = "literal; $(touch should-not-exist) \\\"quoted\\\"";
        // The shell is the *explicit executable* here, not an implicit layer
        // inserted by the launcher. Its positional parameter is the argv probe.
        spawn_detached(
            std::ffi::OsStr::new("/bin/sh"),
            &[
                OsString::from("-c"),
                OsString::from("printf '%s\\n%s\\n' \"$1\" \"$PWD\" > \"$2\""),
                OsString::from("--"),
                OsString::from(literal),
                output.as_os_str().to_os_string(),
            ],
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let result = loop {
            if let Ok(result) = std::fs::read_to_string(&output)
                && result.ends_with('\n')
                && result.lines().count() >= 2
            {
                break result;
            }
            assert!(
                Instant::now() < deadline,
                "detached child should write result"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let mut lines = result.lines();
        assert_eq!(lines.next(), Some(literal));
        assert_eq!(
            lines.next(),
            Some(std::env::current_dir().unwrap().to_str().unwrap())
        );
        assert!(!tmp.path().join("should-not-exist").exists());
    }
}
