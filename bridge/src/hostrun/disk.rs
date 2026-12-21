//! **A STUDIO RUN'S DISK** — where a run builds, what of it goes when, and what the bridge
//! reclaims outside the run directories.
//!
//! Every Studio agent is given one build folder and one temp folder inside its run directory
//! ([`CARGO_TARGET_DIR_ENV`] `= <run dir>/target`, [`TMPDIR_ENV`] `= <run dir>/tmp`), unless the
//! draft's front matter or the run record names its own. The rest of this module is what the
//! watcher removes, and it removes **build output only**:
//!
//! * **When a run stops** (`reported`, `failed`, `interrupted`, `needs_you`), after its unsaved
//!   work is saved: [`stop_build_output`] (every `target` and `target-*` directly under the run
//!   directory, `tmp/`, and every cargo build folder ([`is_cargo_build_dir`]) at most
//!   [`BUILD_DIR_MAX_DEPTH`] levels down). `paused` keeps its build output.
//! * **While a run runs**, once an hour: when it holds more than one cargo build folder, every one
//!   but its `CARGO_TARGET_DIR` that has gone [`LIVE_IDLE_MS`] without a write ([`live_cap`]).
//! * **The system temp folders**, once an hour: a cargo build folder no run owns, idle for
//!   `orphan_sweep_min_age_hours`, owned by the bridge's user, holding no git checkout and open in
//!   no running agent ([`orphan_sweep`]).
//! * **Docker**, once a day: stopped containers older than a day, unused anonymous volumes,
//!   dangling images and build cache older than three days ([`docker_prune`]). Never
//!   `system prune`, never `-a` on images, never `--all` on volumes.
//!
//! A git worktree, a `.git` directory, and anything inside a worktree but its ignored `target*`
//! children are never removed. Symlinks are never followed, for sizing or for removal.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{sys, TARGET_DIR};

/// The variable naming the agent's one cargo build folder.
pub const CARGO_TARGET_DIR_ENV: &str = "CARGO_TARGET_DIR";
/// The variable naming the agent's one temp folder.
pub const TMPDIR_ENV: &str = "TMPDIR";
/// The run's temp folder, directly under its run directory.
pub const RUN_TMP_DIR: &str = "tmp";

/// The file cargo writes into every target directory, and the line it starts with.
pub const CACHEDIR_TAG: &str = "CACHEDIR.TAG";
pub const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

/// How deep under a run directory a cargo build folder is looked for.
pub const BUILD_DIR_MAX_DEPTH: usize = 4;

/// While a run runs, a second build folder goes once nothing in it was written for this long.
pub const LIVE_IDLE_MS: u64 = 30 * 60 * 1000;

/// The default age, in hours, after which an orphaned build folder in a system temp folder goes.
pub const DEFAULT_SWEEP_MIN_AGE_HOURS: u64 = 6;
/// The system-wide temp folder macOS keeps (`/tmp` is a symlink to it).
pub const SYSTEM_TMP: &str = "/private/tmp";

/// The Docker prune runs at most this often (the stamp is [`DOCKER_STAMP`]).
pub const DOCKER_EVERY_MS: u64 = 24 * 60 * 60 * 1000;
/// When the last Docker prune ran, under the hostrun root.
pub const DOCKER_STAMP: &str = "docker-prune.json";
/// `docker info` must answer within this, or nothing is pruned.
pub const DOCKER_INFO_TIMEOUT: Duration = Duration::from_secs(30);
/// Only to catch a hung `docker`: a prune of hundreds of gigabytes takes minutes.
pub const DOCKER_PRUNE_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
/// Only to catch a hung `lsof`.
pub const LSOF_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The first server version whose `docker volume prune` removes only anonymous volumes.
pub const DOCKER_VOLUME_PRUNE_MIN_MAJOR: u32 = 23;

/// The four prune commands, in order, exactly as run.
pub const DOCKER_CONTAINER_PRUNE: [&str; 5] = ["container", "prune", "-f", "--filter", "until=24h"];
pub const DOCKER_VOLUME_PRUNE: [&str; 3] = ["volume", "prune", "-f"];
pub const DOCKER_IMAGE_PRUNE: [&str; 3] = ["image", "prune", "-f"];
pub const DOCKER_BUILDER_PRUNE: [&str; 5] = ["builder", "prune", "-f", "--filter", "until=72h"];

/// A size for a person: `0 B`, `512 B`, `4.0 KB`, `1.2 GB` (powers of 1024).
pub fn size(b: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

// ---- COMMANDS ------------------------------------------------------------------------

/// What one command printed and how it exited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CmdOut {
    /// `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CmdOut {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Runs the commands the disk housekeeping needs (`docker`, `lsof`). The real one, or a test's
/// recorder: no test runs a real `docker`.
pub trait Commands: Send + Sync {
    /// Run `program` with `args`. `Err` when it could not start or outran `timeout` (it is then
    /// killed).
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CmdOut, String>;

    /// Whether `program` is on the bridge's `PATH`.
    fn on_path(&self, program: &str) -> bool;
}

/// The real commands.
#[derive(Debug, Default)]
pub struct RealCommands;

impl Commands for RealCommands {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CmdOut, String> {
        let path = sys::resolve_program(program, std::env::var("PATH").ok().as_deref())
            .ok_or_else(|| format!("{program} is not on PATH"))?;
        let mut child = Command::new(&path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run {program}: {e}"))?;
        // Read both pipes on their own threads, so a chatty command cannot fill one and hang.
        let mut out = child.stdout.take();
        let mut err = child.stderr.take();
        let t_out = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(o) = out.as_mut() {
                let _ = std::io::Read::read_to_string(o, &mut s);
            }
            s
        });
        let t_err = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(o) = err.as_mut() {
                let _ = std::io::Read::read_to_string(o, &mut s);
            }
            s
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if start.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "{program} {} did not finish within {} s",
                        args.join(" "),
                        timeout.as_secs()
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(format!("could not wait for {program}: {e}")),
            }
        };
        Ok(CmdOut {
            code: status.code(),
            stdout: t_out.join().unwrap_or_default(),
            stderr: t_err.join().unwrap_or_default(),
        })
    }

    fn on_path(&self, program: &str) -> bool {
        sys::resolve_program(program, std::env::var("PATH").ok().as_deref()).is_some()
    }
}

// ---- WHAT IS BUILD OUTPUT ------------------------------------------------------------

/// A real directory (never a symlink to one).
fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// Whether `p` is a cargo build folder: a real directory holding a regular `CACHEDIR.TAG` whose
/// first line is cargo's signature.
pub fn is_cargo_build_dir(p: &Path) -> bool {
    if !is_real_dir(p) {
        return false;
    }
    let tag = p.join(CACHEDIR_TAG);
    if !std::fs::symlink_metadata(&tag).is_ok_and(|m| m.is_file()) {
        return false;
    }
    std::fs::read_to_string(&tag)
        .map(|t| t.lines().next().map(str::trim) == Some(CACHEDIR_SIGNATURE))
        .unwrap_or(false)
}

/// Whether `p` is a git checkout or worktree (a `.git` file or directory in it).
pub fn is_git_checkout(p: &Path) -> bool {
    std::fs::symlink_metadata(p.join(".git")).is_ok()
}

/// Whether a direct child is named `target` or `target-*`.
pub fn is_target_name(name: &str) -> bool {
    name == TARGET_DIR || name.starts_with("target-")
}

/// Whether `git` in `checkout` ignores `child` (a direct child of it): only then is a `target*`
/// inside a worktree build output and nothing [`super::git::unsaved_work`] would count.
fn git_ignores(checkout: &Path, child: &Path) -> bool {
    let Some(name) = child.file_name() else {
        return false;
    };
    Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(["check-ignore", "-q", "--"])
        .arg(name)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether `git` in `checkout` tracks anything under `child` (a file force-added under an
/// ignored folder, say): such a folder is part of the checkout, never build output.
fn git_tracks_any(checkout: &Path, child: &Path) -> bool {
    let Some(name) = child.file_name() else {
        return true;
    };
    match Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(["ls-files", "-z", "--"])
        .arg(name)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(o) if o.status.success() => !o.stdout.is_empty(),
        // Git could not say: treated as tracked, so the folder stays.
        _ => true,
    }
}

fn children(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Every cargo build folder ([`is_cargo_build_dir`]) at most [`BUILD_DIR_MAX_DEPTH`] levels
/// under `run_dir`, never inside a `.git` and never through a symlink. Inside a git checkout
/// only its direct `target*` children count, and only those git ignores and tracks nothing in.
pub fn cargo_build_dirs(run_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_build_dirs(run_dir, 1, &mut out);
    out
}

fn walk_build_dirs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > BUILD_DIR_MAX_DEPTH {
        return;
    }
    for c in children(dir) {
        if !is_real_dir(&c) || name_of(&c) == ".git" {
            continue;
        }
        if is_git_checkout(&c) {
            for t in children(&c) {
                if is_target_name(&name_of(&t))
                    && is_cargo_build_dir(&t)
                    && !is_git_checkout(&t)
                    && git_ignores(&c, &t)
                    && !git_tracks_any(&c, &t)
                {
                    out.push(t);
                }
            }
            continue;
        }
        if is_cargo_build_dir(&c) {
            out.push(c);
            continue;
        }
        walk_build_dirs(&c, depth + 1, out);
    }
}

/// Whether anything but directories lies under `p` (no symlink followed): an empty tree frees
/// nothing worth naming (only its directories' own blocks, 4 KB each on ext4 and 0 on APFS).
fn holds_files(p: &Path) -> bool {
    children(p)
        .iter()
        .any(|c| match std::fs::symlink_metadata(c) {
            Ok(m) if m.is_dir() => holds_files(c),
            Ok(_) => true,
            Err(_) => false,
        })
}

/// What goes when a run stops: every `target` and `target-*` directory directly under
/// `run_dir` that holds any file, its `tmp/` (likewise), and every cargo build folder
/// [`cargo_build_dirs`] finds. A git checkout is never on the list; an empty `target/` or `tmp/`
/// (as a launch makes them) stays.
pub fn stop_build_output(run_dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    for c in children(run_dir) {
        let n = name_of(&c);
        if (is_target_name(&n) || n == RUN_TMP_DIR)
            && is_real_dir(&c)
            && !is_git_checkout(&c)
            && holds_files(&c)
        {
            v.push(c);
        }
    }
    for d in cargo_build_dirs(run_dir) {
        if !v.iter().any(|x| d.starts_with(x)) {
            v.push(d);
        }
    }
    v
}

/// Remove `p`, sparing every git checkout and `.git` inside it (they and their contents stay,
/// with the directories that lead to them). Never follows a symlink: a link is removed as a
/// link. The bytes freed.
pub fn remove_sparing_git(p: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if !meta.is_dir() {
        let b = meta.blocks().saturating_mul(512);
        return if std::fs::remove_file(p).is_ok() {
            b
        } else {
            0
        };
    }
    if name_of(p) == ".git" || is_git_checkout(p) {
        return 0;
    }
    if !holds_git(p, 0) {
        let b = sys::tree_bytes(p);
        return if sys::remove_tree(p).is_ok() { b } else { 0 };
    }
    let mut freed = 0u64;
    for c in children(p) {
        freed = freed.saturating_add(remove_sparing_git(&c));
    }
    if std::fs::remove_dir(p).is_ok() {
        freed = freed.saturating_add(meta.blocks().saturating_mul(512));
    }
    freed
}

/// Whether any git checkout or `.git` lies anywhere under `p` (no symlink followed).
fn holds_git(p: &Path, depth: usize) -> bool {
    // Deep enough for any tree an agent makes; a deeper tree is treated as holding one.
    if depth > 64 {
        return true;
    }
    children(p).iter().any(|c| {
        name_of(c) == ".git" || (is_real_dir(c) && (is_git_checkout(c) || holds_git(c, depth + 1)))
    })
}

/// The newest modification time (ms since the epoch) of `p` or anything under it, not
/// following symlinks. `None` for a missing path.
pub fn newest_mtime_ms(p: &Path) -> Option<u64> {
    let meta = std::fs::symlink_metadata(p).ok()?;
    let own = mtime_ms(&meta);
    if !meta.is_dir() {
        return Some(own);
    }
    let mut best = own;
    for c in children(p) {
        if let Some(m) = newest_mtime_ms(&c) {
            best = best.max(m);
        }
    }
    Some(best)
}

fn mtime_ms(m: &std::fs::Metadata) -> u64 {
    let s = m.mtime().max(0) as u64;
    let ns = m.mtime_nsec().max(0) as u64;
    s.saturating_mul(1000).saturating_add(ns / 1_000_000)
}

/// Whether anything under `p` was written within `window_ms` of `now`.
pub fn touched_within(p: &Path, now: u64, window_ms: u64) -> bool {
    newest_mtime_ms(p).is_some_and(|m| now.saturating_sub(m) < window_ms)
}

/// Remove the folders in `paths`, sparing git ([`remove_sparing_git`]). The bytes freed.
pub fn remove_all(paths: &[PathBuf]) -> u64 {
    paths.iter().map(|p| remove_sparing_git(p)).sum()
}

// ---- THE LIVE CAP --------------------------------------------------------------------

/// The cargo build folders of a running run that may go: every one in its run directory but
/// `own` (its `CARGO_TARGET_DIR`, wherever it is) with nothing written in the last
/// [`LIVE_IDLE_MS`]. A run whose `CARGO_TARGET_DIR` is outside its run directory has no build
/// folder of its own in it, so even a single idle one there is a spare.
pub fn live_cap(run_dir: &Path, own: &Path, now: u64) -> Vec<PathBuf> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let own = canon(own);
    cargo_build_dirs(run_dir)
        .into_iter()
        .filter(|d| canon(d) != own)
        .filter(|d| !touched_within(d, now, LIVE_IDLE_MS))
        .collect()
}

// ---- THE ORPHAN SWEEP ----------------------------------------------------------------

/// What the orphan sweep is given: the roots to scan, who the bridge is, the clock, the age, and
/// the check that no running agent has a folder open.
pub struct Sweep<'a> {
    pub roots: &'a [PathBuf],
    /// The bridge's uid: only its own folders are touched.
    pub uid: u32,
    pub now: u64,
    pub min_age_ms: u64,
    /// `Some(true)` when a running run's agent has something under the path open, `Some(false)`
    /// when none has, `None` when that could not be checked (the folder is then kept).
    pub in_use: &'a dyn Fn(&Path) -> Option<bool>,
}

/// Why a direct child of a sweep root is kept, or `None` when it goes.
pub fn sweep_keeps(child: &Path, s: &Sweep) -> Option<&'static str> {
    let Ok(meta) = std::fs::symlink_metadata(child) else {
        return Some("gone");
    };
    if !meta.is_dir() {
        return Some("not a directory");
    }
    if meta.uid() != s.uid {
        return Some("owned by another user");
    }
    if !is_cargo_build_dir(child) && !children(child).iter().any(|c| is_cargo_build_dir(c)) {
        return Some("not a cargo build folder");
    }
    if is_git_checkout(child) || children(child).iter().any(|c| is_git_checkout(c)) {
        return Some("holds a git checkout");
    }
    if touched_within(child, s.now, s.min_age_ms) {
        return Some("written recently");
    }
    match (s.in_use)(child) {
        Some(false) => None,
        Some(true) => Some("open in a running run"),
        None => Some("could not check whether a running run has it open"),
    }
}

/// The orphan sweep: of every direct child of each root that [`sweep_keeps`] lets go, only the
/// build output goes: the child itself when it is a cargo build folder, else its cargo build
/// folders and nothing beside them (a scratch project's `src/` stays, and so does any git
/// checkout at any depth, [`remove_sparing_git`]). A child left empty goes too. Each removal is
/// logged with its size. What was removed (the child), with the bytes freed under it.
pub fn orphan_sweep(s: &Sweep) -> Vec<(PathBuf, u64)> {
    let mut removed = Vec::new();
    for root in s.roots {
        for child in children(root) {
            if sweep_keeps(&child, s).is_some() {
                continue;
            }
            let targets: Vec<PathBuf> = if is_cargo_build_dir(&child) {
                vec![child.clone()]
            } else {
                children(&child)
                    .into_iter()
                    .filter(|c| is_cargo_build_dir(c))
                    .collect()
            };
            let bytes = remove_all(&targets);
            if child.exists() && !holds_files(&child) && !holds_git(&child, 0) {
                let _ = sys::remove_tree(&child);
            }
            if bytes == 0 && child.exists() {
                eprintln!(
                    "jesse-bridge: hostrun ORPHAN SWEEP could not remove the build output in {}",
                    child.display()
                );
                continue;
            }
            eprintln!(
                "jesse-bridge: hostrun ORPHAN SWEEP removed the build output in {} ({})",
                child.display(),
                size(bytes)
            );
            removed.push((child, bytes));
        }
    }
    removed
}

/// Every path the processes of the groups `pgids` hold open (cwd included), by `lsof -g`.
/// `Some(empty)` with no groups. `None` when `lsof` could not say.
pub fn open_paths(cmd: &dyn Commands, pgids: &[i32]) -> Option<Vec<PathBuf>> {
    if pgids.is_empty() {
        return Some(Vec::new());
    }
    let groups: Vec<String> = pgids.iter().map(|p| p.to_string()).collect();
    let sel = format!("-g{}", groups.join(","));
    let out = cmd
        .run("lsof", &["-w", "-n", "-P", "-Fn", &sel], LSOF_TIMEOUT)
        .ok()?;
    // lsof exits 1 when some group has no process left; what it printed for the rest stands.
    if !out.ok() && out.stdout.trim().is_empty() {
        return None;
    }
    Some(
        out.stdout
            .lines()
            .filter_map(|l| l.strip_prefix('n'))
            .filter(|p| p.starts_with('/'))
            .map(PathBuf::from)
            .collect(),
    )
}

/// The default sweep roots: [`SYSTEM_TMP`] and the bridge user's own `$TMPDIR` (when it is
/// another folder).
pub fn default_sweep_roots(user_tmp: Option<PathBuf>) -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from(SYSTEM_TMP)];
    if let Some(t) = user_tmp.filter(|t| !t.as_os_str().is_empty()) {
        let t = std::fs::canonicalize(&t).unwrap_or(t);
        if !v.contains(&t) {
            v.push(t);
        }
    }
    v
}

// ---- DOCKER --------------------------------------------------------------------------

/// What a Docker prune did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockerPrune {
    /// Why nothing ran, when nothing did.
    pub skipped: Option<String>,
    /// Each prune run (`container prune`, ...) and the bytes it reported reclaimed.
    pub steps: Vec<(String, u64)>,
}

impl DockerPrune {
    pub fn reclaimed(&self) -> u64 {
        self.steps.iter().map(|(_, b)| *b).sum()
    }
}

/// The server's major version from `docker version --format '{{.Server.Version}}'` (`27.3.1`,
/// `20.10.24`).
pub fn docker_major(v: &str) -> Option<u32> {
    v.trim().split('.').next()?.trim().parse().ok()
}

/// The bytes of a `Total reclaimed space: 1.2GB` line in `out`; 0 when there is none.
pub fn reclaimed_bytes(out: &str) -> u64 {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("Total reclaimed space:"))
        .filter_map(|v| parse_docker_size(v.trim()))
        .sum()
}

/// A size as Docker prints it (`0B`, `512kB`, `1.2GB`, `3.5 GiB`): decimal units, and binary
/// ones when it says so.
pub fn parse_docker_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mul: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        "pb" => 1e15,
        "kib" => 1024.0,
        "mib" => 1024f64.powi(2),
        "gib" => 1024f64.powi(3),
        "tib" => 1024f64.powi(4),
        "pib" => 1024f64.powi(5),
        _ => return None,
    };
    Some((n * mul) as u64)
}

/// The Docker prune, safe categories only: nothing without `docker` on `PATH` and a `docker
/// info` that answers in time; then [`DOCKER_CONTAINER_PRUNE`], [`DOCKER_VOLUME_PRUNE`] (only on
/// a server of [`DOCKER_VOLUME_PRUNE_MIN_MAJOR`] or later, where it leaves named volumes alone),
/// [`DOCKER_IMAGE_PRUNE`] and [`DOCKER_BUILDER_PRUNE`], each `Total reclaimed space:` logged.
pub fn docker_prune(cmd: &dyn Commands) -> DockerPrune {
    let mut r = DockerPrune::default();
    if !cmd.on_path("docker") {
        r.skipped = Some("docker is not on PATH".into());
        return r;
    }
    match cmd.run("docker", &["info"], DOCKER_INFO_TIMEOUT) {
        Ok(o) if o.ok() => {}
        Ok(o) => {
            r.skipped = Some(format!("docker info failed: {}", o.stderr.trim()));
            eprintln!("jesse-bridge: hostrun DOCKER PRUNE skipped: docker info failed");
            return r;
        }
        Err(e) => {
            eprintln!("jesse-bridge: hostrun DOCKER PRUNE skipped: {e}");
            r.skipped = Some(e);
            return r;
        }
    }
    let major = cmd
        .run(
            "docker",
            &["version", "--format", "{{.Server.Version}}"],
            DOCKER_INFO_TIMEOUT,
        )
        .ok()
        .filter(CmdOut::ok)
        .and_then(|o| docker_major(&o.stdout));
    let volumes = major.is_some_and(|m| m >= DOCKER_VOLUME_PRUNE_MIN_MAJOR);
    let mut steps: Vec<&[&str]> = vec![&DOCKER_CONTAINER_PRUNE];
    if volumes {
        steps.push(&DOCKER_VOLUME_PRUNE);
    } else {
        eprintln!(
            "jesse-bridge: hostrun DOCKER PRUNE volume prune skipped: server version {} is older \
             than {DOCKER_VOLUME_PRUNE_MIN_MAJOR}, where it would remove named volumes too",
            major.map_or("unknown".to_string(), |m| m.to_string())
        );
    }
    steps.push(&DOCKER_IMAGE_PRUNE);
    steps.push(&DOCKER_BUILDER_PRUNE);
    for args in steps {
        let what = format!("{} prune", args[0]);
        match cmd.run("docker", args, DOCKER_PRUNE_TIMEOUT) {
            Ok(o) if o.ok() => {
                let b = reclaimed_bytes(&o.stdout);
                eprintln!(
                    "jesse-bridge: hostrun DOCKER PRUNE {what}: reclaimed {}",
                    size(b)
                );
                r.steps.push((what, b));
            }
            Ok(o) => eprintln!(
                "jesse-bridge: hostrun DOCKER PRUNE {what} failed: {}",
                o.stderr.trim()
            ),
            Err(e) => eprintln!("jesse-bridge: hostrun DOCKER PRUNE {what}: {e}"),
        }
    }
    r
}

/// When the last Docker prune ran (ms), from `<root>/`[`DOCKER_STAMP`].
pub fn docker_stamp(root: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(root.join(DOCKER_STAMP)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["pruned_at_ms"].as_u64()
}

/// Record that a Docker prune ran at `now`.
pub fn write_docker_stamp(root: &Path, now: u64) {
    let body = serde_json::json!({ "pruned_at_ms": now, "pruned_at": super::rfc(now) });
    let _ = std::fs::create_dir_all(root);
    let _ = crate::write_atomic(&root.join(DOCKER_STAMP), body.to_string().as_bytes());
}
