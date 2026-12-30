//! The `qmd` stand-in every eval test starts. ONE FILE, TWO KINDS OF TEST: the crate's unit
//! tests reach it as `crate::fake_qmd`, and `tests/integration.rs` includes this same file
//! with `#[path]`, so the stress test there exercises the helper the unit tests use. Both
//! crate roots also include the bridge's `executable.rs` as `crate::executable`.

use std::path::{Path, PathBuf};

/// Write a `qmd` stand-in in `dir` that prints `canned` for any search, succeeds on
/// `--version`, and TOUCHES `dir/was-run` so a caller can prove the binary was reached.
/// Returns its path.
///
/// Never opened for writing in this process, so it cannot be "busy" when started: see
/// `bridge/src/testutil/executable.rs`.
///
/// `/bin/sh`, and nothing in it needs an escape: the JSON is written to its own file and the
/// script `cat`s it. CI's `/bin/sh` is dash, where a `printf '\xNN'` a bash author would
/// reach for silently emits the literal text.
pub fn fake_qmd(dir: &Path, canned: &str) -> PathBuf {
    let json = dir.join("hits.json");
    std::fs::write(&json, canned).unwrap();
    crate::executable::write_executable(
        &dir.join("qmd"),
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'qmd 0.0.0-fake'; exit 0; fi\n\
             : > {marker}\ncat {json}\n",
            marker = dir.join("was-run").display(),
            json = json.display(),
        ),
    )
}
