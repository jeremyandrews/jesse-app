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
//!      of the vault is therefore refused, never followed out.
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
use std::os::unix::fs::MetadataExt as _;

/// The variable carrying the turn's staging directory to the `inbound` server.
pub const ARTIFACT_DIR_ENV: &str = "JESSE_ARTIFACT_DIR";
/// The three per-turn cap variables, the same names `Config` reads them from.
pub const ARTIFACT_MAX_FILES_ENV: &str = "JESSE_MAX_ARTIFACTS";
pub const ARTIFACT_MAX_FILE_BYTES_ENV: &str = "JESSE_MAX_ARTIFACT_BYTES";
pub const ARTIFACT_MAX_TOTAL_BYTES_ENV: &str = "JESSE_MAX_ARTIFACTS_TOTAL_BYTES";

/// The tool's name on the `inbound` server.
pub const ATTACH_FILE_TOOL: &str = "attach_file";
/// The tool's grant, in `DEFAULT_ALLOWED_TOOLS`.
pub const ATTACH_FILE_GRANT: &str = "mcp__inbound__attach_file";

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
        Ok(AttachTarget {
            staging,
            staging_parent: parent,
            cwd,
            root,
            caps,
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

/// Resolve a requested path to the canonical source file, or refuse it in words.
pub fn resolve_source(t: &AttachTarget, requested: &str) -> Result<PathBuf, String> {
    let requested = requested.trim();
    if requested.is_empty() {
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

/// The staged files already in the turn's staging directory: their count and total size,
/// counted as the sweep counts them (regular files only).
pub fn staged_usage(staging: &Path) -> (usize, u64) {
    let Ok(rd) = std::fs::read_dir(staging) else {
        return (0, 0);
    };
    let mut n = 0;
    let mut total = 0;
    for entry in rd.flatten() {
        if let Ok(md) = entry.path().symlink_metadata() {
            if md.is_file() {
                n += 1;
                total += md.len();
            }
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

/// A name not yet taken in `dir`: `name`, else `stem (2).ext`, `stem (3).ext`, …
fn free_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|e| e.to_str());
    for i in 2.. {
        let candidate = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        if !dir.join(&candidate).exists() {
            return candidate;
        }
    }
    unreachable!("an unbounded counter always finds a free name")
}

/// Run one `attach_file` call: resolve, check, copy. Returns the result body.
pub fn attach_file(t: &AttachTarget, args: &Value) -> Result<Value, String> {
    let requested = args
        .get("path")
        .and_then(|p| p.as_str())
        .ok_or_else(|| "attach_file needs a `path`".to_string())?;
    let source = resolve_source(t, requested)?;
    let name = display_name(args.get("name").and_then(|n| n.as_str()), &source)?;

    // Open, then prove the file opened IS the file checked: the same inode as the canonical
    // path, which is still inside the vault. A path swapped between the check and the open
    // is refused rather than read.
    let file =
        std::fs::File::open(&source).map_err(|e| format!("{requested} could not be read ({e})"))?;
    let opened = file
        .metadata()
        .map_err(|e| format!("{requested} could not be read ({e})"))?;
    let again = resolve_source(t, requested)?;
    let now =
        std::fs::metadata(&again).map_err(|e| format!("{requested} could not be read ({e})"))?;
    if again != source || now.dev() != opened.dev() || now.ino() != opened.ino() {
        return Err(format!(
            "{requested} changed while it was being attached; try again"
        ));
    }
    if !opened.is_file() {
        return Err(format!("{requested} is not a regular file"));
    }

    check_budget(&name, opened.len(), staged_usage(&t.staging), &t.caps)?;
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    file.take(t.caps.max_file_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{requested} could not be read ({e})"))?;
    // Re-checked on what was actually read: a file that grew after the stat.
    check_budget(&name, bytes.len() as u64, staged_usage(&t.staging), &t.caps)?;
    let mime = check_type(&name, &bytes)?;

    let staged_name = free_name(&t.staging, &name);
    let dest = t.staging.join(&staged_name);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&dest)
        .and_then(|mut f| f.write_all(&bytes));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&dest);
        return Err(format!(
            "{name} could not be attached: the copy could not be written ({e})"
        ));
    }
    Ok(json!({
        "attached": staged_name,
        "source": requested,
        "mime": mime,
        "bytes": bytes.len(),
        "sha256": sha256_hex(&bytes),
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
        assert_eq!(out["sha256"], sha256_hex(&pdf()));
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
        assert_eq!(staged_usage(&t.staging).0, 0);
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
        assert_eq!(staged_usage(&t.staging).0, 0);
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
        assert_eq!(staged_usage(&t.staging).0, 0);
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
        assert_eq!(staged_usage(&t.staging).0, 0);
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
        assert_eq!(staged_usage(&t.staging).0, 2);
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
            .any(|g| g == ATTACH_FILE_GRANT));
    }
}
