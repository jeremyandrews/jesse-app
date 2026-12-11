//! `attach_file` — return a file that ALREADY EXISTS in the vault to the phone, as a real
//! attachment, with one tool call (0.251.0).
//!
//! # The defect this removes
//!
//! The artifact channel ([`crate::artifacts`]) returns whatever a turn leaves in its per-job
//! staging directory, `<cwd>/.jesse-artifacts/<job>/`. The only way into that directory was
//! the agent's own `Write`, and `Write` takes text. A finished PDF already sitting in the
//! vault could not be copied there: the Bash surface has no copy verb (and must not gain
//! one: `Bash(cp:*)` cannot constrain its source or its destination), and `Bash(mv:*)` would
//! move the only copy into a directory that is deleted when the turn ends. On 2026-12-11 a
//! finished four page A4 PDF could not be sent; the turn fell back to reading page images
//! and the user still had no PDF.
//!
//! # The shape
//!
//! One tool on the bridge's own `inbound` server (`mcp__inbound__attach_file`), which COPIES
//! one vault file's bytes into the turn's staging directory. From there the existing sweep,
//! store, sidecar and reply path carry it unchanged. The tool can read only inside the vault
//! working tree the turn already reads, and can write only into the one staging directory
//! the bridge made for this turn: nothing else on disk becomes writable.
//!
//! # How the server learns the turn's staging directory
//!
//! Through [`ARTIFACT_DIR_ENV`], set by the bridge on the turn's child (and, with the gateway
//! on, in the gateway turn's environment overlay) exactly when the turn was granted a staging
//! directory ([`artifact_turn_env`]). The resolved per-turn caps ride along under the same
//! names the bridge's own config reads, so the tool and the sweep cannot quote different
//! numbers. With the variable absent (every `Read` and `Basic` turn, and every turn whose
//! artifact channel degraded to off) the tool is not even listed.
//!
//! # The rules, in the order they are applied
//!
//!   1. The path is resolved against the turn's working directory, then CANONICALIZED: every
//!      symlink is followed first, and only then is the result checked. A link pointing out
//!      of the vault is therefore refused, never followed out. The file is then OPENED
//!      beneath a handle on the vault, one component at a time with no link followed, and the
//!      copy is created beneath a handle on the staging directory, so a path changed in the
//!      meantime fails the call rather than leading outside either.
//!   2. The canonical path must sit inside the vault working tree: the nearest directory at
//!      or above the turn's working directory that holds a `.git`, else the working directory
//!      itself ([`vault_root_of`]).
//!   3. It must not sit inside any `.git` directory, nor inside the staging directory's
//!      parent (`.jesse-artifacts`), and it must be a regular file.
//!   4. Its size, its type and the turn's count and total are checked with the sweep's own
//!      functions and caps ([`sniff_artifact`], [`is_executable`], [`ArtifactCaps`]): a file
//!      the sweep would reject is refused here first, with the same reason in words.

use crate::*;
use std::io::Read as _;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;

/// The variable carrying the turn's staging directory to the `inbound` server.
pub const ARTIFACT_DIR_ENV: &str = "JESSE_ARTIFACT_DIR";
/// The three per-turn cap variables, the same names `Config` reads them from.
pub const ARTIFACT_MAX_FILES_ENV: &str = "JESSE_MAX_ARTIFACTS";
pub const ARTIFACT_MAX_FILE_BYTES_ENV: &str = "JESSE_MAX_ARTIFACT_BYTES";
pub const ARTIFACT_MAX_TOTAL_BYTES_ENV: &str = "JESSE_MAX_ARTIFACTS_TOTAL_BYTES";

/// Whether a variable belongs to ONE turn and must never be filled from the deployment or the
/// bridge's own environment: the staging directory. See `gateway::session::upstream_env`.
pub fn is_turn_owned_env(name: &str) -> bool {
    name == ARTIFACT_DIR_ENV
}

/// The tool's name on the `inbound` server.
pub const ATTACH_FILE_TOOL: &str = "attach_file";

/// The environment the bridge puts on a turn that has a staging directory: the directory
/// and the three resolved caps. Empty for no directory.
pub fn artifact_turn_env(dir: Option<&Path>, caps: &ArtifactCaps) -> Vec<(&'static str, String)> {
    let Some(dir) = dir else {
        return Vec::new();
    };
    vec![
        (ARTIFACT_DIR_ENV, dir.to_string_lossy().into_owned()),
        (ARTIFACT_MAX_FILES_ENV, caps.max_files.to_string()),
        (ARTIFACT_MAX_FILE_BYTES_ENV, caps.max_file_bytes.to_string()),
        (
            ARTIFACT_MAX_TOTAL_BYTES_ENV,
            caps.max_total_bytes.to_string(),
        ),
    ]
}

/// Put [`artifact_turn_env`] on a spawned child whose rendered MCP set loads `inbound`, and
/// REMOVE the staging variable from every other child, so a value in the bridge's own
/// environment can never hand a turn without a staging directory a tool that writes.
pub fn apply_artifact_env(
    cmd: &mut tokio::process::Command,
    cfg: &Config,
    mcp_config: &str,
    dir: Option<&Path>,
) {
    let loads_inbound = crate::gateway::config_server_names(mcp_config)
        .iter()
        .any(|n| n == "inbound");
    let env = if loads_inbound {
        artifact_turn_env(dir, &ArtifactCaps::from_cfg(cfg))
    } else {
        Vec::new()
    };
    // Removed only when the bridge's own environment holds it, so an ordinary child's
    // environment is exactly what it was before this tool existed.
    if env.is_empty() && std::env::var_os(ARTIFACT_DIR_ENV).is_some() {
        cmd.env_remove(ARTIFACT_DIR_ENV);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
}

/// Where one turn's `attach_file` reads from and writes to.
///
/// THE TWO DIRECTORY HANDLES ARE THE BOUNDARY, not the pathnames. The vault working tree and
/// the staging directory both sit in a tree the turn can write, so any of their components
/// could be renamed or replaced by a symlink while the server runs. Every source is therefore
/// opened by walking down from `root_dir` one component at a time with `O_NOFOLLOW`, and every
/// copy is created relative to `staging_dir`: a swapped path can make a call fail, never make
/// it read or write outside.
#[derive(Debug, Clone)]
pub struct AttachTarget {
    /// The canonical per-job staging directory.
    pub staging: PathBuf,
    /// The canonical `.jesse-artifacts` directory above it: never a source.
    pub staging_parent: PathBuf,
    /// The turn's canonical working directory: what a relative path is resolved against.
    pub cwd: PathBuf,
    /// The canonical vault working tree: every source must be inside it.
    pub root: PathBuf,
    pub caps: ArtifactCaps,
    root_dir: Arc<OwnedFd>,
    staging_dir: Arc<OwnedFd>,
}

impl AttachTarget {
    /// Derive the target from the staging directory the bridge made,
    /// `<cwd>/.jesse-artifacts/<job>`. Refuses anything not of that shape.
    pub fn new(staging: &Path, caps: ArtifactCaps) -> Result<Self, String> {
        let staging = staging
            .canonicalize()
            .map_err(|e| format!("the staging directory is not there ({e})"))?;
        if !staging.is_dir() {
            return Err("the staging directory is not a directory".to_string());
        }
        let parent = staging
            .parent()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some(STAGING_DIR_NAME))
            .ok_or_else(|| format!("the staging directory is not inside {STAGING_DIR_NAME}"))?
            .to_path_buf();
        let cwd = parent
            .parent()
            .ok_or_else(|| "the staging directory has no working directory".to_string())?
            .to_path_buf();
        let root = vault_root_of(&cwd);
        let root_dir =
            open_dir(&root).map_err(|e| format!("the vault could not be opened ({e})"))?;
        let rel = staging
            .strip_prefix(&root)
            .map_err(|_| "the staging directory is outside the vault".to_string())?;
        let staging_dir = walk(&root_dir, rel, DIR_FLAGS)
            .map_err(|e| format!("the staging directory could not be opened ({e})"))?;
        Ok(AttachTarget {
            staging,
            staging_parent: parent,
            cwd,
            root,
            caps,
            root_dir: Arc::new(root_dir),
            staging_dir: Arc::new(staging_dir),
        })
    }

    /// From [`ARTIFACT_DIR_ENV`] and the cap variables. `None` when this turn has no staging
    /// directory (or the one named is unusable): the tool is then not offered at all.
    pub fn from_env() -> Option<Self> {
        let dir = std::env::var(ARTIFACT_DIR_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())?;
        let dir = PathBuf::from(dir);
        if !dir.is_absolute() {
            return None;
        }
        let caps = ArtifactCaps {
            max_files: env_cap(ARTIFACT_MAX_FILES_ENV, DEFAULT_MAX_ARTIFACTS),
            max_file_bytes: env_cap(ARTIFACT_MAX_FILE_BYTES_ENV, DEFAULT_MAX_ARTIFACT_BYTES),
            max_total_bytes: env_cap(
                ARTIFACT_MAX_TOTAL_BYTES_ENV,
                DEFAULT_MAX_ARTIFACTS_TOTAL_BYTES,
            ),
        };
        match AttachTarget::new(&dir, caps) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("jesse-inbound-mcp: attach_file is off for this turn: {e}");
                None
            }
        }
    }
}

fn env_cap<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

// ---- Handle-relative file operations -------------------------------------------------------

const DIR_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
/// A source or a staged file: never a symlink, and `O_NONBLOCK` so a FIFO swapped in for a
/// file cannot stall the server in `open`.
const FILE_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;

fn c_name(s: &std::ffi::OsStr) -> std::io::Result<std::ffi::CString> {
    std::ffi::CString::new(s.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "a NUL in the path"))
}

fn fd_result(fd: libc::c_int) -> std::io::Result<OwnedFd> {
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        // SAFETY: `fd` was just returned by the kernel and is owned by nobody else.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

/// Open a directory by absolute path, refusing a symlink as its last component.
fn open_dir(p: &Path) -> std::io::Result<OwnedFd> {
    let c = c_name(p.as_os_str())?;
    // SAFETY: `c` is a valid NUL-terminated string for the duration of the call.
    fd_result(unsafe { libc::open(c.as_ptr(), DIR_FLAGS) })
}

fn openat(
    dir: &OwnedFd,
    name: &std::ffi::OsStr,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> std::io::Result<OwnedFd> {
    let c = c_name(name)?;
    // SAFETY: `dir` is an open descriptor and `c` a valid NUL-terminated string.
    fd_result(unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags, mode) })
}

/// Open `rel` beneath `dir`, one component at a time, every intermediate one a real directory
/// and none of them a symlink; the last is opened with `last_flags`. A `..`, a root or a `.`
/// component is refused: `rel` is a canonical path made relative, so it has none.
pub(crate) fn walk(dir: &OwnedFd, rel: &Path, last_flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let parts: Vec<&std::ffi::OsStr> = rel
        .components()
        .map(|c| match c {
            std::path::Component::Normal(n) => Ok(n),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a plain relative path",
            )),
        })
        .collect::<Result<_, _>>()?;
    let Some((last, dirs)) = parts.split_last() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "an empty path",
        ));
    };
    let mut held: Option<OwnedFd> = None;
    for d in dirs {
        let next = openat(held.as_ref().unwrap_or(dir), d, DIR_FLAGS, 0)?;
        held = Some(next);
    }
    openat(held.as_ref().unwrap_or(dir), last, last_flags, 0)
}

/// The vault working tree a turn's working directory sits in: the nearest directory at or
/// above `cwd` that holds a `.git`, else `cwd` itself. Canonical when `cwd` is.
pub fn vault_root_of(cwd: &Path) -> PathBuf {
    let mut at = Some(cwd);
    while let Some(dir) = at {
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        at = dir.parent();
    }
    cwd.to_path_buf()
}

/// Resolve a requested path to the canonical source file, or refuse it in words. The path is
/// used exactly as given: surrounding spaces are part of a filename.
pub fn resolve_source(t: &AttachTarget, requested: &str) -> Result<PathBuf, String> {
    if requested.trim().is_empty() {
        return Err("no path was given".to_string());
    }
    if requested.contains('\0') {
        return Err("the path is not a valid path".to_string());
    }
    let raw = Path::new(requested);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        t.cwd.join(raw)
    };
    // CANONICALIZE FIRST: every symlink is resolved here, so the checks below see where the
    // path really leads, never where it appears to.
    let canonical = joined
        .canonicalize()
        .map_err(|e| format!("{requested} could not be found ({e})"))?;
    let inside = canonical.strip_prefix(&t.root).map_err(|_| {
        format!("{requested} is outside the vault, and only a vault file can be attached")
    })?;
    if inside.components().any(|c| c.as_os_str() == ".git") {
        return Err(format!(
            "{requested} is inside a .git directory, which is never attached"
        ));
    }
    if canonical.starts_with(&t.staging_parent) {
        return Err(format!(
            "{requested} is already in the artifact staging directory: it is returned with \
             your reply without attaching it"
        ));
    }
    let md = std::fs::metadata(&canonical)
        .map_err(|e| format!("{requested} could not be read ({e})"))?;
    if !md.is_file() {
        return Err(format!(
            "{requested} is not a regular file (a directory or a device cannot be attached)"
        ));
    }
    Ok(canonical)
}

/// What the sweep would return from the files already staged: the count and total size of
/// those it accepts. A file of a type the channel does not carry is skipped, as the sweep
/// skips it, and so is one over the per-file cap. Each is opened through the staging handle,
/// never by following a link.
pub fn staged_usage(t: &AttachTarget) -> (usize, u64) {
    let Ok(rd) = std::fs::read_dir(&t.staging) else {
        return (0, 0);
    };
    let mut names: Vec<std::ffi::OsString> = rd.flatten().map(|e| e.file_name()).collect();
    names.sort();
    let mut n = 0;
    let mut total = 0;
    for name in names {
        let Ok(fd) = openat(&t.staging_dir, &name, FILE_FLAGS, 0) else {
            continue;
        };
        let file = std::fs::File::from(fd);
        let Ok(md) = file.metadata() else { continue };
        if !md.is_file() || md.len() > t.caps.max_file_bytes {
            continue;
        }
        let mut bytes = Vec::new();
        if file
            .take(t.caps.max_file_bytes)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        if sniff_artifact(&bytes, &name.to_string_lossy()).is_some() {
            n += 1;
            total += bytes.len() as u64;
        }
    }
    (n, total)
}

/// The size and turn-budget rules, before any byte is read. `len` is the source's size and
/// `(count, total)` what is already staged. The wording is the sweep's.
pub fn check_budget(
    name: &str,
    len: u64,
    staged: (usize, u64),
    caps: &ArtifactCaps,
) -> Result<(), String> {
    let (count, total) = staged;
    if count >= caps.max_files {
        return Err(format!(
            "{name} was not attached: this turn already has {count} file(s) to return, and a \
             turn returns at most {}",
            caps.max_files
        ));
    }
    if len > caps.max_file_bytes {
        return Err(format!(
            "{name} was not attached: it is {} MB and the per-file limit is {} MB",
            len / (1024 * 1024),
            caps.max_file_bytes / (1024 * 1024),
        ));
    }
    if total.saturating_add(len) > caps.max_total_bytes {
        return Err(format!(
            "{name} was not attached: it would take this turn past the {} MB total",
            caps.max_total_bytes / (1024 * 1024),
        ));
    }
    Ok(())
}

/// The type rule, on the bytes: the sweep's own sniff, with an executable named as one.
/// Returns the MIME the sweep will record.
pub fn check_type(name: &str, bytes: &[u8]) -> Result<&'static str, String> {
    if is_executable(bytes) {
        return Err(format!(
            "{name} was not attached: it is a program (Mach-O, ELF or a #! script), and the \
             channel never carries one"
        ));
    }
    sniff_artifact(bytes, name)
        .map(|(mime, _)| mime)
        .ok_or_else(|| {
            format!("{name} was not attached: the channel does not carry that kind of file")
        })
}

/// The filename the phone shows. A requested `name` must be a plain filename; with none, the
/// source's own name. Never a path: it becomes a file directly inside the staging directory.
pub fn display_name(requested: Option<&str>, source: &Path) -> Result<String, String> {
    if let Some(name) = requested.map(str::trim).filter(|n| !n.is_empty()) {
        let plain = !name.contains('/')
            && !name.contains('\\')
            && !name.starts_with('.')
            && !name.chars().any(char::is_control)
            && name.len() <= 200;
        if !plain {
            return Err(format!(
                "{name:?} is not a plain filename: give a name like report.pdf, with no \
                 directory and no leading dot"
            ));
        }
        return Ok(name.to_string());
    }
    let base: String = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .trim_start_matches('.')
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    Ok(if base.is_empty() {
        "file".to_string()
    } else {
        base
    })
}

/// The `i`th candidate staged name for `name`: `name`, then `stem (2).ext`, `stem (3).ext`, …
fn candidate_name(name: &str, i: usize) -> String {
    if i < 2 {
        return name.to_string();
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    match p.extension().and_then(|e| e.to_str()) {
        Some(e) => format!("{stem} ({i}).{e}"),
        None => format!("{stem} ({i})"),
    }
}

/// Create a new file in the staging directory, under the first free candidate name, and
/// write `bytes` to it. The name is claimed by an exclusive create through the staging
/// handle, so an existing entry (a file, or a link, dangling or not) is never opened,
/// replaced or removed; only a file this call created is ever cleaned up.
fn stage_copy(t: &AttachTarget, name: &str, bytes: &[u8]) -> Result<String, String> {
    const FLAGS: libc::c_int =
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    for i in 1..=1000 {
        let candidate = candidate_name(name, i);
        let os = std::ffi::OsStr::new(&candidate);
        let fd = match openat(&t.staging_dir, os, FLAGS, 0o600) {
            Ok(fd) => fd,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "{name} could not be attached: the copy could not be created ({e})"
                ))
            }
        };
        let mut f = std::fs::File::from(fd);
        if let Err(e) = f.write_all(bytes) {
            drop(f);
            if let Ok(c) = c_name(os) {
                // SAFETY: the handle is open and `c` is a valid NUL-terminated string. The
                // entry is the one this call just created.
                unsafe { libc::unlinkat(t.staging_dir.as_raw_fd(), c.as_ptr(), 0) };
            }
            return Err(format!(
                "{name} could not be attached: the copy could not be written ({e})"
            ));
        }
        return Ok(candidate);
    }
    Err(format!(
        "{name} could not be attached: every name for it is already taken"
    ))
}

/// Run one `attach_file` call: resolve, check, copy. Returns the result body.
pub fn attach_file(t: &AttachTarget, args: &Value) -> Result<Value, String> {
    let requested = args
        .get("path")
        .and_then(|p| p.as_str())
        .ok_or_else(|| "attach_file needs a `path`".to_string())?;
    let source = resolve_source(t, requested)?;
    let name = display_name(args.get("name").and_then(|n| n.as_str()), &source)?;

    // Open it beneath the vault handle, component by component, never through a link: a
    // path changed since it was checked fails here rather than leading out of the vault.
    let rel = source
        .strip_prefix(&t.root)
        .map_err(|_| format!("{requested} is outside the vault"))?;
    let file = walk(&t.root_dir, rel, FILE_FLAGS)
        .map(std::fs::File::from)
        .map_err(|e| {
            format!(
                "{requested} changed while it was being attached, or leads out of the vault ({e})"
            )
        })?;
    let opened = file
        .metadata()
        .map_err(|e| format!("{requested} could not be read ({e})"))?;
    if !opened.is_file() {
        return Err(format!("{requested} is not a regular file"));
    }

    let usage = staged_usage(t);
    check_budget(&name, opened.len(), usage, &t.caps)?;
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    file.take(t.caps.max_file_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{requested} could not be read ({e})"))?;
    // Re-checked on what was actually read: a file that grew after the stat.
    check_budget(&name, bytes.len() as u64, usage, &t.caps)?;
    let mime = check_type(&name, &bytes)?;

    let staged_name = stage_copy(t, &name, &bytes)?;
    Ok(json!({
        "attached": staged_name,
        "source": requested,
        "mime": mime,
        "bytes": bytes.len(),
        "note": "The file is returned to the user with your reply. Do not write or rewrite it.",
    }))
}

/// The tool's description, as `tools/list` advertises it.
pub fn attach_file_description() -> &'static str {
    "Return a file that ALREADY EXISTS in the vault to the user as a real attachment on your \
     reply: a PDF, an image, a CSV, any accepted type. Copies the file's exact bytes; nothing \
     is rewritten. Takes `path` (relative to the working directory, or absolute) and an \
     optional `name`, the filename the user sees. Only a regular file inside the vault can \
     be attached (never one inside .git), and the same type and size limits apply as for a \
     file you write. If it is refused, the reason is in the error: nothing was attached."
}

/// The tool's input schema.
pub fn attach_file_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {"type": "string", "description": "The vault file to attach: relative to the working directory, or absolute."},
            "name": {"type": "string", "description": "Optional: the filename the user sees, e.g. report.pdf. Defaults to the file's own name."}
        },
        "required": ["path"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vault (with a `.git`) holding a working directory with a staging directory in it,
    /// plus a directory OUTSIDE the vault. Returns (scratch, target).
    fn fixture(caps: ArtifactCaps) -> (PathBuf, AttachTarget) {
        let scratch = std::env::temp_dir().join(format!("jesse-attach-{}", random_hex()));
        let vault = scratch.join("jesse");
        std::fs::create_dir_all(vault.join(".git")).unwrap();
        std::fs::write(vault.join(".git/config"), "[core]\n").unwrap();
        std::fs::create_dir_all(vault.join("vault/Docs")).unwrap();
        std::fs::create_dir_all(vault.join("Code/app")).unwrap();
        std::fs::create_dir_all(scratch.join("outside")).unwrap();
        let staging = StagingDir::create(&vault, "job1").unwrap();
        let path = staging.path.clone();
        // Keep the directory: the guard's Drop would remove it at the end of this function.
        std::mem::forget(staging);
        (scratch, AttachTarget::new(&path, caps).unwrap())
    }

    fn caps() -> ArtifactCaps {
        ArtifactCaps {
            max_files: 10,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 2 * 1024 * 1024,
        }
    }

    fn pdf() -> Vec<u8> {
        let mut b = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n1 0 obj<<>>endobj\n".to_vec();
        b.extend((0..=255u8).cycle().take(4096));
        b.extend_from_slice(b"\n%%EOF\n");
        b
    }

    #[test]
    fn the_target_is_the_staging_dir_its_working_dir_and_the_git_tree_above() {
        let (scratch, t) = fixture(caps());
        let vault = scratch.join("jesse").canonicalize().unwrap();
        assert_eq!(t.root, vault);
        assert_eq!(t.cwd, vault);
        assert!(t.staging.ends_with(".jesse-artifacts/job1"));
        // A working directory BELOW the git root (the vault's notes folder) still reads the
        // whole tree.
        assert_eq!(vault_root_of(&vault.join("vault")), vault);
        // A staging path not of the bridge's shape is refused.
        assert!(AttachTarget::new(&vault.join("vault"), caps()).is_err());
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_pdf_inside_the_vault_is_copied_byte_for_byte() {
        let (scratch, t) = fixture(caps());
        let src = scratch.join("jesse/vault/Docs/report.pdf");
        std::fs::write(&src, pdf()).unwrap();
        let out = attach_file(&t, &json!({"path": "vault/Docs/report.pdf"})).unwrap();
        assert_eq!(out["attached"], "report.pdf");
        assert_eq!(out["mime"], "application/pdf");
        let copied = std::fs::read(t.staging.join("report.pdf")).unwrap();
        assert_eq!(copied, pdf(), "byte identical");
        assert_eq!(
            sha256_hex(&copied),
            sha256_hex(&std::fs::read(&src).unwrap())
        );
        // The source is untouched.
        assert!(src.exists());
        // An absolute path and a display name work too, and a second copy does not clobber
        // the first.
        let out = attach_file(
            &t,
            &json!({"path": src.to_string_lossy(), "name": "report.pdf"}),
        )
        .unwrap();
        assert_eq!(out["attached"], "report (2).pdf");
        // A `Code/` checkout under the vault is inside it.
        std::fs::write(scratch.join("jesse/Code/app/data.csv"), "a,b\n1,2\n").unwrap();
        let out = attach_file(&t, &json!({"path": "Code/app/data.csv", "name": "d.csv"})).unwrap();
        assert_eq!(out["mime"], "text/csv");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_dot_dot_escape_is_refused() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("outside/secret.pdf"), pdf()).unwrap();
        let err = attach_file(&t, &json!({"path": "../outside/secret.pdf"})).unwrap_err();
        assert!(err.contains("outside the vault"), "{err}");
        let err = attach_file(
            &t,
            &json!({"path": scratch.join("outside/secret.pdf").to_string_lossy()}),
        )
        .unwrap_err();
        assert!(err.contains("outside the vault"), "{err}");
        assert_eq!(staged_usage(&t).0, 0);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_symlink_pointing_outside_is_refused_not_followed() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("outside/secret.pdf"), pdf()).unwrap();
        std::os::unix::fs::symlink(
            scratch.join("outside/secret.pdf"),
            scratch.join("jesse/vault/Docs/link.pdf"),
        )
        .unwrap();
        std::os::unix::fs::symlink(scratch.join("outside"), scratch.join("jesse/vault/out"))
            .unwrap();
        for p in ["vault/Docs/link.pdf", "vault/out/secret.pdf"] {
            let err = attach_file(&t, &json!({"path": p})).unwrap_err();
            assert!(err.contains("outside the vault"), "{p}: {err}");
        }
        assert_eq!(staged_usage(&t).0, 0);
        // A link that stays INSIDE the vault is fine: it resolves to a vault file.
        std::fs::write(scratch.join("jesse/vault/Docs/real.pdf"), pdf()).unwrap();
        std::os::unix::fs::symlink(
            scratch.join("jesse/vault/Docs/real.pdf"),
            scratch.join("jesse/vault/inner.pdf"),
        )
        .unwrap();
        assert!(attach_file(&t, &json!({"path": "vault/inner.pdf"})).is_ok());
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn anything_inside_git_is_refused() {
        let (scratch, t) = fixture(caps());
        let err = attach_file(&t, &json!({"path": ".git/config"})).unwrap_err();
        assert!(err.contains(".git"), "{err}");
        // A nested checkout's .git is refused too.
        std::fs::create_dir_all(scratch.join("jesse/Code/app/.git")).unwrap();
        std::fs::write(scratch.join("jesse/Code/app/.git/HEAD"), "ref: x\n").unwrap();
        let err = attach_file(&t, &json!({"path": "Code/app/.git/HEAD"})).unwrap_err();
        assert!(err.contains(".git"), "{err}");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_directory_and_the_staging_dir_itself_are_refused() {
        let (scratch, t) = fixture(caps());
        let err = attach_file(&t, &json!({"path": "vault/Docs"})).unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
        std::fs::write(t.staging.join("mine.txt"), "x").unwrap();
        let err = attach_file(&t, &json!({"path": ".jesse-artifacts/job1/mine.txt"})).unwrap_err();
        assert!(err.contains("staging"), "{err}");
        let err = attach_file(&t, &json!({"path": "vault/missing.pdf"})).unwrap_err();
        assert!(err.contains("could not be found"), "{err}");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn an_executable_is_refused() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("jesse/vault/run.txt"), "#!/bin/sh\necho hi\n").unwrap();
        std::fs::write(
            scratch.join("jesse/vault/tool.png"),
            [0xCF, 0xFA, 0xED, 0xFE, 0, 0, 0, 0],
        )
        .unwrap();
        for p in ["vault/run.txt", "vault/tool.png"] {
            let err = attach_file(&t, &json!({"path": p})).unwrap_err();
            assert!(err.contains("program"), "{p}: {err}");
        }
        // An unsupported binary is refused in the sweep's words.
        std::fs::write(scratch.join("jesse/vault/blob.bin"), [0u8, 1, 2, 3, 255]).unwrap();
        let err = attach_file(&t, &json!({"path": "vault/blob.bin"})).unwrap_err();
        assert!(err.contains("does not carry that kind of file"), "{err}");
        assert_eq!(staged_usage(&t).0, 0);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn over_the_per_file_cap_is_refused() {
        let (scratch, t) = fixture(ArtifactCaps {
            max_files: 10,
            max_file_bytes: 1024,
            max_total_bytes: 1024 * 1024,
        });
        std::fs::write(scratch.join("jesse/vault/big.pdf"), pdf()).unwrap();
        let err = attach_file(&t, &json!({"path": "vault/big.pdf"})).unwrap_err();
        assert!(err.contains("per-file limit"), "{err}");
        assert_eq!(staged_usage(&t).0, 0);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn over_the_turn_count_or_total_is_refused() {
        let (scratch, t) = fixture(ArtifactCaps {
            max_files: 2,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 6000,
        });
        std::fs::write(scratch.join("jesse/vault/a.pdf"), pdf()).unwrap();
        attach_file(&t, &json!({"path": "vault/a.pdf"})).unwrap();
        // A second PDF would take the total past 6000 bytes.
        let err = attach_file(&t, &json!({"path": "vault/a.pdf"})).unwrap_err();
        assert!(err.contains("total"), "{err}");
        // A small file fits the total; then the count is spent.
        std::fs::write(scratch.join("jesse/vault/n.txt"), "note\n").unwrap();
        attach_file(&t, &json!({"path": "vault/n.txt"})).unwrap();
        let err = attach_file(&t, &json!({"path": "vault/n.txt"})).unwrap_err();
        assert!(err.contains("at most 2"), "{err}");
        assert_eq!(staged_usage(&t).0, 2);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_display_name_is_a_plain_filename_or_refused() {
        let src = Path::new("/v/Docs/.hidden.pdf");
        assert_eq!(display_name(None, src).unwrap(), "hidden.pdf");
        assert_eq!(display_name(Some(" "), src).unwrap(), "hidden.pdf");
        assert_eq!(display_name(Some("Q4.pdf"), src).unwrap(), "Q4.pdf");
        for bad in ["../x.pdf", "a/b.pdf", ".env", "x\ny.pdf"] {
            assert!(display_name(Some(bad), src).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_turn_env_names_the_directory_and_the_caps_or_nothing() {
        assert!(artifact_turn_env(None, &caps()).is_empty());
        let env = artifact_turn_env(Some(Path::new("/v/.jesse-artifacts/j")), &caps());
        let names: Vec<&str> = env.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            names,
            [
                ARTIFACT_DIR_ENV,
                ARTIFACT_MAX_FILES_ENV,
                ARTIFACT_MAX_FILE_BYTES_ENV,
                ARTIFACT_MAX_TOTAL_BYTES_ENV
            ]
        );
        assert_eq!(env[0].1, "/v/.jesse-artifacts/j");
        // Every name is in the `inbound` row's environment column, so a Codex child and a
        // gateway spawn forward it.
        let row = crate::mcpservers::row("inbound").unwrap();
        for n in names {
            assert!(row.env.contains(&n), "{n}");
        }
        // The tool is classed as a write, and granted at the write level.
        assert_eq!(
            row.class_of(ATTACH_FILE_TOOL),
            crate::mcpservers::ToolClass::Write
        );
        assert!(DEFAULT_ALLOWED_TOOLS
            .split(',')
            .any(|g| g == format!("mcp__inbound__{ATTACH_FILE_TOOL}")));
    }

    /// The staging directory replaced by a link to somewhere else after the server opened it:
    /// the copy still lands in the directory the bridge made, and nothing is written through
    /// the link.
    #[test]
    fn a_staging_dir_replaced_by_a_link_is_never_written_through() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("jesse/vault/a.pdf"), pdf()).unwrap();
        let moved = t.staging.with_file_name("job1-moved");
        std::fs::rename(&t.staging, &moved).unwrap();
        std::os::unix::fs::symlink(scratch.join("outside"), &t.staging).unwrap();
        let out = attach_file(&t, &json!({"path": "vault/a.pdf"})).unwrap();
        assert_eq!(out["attached"], "a.pdf");
        assert_eq!(
            std::fs::read_dir(scratch.join("outside")).unwrap().count(),
            0,
            "nothing written outside"
        );
        assert_eq!(std::fs::read(moved.join("a.pdf")).unwrap(), pdf());
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The source is opened beneath the vault handle with no link followed, so a directory
    /// swapped for a link between the check and the open fails, and a FIFO is refused at once
    /// rather than blocking the server.
    #[test]
    fn the_source_open_follows_no_link_and_never_blocks_on_a_fifo() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("outside/secret.pdf"), pdf()).unwrap();
        std::os::unix::fs::symlink(scratch.join("outside"), scratch.join("jesse/vault/swapped"))
            .unwrap();
        assert!(walk(
            &t.root_dir,
            Path::new("vault/swapped/secret.pdf"),
            FILE_FLAGS
        )
        .is_err());

        let fifo = scratch.join("jesse/vault/pipe");
        let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // Opened directly (as it would be after a swap), it returns at once and is no file.
        let fd = walk(&t.root_dir, Path::new("vault/pipe"), FILE_FLAGS).unwrap();
        assert!(!std::fs::File::from(fd).metadata().unwrap().is_file());
        let err = attach_file(&t, &json!({"path": "vault/pipe"})).unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A name already taken in staging, even by a dangling link, is skipped and left alone.
    #[test]
    fn an_existing_staging_entry_is_never_replaced_or_removed() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("jesse/vault/a.pdf"), pdf()).unwrap();
        std::os::unix::fs::symlink(scratch.join("outside/nothing"), t.staging.join("a.pdf"))
            .unwrap();
        let out = attach_file(&t, &json!({"path": "vault/a.pdf"})).unwrap();
        assert_eq!(out["attached"], "a (2).pdf");
        assert!(
            t.staging.join("a.pdf").symlink_metadata().is_ok(),
            "the link is kept"
        );
        assert!(
            !scratch.join("outside/nothing").exists(),
            "nothing written through it"
        );
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A staged file the sweep would skip does not use up the turn's count.
    #[test]
    fn an_unsupported_staged_file_does_not_count_against_the_caps() {
        let (scratch, t) = fixture(ArtifactCaps {
            max_files: 1,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 1024 * 1024,
        });
        std::fs::write(t.staging.join("blob.bin"), [0u8, 1, 2, 255]).unwrap();
        std::fs::write(scratch.join("jesse/vault/a.pdf"), pdf()).unwrap();
        assert_eq!(staged_usage(&t), (0, 0));
        attach_file(&t, &json!({"path": "vault/a.pdf"})).unwrap();
        assert_eq!(staged_usage(&t), (1, pdf().len() as u64));
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A path is used exactly as given: a name with a trailing space is its own file.
    #[test]
    fn a_path_with_surrounding_spaces_names_its_own_file() {
        let (scratch, t) = fixture(caps());
        std::fs::write(scratch.join("jesse/vault/r.txt"), "plain\n").unwrap();
        std::fs::write(scratch.join("jesse/vault/r.txt "), "spaced\n").unwrap();
        attach_file(&t, &json!({"path": "vault/r.txt ", "name": "s.txt"})).unwrap();
        assert_eq!(std::fs::read(t.staging.join("s.txt")).unwrap(), b"spaced\n");
        attach_file(&t, &json!({"path": "vault/r.txt", "name": "p.txt"})).unwrap();
        assert_eq!(std::fs::read(t.staging.join("p.txt")).unwrap(), b"plain\n");
        assert!(attach_file(&t, &json!({"path": "  "})).is_err());
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
