//! A Studio run's disk is bounded and reclaimed by the bridge (DJ38): one build folder and one
//! temp folder per run, build output removed when the run stops, the live cap, the orphan sweep
//! of the temp folders and the Docker prune. No test touches the real `/private/tmp` or a real
//! `docker`: the roots are scratch folders and the commands a recorder.

use super::*;
use std::time::{Duration, UNIX_EPOCH};

use crate::hostrun::disk::{self, CmdOut, Commands};

const HOUR: u64 = 60 * 60 * 1000;

/// A cargo build folder at `p`, with one object file of `bytes`.
fn cargo_dir(p: &Path, bytes: usize) {
    std::fs::create_dir_all(p.join("debug")).unwrap();
    std::fs::write(
        p.join(disk::CACHEDIR_TAG),
        format!(
            "{}\n# This file is a cache directory tag created by cargo.\n",
            disk::CACHEDIR_SIGNATURE
        ),
    )
    .unwrap();
    std::fs::write(p.join("debug/big.o"), vec![7u8; bytes]).unwrap();
}

/// Set the modification time of the file `p` to `ms`.
fn touch_at(p: &Path, ms: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_millis(ms))
        .unwrap();
}

/// A look at the disk as a command runs.
type Hook = Box<dyn Fn(&[&str]) + Send + Sync>;

/// Every command asked for, and what each answers.
struct FakeCommands {
    calls: Mutex<Vec<Vec<String>>>,
    docker_on_path: bool,
    info_ok: bool,
    version: String,
    /// Run before each answer: a test's look at the disk at that moment.
    hook: Hook,
}

impl FakeCommands {
    fn new(version: &str) -> FakeCommands {
        FakeCommands {
            calls: Mutex::new(Vec::new()),
            docker_on_path: true,
            info_ok: true,
            version: version.to_string(),
            hook: Box::new(|_| {}),
        }
    }
    fn calls(&self) -> Vec<String> {
        lock(&self.calls).iter().map(|c| c.join(" ")).collect()
    }
}

impl Commands for FakeCommands {
    fn run(&self, program: &str, args: &[&str], _timeout: Duration) -> Result<CmdOut, String> {
        let mut c = vec![program.to_string()];
        c.extend(args.iter().map(|a| a.to_string()));
        lock(&self.calls).push(c);
        (self.hook)(args);
        let ok = |stdout: &str| {
            Ok(CmdOut {
                code: Some(0),
                stdout: stdout.to_string(),
                stderr: String::new(),
            })
        };
        match (program, args.first().copied()) {
            ("docker", Some("info")) if self.info_ok => ok("Server Version: x\n"),
            ("docker", Some("info")) => Ok(CmdOut {
                code: Some(1),
                stdout: String::new(),
                stderr: "Cannot connect to the Docker daemon".into(),
            }),
            ("docker", Some("version")) => ok(&format!("{}\n", self.version)),
            ("docker", Some("container")) => {
                ok("Deleted Containers:\nabc\n\nTotal reclaimed space: 1.5kB\n")
            }
            ("docker", Some("volume")) => {
                ok("Deleted Volumes:\nf00\n\nTotal reclaimed space: 2GB\n")
            }
            ("docker", Some("image")) => ok("Total reclaimed space: 0B\n"),
            ("docker", Some("builder")) => ok("ID\tRECLAIMABLE\nTotal reclaimed space:\t3.5GB\n"),
            ("lsof", _) => ok(""),
            _ => Err(format!("unexpected {program} {args:?}")),
        }
    }

    fn on_path(&self, program: &str) -> bool {
        program != "docker" || self.docker_on_path
    }
}

/// The env lines a script dumped (`env > file`).
fn env_of(file: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Run the run's current round through the real runner with an agent that writes its
/// environment to `<run dir>/agent.env`.
fn run_agent_dumping_env(s: &Scratch, dir: &Path) -> BTreeMap<String, String> {
    let agent = s.base.join("agent.sh");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\nenv > {}\ncat > /dev/null\necho ok > \"$JESSE_RUN_REPORT\"\n",
            dir.join("agent.env").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    update_run(dir, |r| r.claude = agent.to_string_lossy().into_owned()).unwrap();
    assert_eq!(runner::run(dir, false), 0);
    env_of(&dir.join("agent.env"))
}

#[tokio::test]
async fn a_spawned_agent_builds_and_scratches_in_its_run_dir_unless_its_prompt_names_its_own() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    // GD5's draft names nothing; a free run's prompt names its own two.
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    let dir = r.svc.settings.run_dir("GD5");
    let env = run_agent_dumping_env(&s, &dir);
    assert_eq!(
        env.get("CARGO_TARGET_DIR").map(String::as_str),
        Some(dir.join("target").to_str().unwrap())
    );
    assert_eq!(
        env.get("TMPDIR").map(String::as_str),
        Some(dir.join("tmp").to_str().unwrap()),
        "the agent's TMPDIR is its run's tmp/, not the runner's own"
    );
    assert!(
        dir.join("tmp").is_dir(),
        "tmp/ is made before the agent starts"
    );
    // The preamble says so.
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert!(prompt.contains(BUILD_DIRS_SENTENCE), "{prompt}");

    // A draft whose front matter names its own: the record keeps them, and so does the agent.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let own_target = s.base.join("own/target");
    let own_tmp = s.base.join("own/tmp");
    let body = format!("Some context.\n\n## PROMPT\n{SECTION}");
    std::fs::write(
        s.notes().join("Projects/drafts/gd5-prompt.md"),
        draft(
            "GD5",
            &format!(
                "{STUDIO}CARGO_TARGET_DIR: {}\nTMPDIR: \"{}\"\n",
                own_target.display(),
                own_tmp.display()
            ),
            &body,
        ),
    )
    .unwrap();
    let t = rig(&s);
    t.svc.start(item("GD5")).await.unwrap();
    let dir2 = t.svc.settings.run_dir("GD5");
    let rec = read_run(&dir2).unwrap();
    assert_eq!(
        rec.agent_env.get("CARGO_TARGET_DIR").map(String::as_str),
        own_target.to_str()
    );
    let env = run_agent_dumping_env(&s, &dir2);
    assert_eq!(
        env.get("CARGO_TARGET_DIR").map(String::as_str),
        own_target.to_str(),
        "the prompt's own build folder is kept"
    );
    assert_eq!(env.get("TMPDIR").map(String::as_str), own_tmp.to_str());
    assert!(own_tmp.is_dir());
}

#[tokio::test]
async fn a_reported_run_loses_its_build_output_and_keeps_its_worktree() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    let dir = r.svc.settings.run_dir("GD5");
    cargo_dir(&dir.join("target"), 64 * 1024);
    cargo_dir(&dir.join("target-a"), 64 * 1024);
    std::fs::write(dir.join("tmp/scratch.txt"), "x").unwrap();
    // A cargo build folder three levels down, outside any worktree.
    let nested = dir.join("extra/tools/build");
    cargo_dir(&nested, 32 * 1024);
    // In the worktree: its source stays, and a target/ git does not ignore is work, not output.
    let wt = dir.join(WORKTREE_DIR);
    std::fs::write(wt.join("src.rs"), "fn main() {}\n").unwrap();
    cargo_dir(&wt.join("target"), 1024);
    finish_round(&r, "GD5", 0, Some("Done.\n"), "");
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    assert!(!dir.join("target").exists(), "target/ goes");
    assert!(!dir.join("target-a").exists(), "target-a/ goes");
    assert!(!dir.join("tmp").exists(), "tmp/ goes");
    assert!(!nested.exists(), "a nested cargo build folder goes");
    assert!(
        dir.join("extra/tools").is_dir(),
        "only the build folder of it"
    );
    assert!(wt.join("README.md").is_file() && wt.join("src.rs").is_file());
    assert!(
        wt.join("target/debug/big.o").is_file(),
        "a target/ in a worktree that git does not ignore is kept"
    );
    let freed = rec.cleanup.build_freed_bytes.expect("bytes freed recorded");
    assert!(freed >= 160 * 1024, "{freed}");
    let report =
        std::fs::read_to_string(s.notes().join(format!("Inbox/{}-run-GD5.md", today()))).unwrap();
    assert!(
        report.contains(&format!("Build output removed: {}.", disk::size(freed))),
        "{report}"
    );
}

#[tokio::test]
async fn a_running_run_keeps_its_own_and_recent_build_folders_and_loses_the_rest() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    let dir = r.svc.settings.run_dir("GD5");
    // Three cargo build folders: $CARGO_TARGET_DIR, an idle one and one written just now.
    cargo_dir(&dir.join("target"), 4096);
    cargo_dir(&dir.join("target-a"), 4096);
    cargo_dir(&dir.join("target-b"), 4096);
    let now = now_ms() + 2 * HOUR;
    touch_at(&dir.join("target-b/debug/big.o"), now - 60_000);
    r.svc.cleanup(now);
    assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::Running);
    assert!(
        dir.join("target/debug/big.o").is_file(),
        "$CARGO_TARGET_DIR stays"
    );
    assert!(
        dir.join("target-b/debug/big.o").is_file(),
        "written in the last 30 minutes"
    );
    assert!(
        !dir.join("target-a").exists(),
        "idle for 30 minutes: removed"
    );
    assert!(dir.join(WORKTREE_DIR).join("README.md").is_file());
}

#[test]
fn the_orphan_sweep_removes_only_an_old_idle_cargo_folder_of_the_bridge_user() {
    let s = Scratch::new();
    let root = s.base.join("private-tmp");
    let now = now_ms() + 7 * HOUR;
    // An old cargo build folder, and one holding one (`bg14-p2-target/debug` is cargo's own).
    cargo_dir(&root.join("b156w"), 8192);
    std::fs::create_dir_all(root.join("go335")).unwrap();
    cargo_dir(&root.join("go335/target"), 8192);
    // One written an hour ago.
    cargo_dir(&root.join("recent"), 4096);
    touch_at(&root.join("recent/debug/big.o"), now - HOUR);
    // One beside a git checkout.
    cargo_dir(&root.join("checkout/target"), 4096);
    std::fs::create_dir_all(root.join("checkout/.git")).unwrap();
    // Not cargo's.
    std::fs::create_dir_all(root.join("photos")).unwrap();
    std::fs::write(root.join("photos/a.jpg"), "x").unwrap();
    // One a running agent has open.
    cargo_dir(&root.join("in-use"), 4096);
    // A file, not a directory.
    std::fs::write(root.join("loose.txt"), "x").unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let open = root.join("in-use");
    let in_use = |p: &Path| Some(p == open);
    let roots = vec![root.clone()];
    let removed = disk::orphan_sweep(&disk::Sweep {
        roots: &roots,
        uid,
        now,
        min_age_ms: 6 * HOUR,
        in_use: &in_use,
    });
    let names: Vec<String> = removed
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["b156w", "go335"]);
    assert!(removed.iter().all(|(_, b)| *b >= 8192));
    for kept in ["recent", "checkout", "photos", "in-use", "loose.txt"] {
        assert!(root.join(kept).exists(), "{kept} is kept");
    }
    // Owned by another user (the sweep is told the bridge is someone else): kept.
    cargo_dir(&root.join("theirs"), 4096);
    let removed = disk::orphan_sweep(&disk::Sweep {
        roots: &roots,
        uid: uid + 1,
        now: now + 7 * HOUR,
        min_age_ms: 6 * HOUR,
        in_use: &|_| Some(false),
    });
    assert!(removed.is_empty(), "{removed:?}");
    assert!(root.join("theirs").exists());
    // When whether a running run has it open cannot be checked: kept.
    let removed = disk::orphan_sweep(&disk::Sweep {
        roots: &roots,
        uid,
        now: now + 7 * HOUR,
        min_age_ms: 6 * HOUR,
        in_use: &|_| None,
    });
    assert!(removed.is_empty(), "{removed:?}");
    assert!(root.join("theirs").exists());
}

#[test]
fn the_hourly_cleanup_sweeps_the_configured_roots_and_an_empty_list_turns_it_off() {
    let s = Scratch::new();
    let root = s.base.join("user-tmp");
    cargo_dir(&root.join("b178c-main-target"), 4096);
    let later = now_ms() + 7 * HOUR;
    // Off: no roots.
    let st = settings(&s);
    assert!(
        st.sweep_roots.is_empty(),
        "a test's service sweeps nothing by default"
    );
    let r = rig_with(&s, st.clone());
    r.svc.cleanup(later);
    assert!(root.join("b178c-main-target").exists());
    // On, through the TOML.
    let t: HostRunToml = toml::from_str(&format!(
        "enabled = true\norphan_sweep_roots = [\"{}\"]\norphan_sweep_min_age_hours = 6\n",
        root.display()
    ))
    .unwrap();
    let on = HostRunSettings::from_toml(Some(t), &s.base.to_string_lossy(), "/bin/echo");
    assert_eq!(on.sweep_roots, vec![root.clone()]);
    let mut st2 = st.clone();
    st2.sweep_roots = on.sweep_roots.clone();
    let r2 = rig_with(&s, st2);
    let fake = Arc::new(FakeCommands::new("27.3.1"));
    r2.svc.attach_commands(fake.clone());
    r2.svc.cleanup(later);
    assert!(!root.join("b178c-main-target").exists());
    // The host's defaults: /private/tmp and the user's own $TMPDIR; [] turns it off.
    let host = HostRunSettings::for_host(None, "/Users/j", "claude", Some(root.clone()));
    assert_eq!(host.sweep_roots[0], PathBuf::from("/private/tmp"));
    assert!(host
        .sweep_roots
        .contains(&std::fs::canonicalize(&root).unwrap()));
    assert_eq!(host.sweep_min_age_ms, 6 * HOUR);
    assert!(host.docker_prune);
    let off: HostRunToml =
        toml::from_str("orphan_sweep_roots = []\ndocker_prune = false\n").unwrap();
    let off = HostRunSettings::for_host(Some(off), "/Users/j", "claude", Some(root.clone()));
    assert!(off.sweep_roots.is_empty() && !off.docker_prune);
}

#[test]
fn the_docker_prune_runs_the_four_safe_prunes_in_order_and_nothing_more() {
    let fake = FakeCommands::new("27.3.1");
    let r = disk::docker_prune(&fake);
    assert_eq!(
        fake.calls(),
        [
            "docker info",
            "docker version --format {{.Server.Version}}",
            "docker container prune -f --filter until=24h",
            "docker volume prune -f",
            "docker image prune -f",
            "docker builder prune -f --filter until=72h",
        ]
    );
    for c in fake.calls() {
        assert!(
            !c.contains("system") && !c.contains(" -a") && !c.contains("--all"),
            "{c}"
        );
    }
    assert_eq!(r.skipped, None);
    assert_eq!(r.reclaimed(), 1_500 + 2_000_000_000 + 3_500_000_000);

    // A server older than 23: volume prune would take named volumes too, so it is skipped.
    let old = FakeCommands::new("20.10.24");
    disk::docker_prune(&old);
    assert_eq!(
        old.calls(),
        [
            "docker info",
            "docker version --format {{.Server.Version}}",
            "docker container prune -f --filter until=24h",
            "docker image prune -f",
            "docker builder prune -f --filter until=72h",
        ]
    );

    // docker info fails: nothing else runs.
    let mut down = FakeCommands::new("27.3.1");
    down.info_ok = false;
    let r = disk::docker_prune(&down);
    assert_eq!(down.calls(), ["docker info"]);
    assert!(r.skipped.is_some() && r.steps.is_empty());

    // No docker on PATH: not even that.
    let mut none = FakeCommands::new("27.3.1");
    none.docker_on_path = false;
    disk::docker_prune(&none);
    assert!(none.calls().is_empty());

    assert_eq!(disk::parse_docker_size("1.2GB"), Some(1_200_000_000));
    assert_eq!(disk::parse_docker_size("0B"), Some(0));
    assert_eq!(
        disk::parse_docker_size("3 GiB"),
        Some(3 * 1024 * 1024 * 1024)
    );
}

#[test]
fn the_hourly_cleanup_prunes_docker_once_a_day_when_it_is_on() {
    let s = Scratch::new();
    let mut st = settings(&s);
    assert!(!st.docker_prune, "a test's service never prunes by default");
    let r = rig_with(&s, st.clone());
    let fake = Arc::new(FakeCommands::new("27.3.1"));
    r.svc.attach_commands(fake.clone());
    r.svc.cleanup(now_ms());
    assert!(fake.calls().is_empty());

    st.docker_prune = true;
    let r = rig_with(&s, st);
    let fake = Arc::new(FakeCommands::new("27.3.1"));
    r.svc.attach_commands(fake.clone());
    let t0 = now_ms();
    r.svc.cleanup(t0);
    assert_eq!(fake.calls().len(), 6);
    r.svc.cleanup(t0 + HOUR);
    assert_eq!(fake.calls().len(), 6, "once in 24 hours");
    r.svc.cleanup(t0 + 25 * HOUR);
    assert_eq!(fake.calls().len(), 12);
}

#[tokio::test]
async fn the_space_pass_sweeps_and_prunes_docker_before_it_removes_any_worktree() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    let dir = r.svc.settings.run_dir("GD5");
    finish_round(&r, "GD5", 0, Some("Done.\n"), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::Reported);
    let wt = dir.join(WORKTREE_DIR);
    assert!(wt.is_dir());
    // An orphaned build folder in a temp root, and a pass over the cap.
    let tmp_root = s.base.join("sweep-root");
    let orphan = tmp_root.join("b72s");
    cargo_dir(&orphan, 4096);
    let mut tight = settings(&s);
    tight.max_total_bytes = 0;
    tight.sweep_roots = vec![tmp_root.clone()];
    tight.docker_prune = true;
    let t = rig_with(&s, tight);
    let seen: Arc<Mutex<Vec<(String, bool, bool)>>> = Arc::default();
    let mut fake = FakeCommands::new("27.3.1");
    {
        let (seen, wt, orphan) = (seen.clone(), wt.clone(), orphan.clone());
        fake.hook = Box::new(move |args: &[&str]| {
            lock(&seen).push((args.join(" "), orphan.exists(), wt.exists()));
        });
    }
    t.svc.attach_commands(Arc::new(fake));
    let fx = t.svc.space_pass(now_ms() + 7 * HOUR);
    let seen = lock(&seen).clone();
    let prunes: Vec<&(String, bool, bool)> = seen
        .iter()
        .filter(|(c, _, _)| c.contains("prune"))
        .collect();
    assert_eq!(prunes.len(), 4, "{seen:?}");
    for (c, orphan_there, wt_there) in prunes {
        assert!(!orphan_there, "the sweep ran before {c}");
        assert!(wt_there, "{c} ran before any worktree was removed");
    }
    assert!(!wt.exists(), "then the worktree went");
    assert!(fx.is_empty(), "{fx:?}");
    let v = t.svc.list_json();
    let by = &v["disk"]["last_space_pass"]["freed_by"];
    let names: Vec<&str> = by
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p[0].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "orphan sweep",
            "Docker",
            "build output",
            "worktrees",
            "extra/"
        ]
    );
    assert_eq!(by[1][1], 5_500_001_500u64);
}

#[test]
fn an_empty_target_or_tmp_is_not_build_output() {
    // A launch makes both empty; on ext4 each still takes a block, so removing them would put a
    // "Build output removed: 8.0 KB." line on every report.
    let s = Scratch::new();
    let dir = s.base.join("run");
    std::fs::create_dir_all(dir.join("target/debug")).unwrap();
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    assert!(disk::stop_build_output(&dir).is_empty());
    std::fs::write(dir.join("tmp/a"), "x").unwrap();
    assert_eq!(disk::stop_build_output(&dir), vec![dir.join("tmp")]);
}

#[test]
fn the_orphan_sweep_removes_only_build_output_never_a_projects_source_or_a_deep_checkout() {
    let s = Scratch::new();
    let root = s.base.join("private-tmp");
    let now = now_ms() + 7 * HOUR;
    // A scratch project in a temp folder: source beside its ignored target/.
    let proj = root.join("scratch-project");
    std::fs::create_dir_all(proj.join("src")).unwrap();
    std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(proj.join("src/main.rs"), "fn main() {}\n").unwrap();
    cargo_dir(&proj.join("target"), 8192);
    // A build folder beside a checkout two levels down.
    let deep = root.join("deep");
    cargo_dir(&deep.join("target"), 4096);
    std::fs::create_dir_all(deep.join("nested/repo/.git")).unwrap();
    std::fs::write(deep.join("nested/repo/work.rs"), "unpushed\n").unwrap();
    // A build folder holding a checkout deep inside it.
    let inside = root.join("cargo-inside");
    cargo_dir(&inside, 4096);
    std::fs::create_dir_all(inside.join("a/b/repo/.git")).unwrap();
    std::fs::write(inside.join("a/b/repo/work.rs"), "unpushed\n").unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let roots = vec![root.clone()];
    let removed = disk::orphan_sweep(&disk::Sweep {
        roots: &roots,
        uid,
        now,
        min_age_ms: 6 * HOUR,
        in_use: &|_| Some(false),
    });
    assert!(!proj.join("target").exists(), "the build output goes");
    assert!(proj.join("src/main.rs").is_file(), "the source stays");
    assert!(proj.join("Cargo.toml").is_file());
    assert!(!deep.join("target").exists());
    assert_eq!(
        std::fs::read_to_string(deep.join("nested/repo/work.rs")).unwrap(),
        "unpushed\n"
    );
    assert!(!inside.join("debug").exists());
    assert_eq!(
        std::fs::read_to_string(inside.join("a/b/repo/work.rs")).unwrap(),
        "unpushed\n"
    );
    assert!(
        removed.iter().any(|(p, b)| p == &proj && *b >= 8192),
        "{removed:?}"
    );
}

#[test]
fn an_ignored_target_holding_a_tracked_file_is_never_build_output() {
    let s = Scratch::new();
    let dir = s.base.join("run");
    let wt = dir.join(WORKTREE_DIR);
    std::fs::create_dir_all(&wt).unwrap();
    sh(&wt, &["init", "-q"]);
    std::fs::write(wt.join(".gitignore"), "target/\n").unwrap();
    cargo_dir(&wt.join("target"), 4096);
    std::fs::write(wt.join("target/fixture.json"), "{}\n").unwrap();
    sh(&wt, &["add", ".gitignore"]);
    sh(&wt, &["add", "-f", "target/fixture.json"]);
    sh(
        &wt,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    );
    assert!(disk::stop_build_output(&dir).is_empty());
    assert!(disk::live_cap(&dir, &dir.join("target"), now_ms() + 2 * HOUR).is_empty());
    // Untracked, the same folder is build output.
    let other = s.base.join("run2");
    let wt2 = other.join(WORKTREE_DIR);
    std::fs::create_dir_all(&wt2).unwrap();
    sh(&wt2, &["init", "-q"]);
    std::fs::write(wt2.join(".gitignore"), "target/\n").unwrap();
    cargo_dir(&wt2.join("target"), 4096);
    assert_eq!(disk::stop_build_output(&other), vec![wt2.join("target")]);
}

#[test]
fn the_live_cap_removes_a_lone_idle_build_folder_when_the_runs_own_is_elsewhere() {
    let s = Scratch::new();
    let dir = s.base.join("run");
    cargo_dir(&dir.join("target-x"), 4096);
    let now = now_ms() + 2 * HOUR;
    let external = s.base.join("elsewhere/target");
    assert_eq!(
        disk::live_cap(&dir, &external, now),
        vec![dir.join("target-x")]
    );
    // When it is the run's own, it stays.
    assert!(disk::live_cap(&dir, &dir.join("target-x"), now).is_empty());
}

#[test]
fn a_sweep_root_inside_the_runs_root_is_refused() {
    let s = Scratch::new();
    let mut st = settings(&s);
    st.sweep_roots = vec![st.root.join("runs")];
    let p = st.problems();
    assert!(p.iter().any(|x| x.contains("orphan_sweep_roots")), "{p:?}");
}

#[tokio::test]
async fn the_sweep_and_the_docker_prune_never_hold_the_gate() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let tmp_root = s.base.join("sweep-root");
    cargo_dir(&tmp_root.join("b72s"), 4096);
    let mut tight = settings(&s);
    tight.min_free_bytes = u64::MAX;
    tight.sweep_roots = vec![tmp_root.clone()];
    tight.docker_prune = true;
    let t = rig_with(&s, tight);
    let svc: Arc<OnceLock<Arc<HostRuns>>> = Arc::default();
    let seen: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
    let mut fake = FakeCommands::new("27.3.1");
    {
        let (svc, seen) = (svc.clone(), seen.clone());
        fake.hook = Box::new(move |args: &[&str]| {
            if let Some(h) = svc.get() {
                let free = h.gate.try_lock().is_ok();
                lock(&seen).push((args.join(" "), free));
            }
        });
    }
    t.svc.attach_commands(Arc::new(fake));
    let _ = svc.set(t.svc.clone());
    // A run queued short of disk: the pump frees what it can outside the runs first.
    t.svc.start(item("GD5")).await.unwrap();
    // And the hourly space pass, a day on.
    t.svc.space_pass(now_ms() + 25 * HOUR);
    let seen = lock(&seen).clone();
    assert!(seen.iter().any(|(c, _)| c.contains("prune")), "{seen:?}");
    for (c, free) in &seen {
        assert!(free, "{c} ran under the gate");
    }
}
