//! A listed repository's red `main` is spotted at its first failed check, merged past while its fix
//! is open, and the fix's CI goes first (DJ87, [`crate::hostrun::knownred`]).
//!
//! Root causes, 2026-12-28: a `main` with one failed check stayed listed as green while its other
//! checks ran; pull requests red only on `main`'s own failure waited with the fix already open;
//! and the fix's CI queued behind theirs. The forge is faked throughout: nothing here reads,
//! merges, cancels or reruns anything on GitHub.

use super::*;
use crate::hostrun::knownred::{
    self, CiPause, FixPull, HeldCi, DEFAULT_MAIN_RED_REPOS, PAUSE_MAX_MS, PAUSE_POLL_MS,
    RERUN_REPORT_MS,
};
use crate::hostrun::mainhealth::{MainHealth, MAIN_CHECK_EVERY_MS, MAIN_HEALTH_FILE};
use crate::hostrun::sys::{
    CommitCi, FailingCheck, LogFailures, OpenPull, WorkflowJobs, WorkflowRun,
};

const FIX_HEAD: &str = "f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1";
const OTHER_HEAD: &str = "0707070707070707070707070707070707070707";
const A: &str = "it::land::a";
const B: &str = "it::land::b";

fn check(name: &str, tests: &[&str]) -> FailingCheck {
    FailingCheck {
        name: name.into(),
        tests: tests.iter().map(|t| t.to_string()).collect(),
        ..FailingCheck::default()
    }
}

fn set_ci(r: &Rig, repo: &str, sha: &str, failing: Vec<FailingCheck>, unfinished: &[&str]) {
    let verdict = match (unfinished.is_empty(), failing.is_empty()) {
        (false, _) => CiVerdict::Pending,
        (true, false) => CiVerdict::Red,
        (true, true) => CiVerdict::Green,
    };
    lock(&r.forge.cis).insert(
        format!("{repo} {sha}"),
        Ok(CommitCi {
            verdict,
            failing,
            unfinished: unfinished.iter().map(|n| n.to_string()).collect(),
        }),
    );
}

/// `main` of `o/n` at `sha`, red on `failing` with `unfinished` still running.
fn main_at(r: &Rig, sha: &str, failing: Vec<FailingCheck>, unfinished: &[&str]) {
    set_main(r, sha);
    set_ci(r, "o/n", sha, failing, unfinished);
}

/// A pull request that is ready to merge but for its red `test`.
fn ready() -> PullLanding {
    PullLanding {
        draft: false,
        failing_checks: vec!["test".into()],
        title: Some("Add a tile".into()),
        body: Some("What it does.".into()),
        ..open(CiVerdict::Red)
    }
}

fn listed(n: u64, branch: &str, head: &str) -> OpenPull {
    OpenPull {
        number: n,
        url: url(n),
        title: format!("Pull {n}"),
        head_ref: branch.into(),
        head_sha: head.into(),
        base: "main".into(),
        ..OpenPull::default()
    }
}

/// The fix, number 50, by its label.
fn fix() -> OpenPull {
    OpenPull {
        labels: vec!["main-fix".into()],
        ..listed(50, "fix-a", FIX_HEAD)
    }
}

fn fix_landing(ci: CiVerdict, unfinished: bool) -> PullLanding {
    PullLanding {
        draft: false,
        head_sha: Some(FIX_HEAD.into()),
        head_ref: Some("fix-a".into()),
        unfinished,
        ..open(ci)
    }
}

fn set_open(r: &Rig, pulls: Vec<OpenPull>) {
    lock(&r.forge.open).insert("o/n".into(), pulls);
}

/// THE CASE: a run that merges, `reported`, its pull request 7 red only on `test`, whose failing
/// test `main` fails too, and the fix, 50, open. `o/n` is the one listed repository.
async fn known(s: &Scratch) -> (Rig, String) {
    let (r, id) = red_cloud_run(s, None).await;
    r.svc.set_main_red_repos(vec!["o/n".into()]);
    main_at(&r, M1, vec![check("test", &[A])], &[]);
    set_pull(&r, 7, ready());
    set_ci(&r, "o/n", HEAD, vec![check("test", &[A])], &[]);
    set_pull(&r, 50, fix_landing(CiVerdict::Green, false));
    set_open(&r, vec![listed(7, "jesse/red", HEAD), fix()]);
    *lock(&r.forge.health_file) = Some(s.root().join(MAIN_HEALTH_FILE));
    (r, id)
}

/// One pass, everything it started answered.
async fn pass_all(r: &Rig, now: u64) {
    r.svc.pass(now).await;
    r.svc.main_checks_settled().await;
    r.svc.pause_checks_settled().await;
    r.svc.land_checks_settled().await;
    r.svc.merge_checks_settled().await;
}

fn merged(r: &Rig) -> Vec<u64> {
    lock(&r.forge.merges).iter().map(|m| m.number).collect()
}

fn landing(r: &Rig, id: &str) -> Landing {
    r.svc.get(id).unwrap().landing.unwrap()
}

/// Nothing was merged, and the pull request waits for `main` as before, with no land round.
fn waits_for_main(r: &Rig, id: &str) {
    assert_eq!(merged(r), Vec::<u64>::new());
    assert_eq!(rounds(r, id), 1);
    assert_eq!(landing(r, id).verdict.as_deref(), Some("main red: test"));
}

// ---- SPOTTED EARLY ------------------------------------------------------------------------------

#[tokio::test]
async fn one_failed_check_makes_main_red_while_others_run_and_later_ones_are_added() {
    let s = Scratch::new();
    let (r, _) = known(&s).await;
    let t = now_ms();
    // Green, then a new head with one check passed and the rest running: the last state stands.
    main_at(&r, M1, Vec::new(), &[]);
    r.svc.read_main_health("o/n", "main", t);
    main_at(&r, M2, Vec::new(), &["test", "lint"]);
    let h = r.svc.read_main_health("o/n", "main", t + 1);
    assert!(!h.red);
    assert_eq!(h.head.as_deref(), Some(M1));
    assert_eq!(h.pending_head.as_deref(), Some(M2));
    // One failed: red at once, on that one.
    main_at(&r, M2, vec![check("lint", &[])], &["test"]);
    let h = r.svc.read_main_health("o/n", "main", t + 2);
    assert!(h.red);
    assert_eq!(h.failing_checks(), vec!["lint"]);
    assert_eq!(h.head.as_deref(), Some(M2));
    assert_eq!(h.pending_head.as_deref(), Some(M2), "still running");
    let since = h.since.clone();
    // The other fails too: added, and red since the first.
    main_at(&r, M2, vec![check("lint", &[]), check("test", &[A])], &[]);
    let h = r.svc.read_main_health("o/n", "main", t + 60_000);
    assert_eq!(h.failing_checks(), vec!["lint", "test"]);
    assert_eq!(h.since, since);
    assert_eq!(h.pending_head, None);
    // Green needs every check finished.
    main_at(&r, M2, Vec::new(), &["test"]);
    assert!(r.svc.read_main_health("o/n", "main", t + 3).red);
    main_at(&r, M2, Vec::new(), &[]);
    let h = r.svc.read_main_health("o/n", "main", t + 4);
    assert!(!h.red);
    assert_eq!((h.fix, h.failure), (None, None));
}

#[test]
fn a_failure_whose_check_still_runs_on_the_new_head_is_kept() {
    let prev = MainHealth {
        red: true,
        failing: vec![check("test", &[A]), check("docs", &[])],
        ..MainHealth::default()
    };
    let ci = |failing, unfinished: &[&str]| CommitCi {
        verdict: CiVerdict::Pending,
        failing,
        unfinished: unfinished.iter().map(|n| n.to_string()).collect(),
    };
    let c = knownred::spot_early(Some(&prev), ci(vec![check("lint", &[])], &["test"]));
    assert_eq!(c.verdict, CiVerdict::Red);
    let names: Vec<&str> = c.failing.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, vec!["lint", "test"], "docs has passed on this head");
    let c = knownred::spot_early(Some(&prev), ci(Vec::new(), &["test"]));
    assert_eq!(c.verdict, CiVerdict::Pending);
}

#[test]
fn a_cancelled_check_on_main_does_not_make_it_red_early() {
    let v = json!({ "check_runs": [
        { "id": 1, "name": "test", "status": "completed", "conclusion": "cancelled" },
        { "id": 2, "name": "lint", "status": "in_progress", "conclusion": null },
    ]});
    let (verdict, failing) = crate::hostrun::sys::parse_check_runs(&v).unwrap();
    let unfinished = crate::hostrun::sys::unfinished_check_names(&v);
    assert_eq!(unfinished, vec!["lint"]);
    let c = knownred::spot_early(
        None,
        CommitCi {
            verdict,
            failing: failing.into_iter().map(|(_, f)| f).collect(),
            unfinished,
        },
    );
    assert_eq!(c.verdict, CiVerdict::Pending);
}

// ---- WHERE IT APPLIES ---------------------------------------------------------------------------

#[test]
fn only_the_listed_repositories_by_their_full_name() {
    let s = Scratch::new();
    let r = rig(&s);
    assert_eq!(
        DEFAULT_MAIN_RED_REPOS,
        [
            "jeremyandrews/trovato",
            "jeremyandrews/trovato-site",
            "jeremyandrews/ritrovo"
        ]
    );
    for on in DEFAULT_MAIN_RED_REPOS {
        assert!(r.svc.known_red_repo(on), "{on}");
        assert!(r.svc.merges_past_red(on) && r.svc.pauses_ci(on), "{on}");
    }
    assert!(r.svc.known_red_repo("JeremyAndrews/Trovato"));
    for off in [
        "tag1consulting/tag1-trovato",
        "jeremyandrews/trovato-jibnotes",
        "jeremyandrews/netgrasp-trovato",
        "jeremyandrews/trovat",
        "jeremyandrews/jesse-app",
        "trovato",
    ] {
        assert!(!r.svc.known_red_repo(off), "{off}");
    }
    // An empty list is off, and so is the hold.
    r.svc.set_main_red_hold(false);
    assert!(!r.svc.known_red_repo("jeremyandrews/trovato"));
    r.svc.set_main_red_hold(true);
    r.svc.set_main_red_repos(vec!["local/x".into()]);
    assert!(!r.svc.known_red_repo("local/x"));
    r.svc.set_main_red_repos(Vec::new());
    assert!(!r.svc.known_red_repo("jeremyandrews/trovato"));
}

/// None of it: no early red, no fix, no merge, no pause, the prompt and the served health as before.
async fn nothing_new(r: &Rig, id: &str) {
    set_pull(r, 50, fix_landing(CiVerdict::Pending, true));
    other_pull(r, 70);
    let t = now_ms();
    for k in 0..3 {
        pass_all(r, t + k * MAIN_CHECK_EVERY_MS).await;
    }
    waits_for_main(r, id);
    assert!(lock(&r.forge.cancels).is_empty());
    assert!(lock(&r.forge.log_asks).is_empty());
    let h = r.svc.main_health_of("o/n").unwrap();
    assert_eq!((h.fix, h.pause, h.failure), (None, None, None));
    assert!(!r
        .svc
        .main_red_note("o/n", now_ms())
        .unwrap()
        .contains("Its fix is"));
    let v = r.svc.main_health_json();
    assert!(v["o/n"].get("fix").is_none() && v["o/n"].get("ci_pause").is_none());
    assert!(pushes(r).is_empty());
    // A head with one failed check and one running keeps the last known state.
    main_at(r, M2, vec![check("lint", &[])], &["test"]);
    let h = r.svc.read_main_health("o/n", "main", now_ms());
    assert_eq!(h.failing_checks(), vec!["test"]);
    assert_eq!(h.head.as_deref(), Some(M1));
}

#[tokio::test]
async fn an_unlisted_repository_gets_none_of_it() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    r.svc
        .set_main_red_repos(DEFAULT_MAIN_RED_REPOS.map(String::from).to_vec());
    nothing_new(&r, &id).await;
}

#[tokio::test]
async fn a_repository_with_a_similar_name_gets_none_of_it() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    r.svc
        .set_main_red_repos(vec!["o/n-site".into(), "x/n".into(), "o/".into()]);
    nothing_new(&r, &id).await;
}

#[tokio::test]
async fn an_empty_list_turns_all_of_it_off() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    r.svc.set_main_red_repos(Vec::new());
    nothing_new(&r, &id).await;
}

#[test]
fn the_settings_default_on_for_the_three_and_refuse_a_name_that_is_not_full() {
    use crate::devjob::{DevJobSettings, DevJobToml};
    let read = |t: &str| {
        let t: DevJobToml = toml::from_str(t).unwrap();
        DevJobSettings::from_toml(Some(t), "")
    };
    let d = read("");
    assert_eq!(d.main_red_repos, DEFAULT_MAIN_RED_REPOS);
    assert!(d.main_red_merge && d.main_red_ci_pause);
    let off = read("main_red_repos = []\nmain_red_merge = false\nmain_red_ci_pause = false");
    assert!(off.main_red_repos.is_empty() && !off.main_red_merge && !off.main_red_ci_pause);
    assert!(off.problems(true).is_empty(), "{:?}", off.problems(true));
    for bad in ["jeremyandrews/*", "trovato", "jeremyandrews/"] {
        let p = read(&format!("main_red_repos = [{bad:?}]")).problems(true);
        assert!(
            p.iter().any(|p| p.contains("main_red_repos")),
            "{bad}: {p:?}"
        );
    }
}

// ---- THE FIX ------------------------------------------------------------------------------------

#[test]
fn the_fix_is_labelled_or_names_the_test_and_a_labelled_then_the_oldest_wins() {
    let h = MainHealth {
        repo: "o/n".into(),
        branch: "main".into(),
        red: true,
        failing: vec![FailingCheck {
            log_tests: Some(vec!["kernel::file_scan_slot_test".into()]),
            ..check("test", &[])
        }],
        ..MainHealth::default()
    };
    let says = |n: u64, title: &str| OpenPull {
        title: title.into(),
        ..listed(n, "b", HEAD)
    };
    let found = |pulls: &[OpenPull]| knownred::find_fix(pulls, &h).map(|f| f.number);
    let by_name = says(9, "Fix file_scan_slot_test: load only its plugins");
    assert_eq!(found(&[says(3, "Fix the menu"), by_name.clone()]), Some(9));
    assert_eq!(found(&[says(4, "Rework file_scan_slot_test")]), None);
    let younger = says(12, "file_scan_slot_test is fixed");
    assert_eq!(found(&[younger, by_name.clone()]), Some(9), "the oldest");
    assert_eq!(found(&[by_name.clone(), fix()]), Some(50), "the label");
    for no in [
        OpenPull {
            draft: true,
            ..fix()
        },
        OpenPull {
            cross_repository: true,
            ..fix()
        },
        OpenPull {
            base: "next".into(),
            ..fix()
        },
        OpenPull {
            url: "https://github.com/x/y/pull/50".into(),
            ..fix()
        },
    ] {
        assert_eq!(found(&[no]), None);
    }
}

#[tokio::test]
async fn the_fix_is_kept_with_the_health_and_cleared_when_it_is_no_longer_open() {
    let s = Scratch::new();
    let (r, _) = known(&s).await;
    let t = now_ms();
    let h = r.svc.read_main_health("o/n", "main", t);
    let want = FixPull {
        number: 50,
        url: url(50),
        head: FIX_HEAD.into(),
        head_ref: "fix-a".into(),
    };
    assert_eq!(h.fix.as_ref(), Some(&want));
    let on_disk = crate::hostrun::mainhealth::load(&s.root().join(MAIN_HEALTH_FILE));
    assert_eq!(on_disk["o/n"].fix.as_ref(), Some(&want));
    assert_eq!(r.svc.main_health_json()["o/n"]["fix"], url(50));
    let note = r.svc.main_red_note("o/n", now_ms()).unwrap();
    assert!(note.contains(&format!("Its fix is {}.", url(50))), "{note}");
    assert!(note.contains("may merge your pull request past this failure"));
    assert!(note.contains("may have cancelled your pull request's CI"));
    assert!(!note.contains('\n'));
    r.svc.set_main_red_merge(false);
    r.svc.set_main_red_ci_pause(false);
    let note = r.svc.main_red_note("o/n", now_ms()).unwrap();
    assert!(note.ends_with(&format!("Its fix is {}.", url(50))));
    set_open(&r, Vec::new());
    assert_eq!(r.svc.read_main_health("o/n", "main", t + 1).fix, None);
}

// ---- MERGED PAST --------------------------------------------------------------------------------

#[tokio::test]
async fn a_pull_request_red_only_on_mains_known_failure_is_merged_while_the_fix_is_open() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    lock(&r.forge.landings).insert(
        url(7),
        Ok(PullLanding {
            title: Some("Add a tile [skip ci]".into()),
            body: Some("What it does.\n[CI Skip]".into()),
            ..ready()
        }),
    );
    pass_all(&r, now_ms()).await;
    let merges = lock(&r.forge.merges).clone();
    assert_eq!(merges.len(), 1);
    assert_eq!(merges[0].head, HEAD);
    assert_eq!(merges[0].subject, "Add a tile (#7)");
    assert_eq!(merges[0].body, "What it does.");
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    assert_eq!(rec.rounds.len(), 1, "no land round");
    let l = rec.landing.clone().unwrap();
    let past = l.past_main_red.clone().unwrap();
    assert_eq!(
        (past.checks, past.tests, past.fix),
        (vec!["test".to_string()], vec![A.to_string()], url(50))
    );
    let ended = l.ended.unwrap();
    assert!(ended.starts_with("merged at"), "{ended}");
    assert!(
        ended.contains("5ca1ab1e") && ended.contains(&url(50)),
        "{ended}"
    );
    assert_eq!(l.verdict.as_deref(), Some("merged"));
    assert_eq!(
        crate::hostrun::land::landing_json(&rec).unwrap()["past_main_red"]["fix"],
        url(50)
    );
    let p = pushes(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].2, id);
    for part in [url(7).as_str(), url(50).as_str(), "test", A] {
        assert!(p[0].1.contains(part), "{} lacks {part}", p[0].1);
    }
    // Once: nothing more to do for it.
    pass_all(&r, now_ms() + LAND_CHECK_EVERY_MS).await;
    assert_eq!(merged(&r), vec![7]);
}

#[tokio::test]
async fn a_failing_test_named_only_in_the_logs_counts_on_both_sides() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    let in_job = |id| FailingCheck {
        runs: vec![id],
        ..check("test", &[])
    };
    let says = |tests: &[&str]| LogFailures {
        tests: tests.iter().map(|t| t.to_string()).collect(),
        ..LogFailures::default()
    };
    main_at(&r, M1, vec![in_job(1)], &[]);
    set_ci(&r, "o/n", HEAD, vec![in_job(2)], &[]);
    lock(&r.forge.logs).insert(1, says(&[A, B]));
    // The pull request's log names a failure and reports one it does not name: it waits.
    lock(&r.forge.logs).insert(
        2,
        LogFailures {
            unexplained: Some("map_test took too long".into()),
            ..says(&[A])
        },
    );
    let t = now_ms();
    pass_all(&r, t).await;
    waits_for_main(&r, &id);
    pass_all(&r, t + LAND_CHECK_EVERY_MS).await;
    waits_for_main(&r, &id);
    // Run again, it is another job, and fails on the known test alone.
    set_ci(&r, "o/n", HEAD, vec![in_job(3)], &[]);
    lock(&r.forge.logs).insert(3, says(&[A]));
    pass_all(&r, t + 2 * LAND_CHECK_EVERY_MS).await;
    assert_eq!(merged(&r), vec![7]);
    // Each job's log is read once, on both sides, not at every check.
    let mut asks = lock(&r.forge.log_asks).clone();
    asks.sort();
    assert_eq!(asks, vec![1, 2, 3]);
    let v = r.svc.main_health_json();
    assert_eq!(v["o/n"]["failing_tests"], json!([A, B]));
}

#[tokio::test]
async fn the_logs_of_a_few_failed_jobs_are_read_for_a_whole_commit_and_none_past_that() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    let jobs = |name: &str, ids: std::ops::Range<u64>| FailingCheck {
        runs: ids.collect(),
        ..check(name, &[A])
    };
    // Two checks, neither with more jobs than are read, and together with more.
    main_at(&r, M1, vec![check("test", &[A]), check("docs", &[A])], &[]);
    set_ci(
        &r,
        "o/n",
        HEAD,
        vec![jobs("test", 10..13), jobs("docs", 20..23)],
        &[],
    );
    set_pull(
        &r,
        7,
        PullLanding {
            failing_checks: vec!["test".into(), "docs".into()],
            ..ready()
        },
    );
    pass_all(&r, now_ms()).await;
    assert_eq!(merged(&r), Vec::<u64>::new());
    assert_eq!(rounds(&r, &id), 1);
    assert!(lock(&r.forge.log_asks).is_empty());
}

/// [`known`] with one condition broken: it waits as before.
async fn not_merged(break_it: impl FnOnce(&Rig, &str)) {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    break_it(&r, &id);
    let t = now_ms();
    pass_all(&r, t).await;
    pass_all(&r, t + LAND_CHECK_EVERY_MS).await;
    waits_for_main(&r, &id);
}

#[tokio::test]
async fn not_merged_with_no_fix_open() {
    not_merged(|r, _| set_open(r, vec![listed(7, "jesse/red", HEAD)])).await;
}

#[tokio::test]
async fn not_merged_when_the_fix_closed_since_it_was_found() {
    not_merged(|r, _| {
        set_pull(
            r,
            50,
            PullLanding {
                state: PrState::Closed,
                ..fix_landing(CiVerdict::Green, false)
            },
        )
    })
    .await;
}

#[tokio::test]
async fn not_merged_when_the_fix_lost_its_label_or_cannot_be_looked_for_again() {
    for k in 0..2 {
        let s = Scratch::new();
        let (r, id) = known(&s).await;
        let t = now_ms();
        r.svc.read_main_health("o/n", "main", t);
        assert!(health(&r).fix.is_some());
        match k {
            0 => set_open(&r, vec![listed(50, "fix-a", FIX_HEAD)]),
            _ => {
                lock(&r.forge.open).clear();
            }
        }
        // Its own page still reads as open.
        let rec = r.svc.get(&id).unwrap();
        let got = r.svc.merge_past_known(&rec, &url(7), &ready(), t);
        assert!(got.is_err(), "{k}: {got:?}");
        assert_eq!(merged(&r), Vec::<u64>::new());
    }
}

#[tokio::test]
async fn a_failure_mains_newest_head_has_got_past_is_no_longer_known() {
    // `main` was red on `test`; its newest head has CI running, with `test` passed, not reported
    // yet, or still to come.
    for (unfinished, merges) in [
        (vec!["lint"], false),
        (vec![], false),
        (vec!["lint", "test"], true),
    ] {
        let s = Scratch::new();
        let (r, id) = known(&s).await;
        let t = now_ms();
        r.svc.read_main_health("o/n", "main", t);
        main_at(&r, M2, Vec::new(), &unfinished);
        if unfinished.is_empty() {
            lock(&r.forge.cis).insert(
                format!("o/n {M2}"),
                Ok(CommitCi {
                    verdict: CiVerdict::None,
                    failing: Vec::new(),
                    unfinished: Vec::new(),
                }),
            );
        }
        let rec = r.svc.get(&id).unwrap();
        let got = r.svc.merge_past_known(&rec, &url(7), &ready(), t);
        assert!(health(&r).red, "the last known state stands");
        assert_eq!(got.is_ok(), merges, "{unfinished:?}: {got:?}");
        assert_eq!(merged(&r).len(), usize::from(merges));
    }
}

#[tokio::test]
async fn not_merged_when_it_is_the_fix_itself() {
    not_merged(|r, _| {
        set_open(
            r,
            vec![OpenPull {
                labels: vec!["main-fix".into()],
                ..listed(7, "jesse/red", HEAD)
            }],
        )
    })
    .await;
}

#[tokio::test]
async fn not_merged_while_a_check_on_its_head_runs() {
    not_merged(|r, _| {
        set_pull(
            r,
            7,
            PullLanding {
                unfinished: true,
                ..ready()
            },
        )
    })
    .await;
    not_merged(|r, _| set_ci(r, "o/n", HEAD, vec![check("test", &[A])], &["docs"])).await;
}

#[tokio::test]
async fn not_merged_when_a_check_names_no_test_on_either_side() {
    not_merged(|r, _| set_ci(r, "o/n", HEAD, vec![check("test", &[])], &[])).await;
    not_merged(|r, _| main_at(r, M1, vec![check("test", &[])], &[])).await;
}

#[tokio::test]
async fn not_merged_in_conflict_unknown_or_as_a_draft() {
    not_merged(|r, _| {
        set_pull(
            r,
            7,
            PullLanding {
                mergeable: Mergeable::Unknown,
                ..ready()
            },
        )
    })
    .await;
    not_merged(|r, _| {
        set_pull(
            r,
            7,
            PullLanding {
                draft: true,
                ..ready()
            },
        )
    })
    .await;
}

#[tokio::test]
async fn a_pull_request_in_conflict_is_never_merged_past() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    r.svc.read_main_health("o/n", "main", now_ms());
    let rec = r.svc.get(&id).unwrap();
    let p = PullLanding {
        mergeable: Mergeable::Conflicting,
        ..ready()
    };
    // As the check read it, and as it reads just before the merge.
    assert!(r.svc.merge_past_known(&rec, &url(7), &p, now_ms()).is_err());
    set_pull(&r, 7, p);
    assert!(r
        .svc
        .merge_past_known(&rec, &url(7), &ready(), now_ms())
        .is_err());
    assert_eq!(merged(&r), Vec::<u64>::new());
}

#[tokio::test]
async fn not_merged_when_github_cannot_be_read() {
    // Its check runs, the fix.
    not_merged(|r, _| {
        lock(&r.forge.cis).insert(format!("o/n {HEAD}"), Err("rate limit".into()));
    })
    .await;
    not_merged(|r, _| {
        lock(&r.forge.landings).insert(url(50), Err("rate limit".into()));
    })
    .await;
}

#[tokio::test]
async fn not_merged_with_the_setting_off() {
    not_merged(|r, _| r.svc.set_main_red_merge(false)).await;
}

#[tokio::test]
async fn a_failure_main_does_not_have_gets_its_land_round_as_before() {
    for (failing, checks) in [
        (vec![check("test", &[A, B])], vec!["test"]),
        (
            vec![check("test", &[A]), check("lint", &["l::x"])],
            vec!["test", "lint"],
        ),
    ] {
        let s = Scratch::new();
        let (r, id) = known(&s).await;
        set_ci(&r, "o/n", HEAD, failing, &[]);
        set_pull(
            &r,
            7,
            PullLanding {
                failing_checks: checks.iter().map(|c| c.to_string()).collect(),
                ..ready()
            },
        );
        pass_all(&r, now_ms()).await;
        assert_eq!(merged(&r), Vec::<u64>::new());
        assert_eq!(last_round(&r, &id).auto.as_deref(), Some(AUTO_LAND));
    }
}

#[tokio::test]
async fn a_head_that_moved_between_the_check_and_the_merge_is_not_merged() {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    // The check reads one head; by the read just before the merge it has moved.
    lock(&r.forge.landing_next).insert(url(7), vec![Ok(ready())]);
    set_pull(
        &r,
        7,
        PullLanding {
            head_sha: Some(OTHER_HEAD.into()),
            ..ready()
        },
    );
    pass_all(&r, now_ms()).await;
    waits_for_main(&r, &id);
    // Moved after that read too: the merge names the commit that was checked, and is refused.
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    lock(&r.forge.landing_next).insert(url(7), vec![Ok(ready()), Ok(ready())]);
    set_pull(
        &r,
        7,
        PullLanding {
            head_sha: Some(OTHER_HEAD.into()),
            ..ready()
        },
    );
    pass_all(&r, now_ms()).await;
    waits_for_main(&r, &id);
}

#[tokio::test]
async fn not_merged_with_a_review_or_a_round_queued_or_running() {
    for status in [
        RunStatus::Queued,
        RunStatus::Running,
        RunStatus::Reviewing,
        RunStatus::NeedsYou,
    ] {
        let s = Scratch::new();
        let (r, id) = known(&s).await;
        let rec = r.svc.get(&id).unwrap();
        update_run(&r.svc.settings.run_dir(&id), |x| x.status = status).unwrap();
        r.svc.read_main_health("o/n", "main", now_ms());
        let got = r.svc.merge_past_known(&rec, &url(7), &ready(), now_ms());
        assert!(got.is_err(), "{status:?}: {got:?}");
        assert_eq!(merged(&r), Vec::<u64>::new());
    }
    // A review task running in this bridge, and a round added since the check.
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    let rec = r.svc.get(&id).unwrap();
    r.svc.read_main_health("o/n", "main", now_ms());
    lock(&r.svc.reviewing).insert(id.clone());
    assert!(r
        .svc
        .merge_past_known(&rec, &url(7), &ready(), now_ms())
        .is_err());
    lock(&r.svc.reviewing).clear();
    let older = RunRecord {
        rounds: Vec::new(),
        ..rec.clone()
    };
    assert!(r
        .svc
        .merge_past_known(&older, &url(7), &ready(), now_ms())
        .is_err());
    // With nothing in the way the same call merges.
    r.svc
        .merge_past_known(&rec, &url(7), &ready(), now_ms())
        .unwrap();
}

/// A run on `repo`, which is on the list, with every condition met, then `forbid`: never merged.
async fn never_merged(repo: &str, forbid: impl FnOnce(&Rig, &str)) {
    let s = Scratch::new();
    let (r, id) = known(&s).await;
    r.svc.set_main_red_repos(vec![repo.into()]);
    let pull = |n: u64| format!("https://github.com/{repo}/pull/{n}");
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.repo = repo.into();
        x.landing = Some(Landing::after_round(None, pull(7)));
    })
    .unwrap();
    lock(&r.forge.heads).insert(format!("{repo} main"), M1.into());
    set_ci(&r, repo, M1, vec![check("test", &[A])], &[]);
    set_ci(&r, repo, HEAD, vec![check("test", &[A])], &[]);
    lock(&r.forge.landings).insert(
        pull(7),
        Ok(PullLanding {
            head_ref: Some("jesse/red".into()),
            ..ready()
        }),
    );
    lock(&r.forge.landings).insert(pull(50), Ok(fix_landing(CiVerdict::Green, false)));
    lock(&r.forge.open).insert(
        repo.into(),
        vec![OpenPull {
            url: pull(50),
            ..fix()
        }],
    );
    forbid(&r, &id);
    r.svc.read_main_health(repo, "main", now_ms());
    pass_all(&r, now_ms()).await;
    let rec = r.svc.get(&id).unwrap();
    let got = r.svc.merge_past_known(&rec, &pull(7), &ready(), now_ms());
    if repo == "o/plain" {
        assert_eq!(merged(&r), vec![7], "the fixture merges where it may");
        return;
    }
    assert!(got.is_err(), "{repo}: {got:?}");
    assert_eq!(merged(&r), Vec::<u64>::new(), "{repo}");
}

#[tokio::test]
async fn a_listed_repository_the_bridge_never_merges_in_is_still_never_merged() {
    never_merged("o/plain", |_, _| {}).await;
    never_merged("tag1consulting/scolta", |_, _| {}).await;
    never_merged("tag1consulting/scolta-php", |_, _| {}).await;
    never_merged("tag1consulting/goose", |_, _| {}).await;
    never_merged("tag1consulting/goose-eggs", |_, _| {}).await;
    never_merged("block/goose", |_, _| {}).await;
    never_merged("local/thing", |_, _| {}).await;
    never_merged("o/denied", |r, _| {
        r.svc.set_merge_deny(vec!["o/den*".into()])
    })
    .await;
    never_merged("o/unasked", |r, id| {
        update_run(&r.svc.settings.run_dir(id), |x| {
            x.cloud.as_mut().unwrap().merge = Some(false)
        })
        .unwrap();
    })
    .await;
}

#[tokio::test]
async fn after_one_merge_the_next_pull_request_is_read_again() {
    let s = Scratch::new();
    let (r, first) = known(&s).await;
    let second = cloud_run(&r, &s, "o/n", "two", true, None);
    let two = PullLanding {
        head_sha: Some(OTHER_HEAD.into()),
        ..ready()
    };
    set_pull(&r, 8, two.clone());
    set_ci(&r, "o/n", OTHER_HEAD, vec![check("test", &[A])], &[]);
    end_job(&r, &second, 8);
    // Merging either puts the other in conflict.
    for (n, p) in [(7, ready()), (8, two)] {
        let branch = lock(&r.forge.heads_of).get(&url(n)).cloned();
        lock(&r.forge.after_merge).insert(
            url(n),
            PullLanding {
                mergeable: Mergeable::Conflicting,
                head_ref: branch,
                ..p
            },
        );
    }
    pass_all(&r, now_ms()).await;
    let merges = merged(&r);
    assert_eq!(merges.len(), 1, "{merges:?}");
    let (gone, left) = match merges[0] {
        7 => (&first, &second),
        _ => (&second, &first),
    };
    assert!(landing(&r, gone).ended.is_some());
    assert!(landing(&r, left).ended.is_none());
}

// ---- THE PAUSE ----------------------------------------------------------------------------------

/// A workflow run of `o/n` on `head`, `started` of its 4 jobs started.
fn workflow(r: &Rig, id: u64, branch: &str, head: &str, started: usize) {
    lock(&r.forge.workflows).push((
        "o/n".into(),
        WorkflowRun {
            id,
            name: "CI".into(),
            path: ".github/workflows/ci.yml".into(),
            event: "pull_request".into(),
            head_branch: branch.into(),
            head_sha: head.into(),
            attempt: 1,
            ..WorkflowRun::default()
        },
        WorkflowJobs {
            total: 4,
            started,
            names: vec!["test".into()],
        },
    ));
}

/// Pull request `n` of a run that has reported, on [`OTHER_HEAD`] with its CI running.
fn other_pull(r: &Rig, n: u64) -> String {
    let id = format!("OTHER{n}");
    let dir = r.svc.settings.run_dir(&id);
    std::fs::create_dir_all(&dir).unwrap();
    write_run(
        &dir,
        &RunRecord {
            run_id: id.clone(),
            repo: "o/n".into(),
            branch: format!("jesse/other{n}"),
            status: RunStatus::Closed,
            landing: Some(Landing::after_round(None, url(n))),
            created_at: rfc(1),
            ..RunRecord::default()
        },
    )
    .unwrap();
    lock(&r.forge.open)
        .entry("o/n".into())
        .or_default()
        .push(listed(n, &format!("jesse/other{n}"), OTHER_HEAD));
    set_pull(
        r,
        n,
        PullLanding {
            head_sha: Some(OTHER_HEAD.into()),
            head_ref: Some(format!("jesse/other{n}")),
            ..open(CiVerdict::Pending)
        },
    );
    workflow(r, n * 10, &format!("jesse/other{n}"), OTHER_HEAD, 1);
    id
}

/// [`known`] with merging off, the fix's CI running, and pull request 70 of another run whose
/// workflow run 700 has barely started.
async fn pausing(s: &Scratch) -> (Rig, String) {
    let (r, id) = known(s).await;
    r.svc.set_main_red_merge(false);
    set_pull(&r, 50, fix_landing(CiVerdict::Pending, true));
    other_pull(&r, 70);
    (r, id)
}

fn health(r: &Rig) -> MainHealth {
    r.svc.health_record("o/n").unwrap()
}

/// Two passes: `main` is read in the first, the pause step runs by the second.
async fn paused(r: &Rig, t: u64) -> CiPause {
    pass_all(r, t).await;
    pass_all(r, t + 1000).await;
    health(r).pause.expect("a pause")
}

#[tokio::test]
async fn a_pause_cancels_only_barely_started_ci_of_the_runs_other_pull_requests() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let o = "jesse/other70";
    // Half started; a push of `main`'s own; a deploy by its name, by its file and by a job; one
    // that has finished; one nothing of the pull request started.
    workflow(&r, 701, o, OTHER_HEAD, 2);
    for (id, change) in [
        (
            702,
            Box::new(|w: &mut WorkflowRun, _: &mut WorkflowJobs| w.head_branch = "main".into())
                as Box<dyn Fn(&mut WorkflowRun, &mut WorkflowJobs)>,
        ),
        (703, Box::new(|w, _| w.name = "Deploy preview".into())),
        (
            704,
            Box::new(|w, _| w.path = ".github/workflows/release.yml".into()),
        ),
        (705, Box::new(|_, j| j.names.push("deploy (site)".into()))),
        (708, Box::new(|_, j| j.names.push("Release".into()))),
        (706, Box::new(|w, _| w.completed = true)),
        (707, Box::new(|w, _| w.event = "workflow_dispatch".into())),
    ] {
        workflow(&r, id, o, OTHER_HEAD, 0);
        let mut all = lock(&r.forge.workflows);
        let (_, w, j) = all.last_mut().unwrap();
        change(w, j);
    }
    // `main`, the fix, a pull request no run owns, and one from a fork with a run's branch name.
    workflow(&r, 1, "main", M1, 0);
    workflow(&r, 500, "fix-a", FIX_HEAD, 0);
    let stranger = "5151515151515151515151515151515151515151";
    workflow(&r, 800, "someone", stranger, 0);
    let fork = "6161616161616161616161616161616161616161";
    workflow(&r, 900, o, fork, 0);
    lock(&r.forge.open).get_mut("o/n").unwrap().extend([
        listed(80, "someone", stranger),
        OpenPull {
            cross_repository: true,
            ..listed(90, o, fork)
        },
    ]);
    let t = now_ms();
    let p = paused(&r, t).await;
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
    assert_eq!(p.fix, url(50));
    assert_eq!(p.until, rfc(ms_of(&p.since).unwrap() + PAUSE_MAX_MS));
    let held = health(&r).held;
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].id, held[0].pull.clone(), held[0].cancelled),
        (700, url(70), true)
    );
    let v = r.svc.main_health_json()["o/n"]["ci_pause"].clone();
    assert_eq!(v["held_runs"], 1);
    assert_eq!((v["since"].clone(), v["until"].clone()), {
        (json!(p.since), json!(p.until))
    });
    let sent = pushes(&r);
    assert_eq!(sent.len(), 1, "one when it starts: {sent:?}");
    assert!(sent[0].1.contains(&url(50)), "{}", sent[0].1);
    // The same failure again, later: no second pause, and nothing more is cancelled.
    for k in 1..=4 {
        pass_all(&r, t + k * MAIN_CHECK_EVERY_MS).await;
    }
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
    assert_eq!(pushes(&r).len(), 1);
}

#[tokio::test]
async fn no_pause_when_off_or_github_cannot_be_read_or_the_fix_has_no_ci_running() {
    for k in 0..4 {
        let s = Scratch::new();
        let (r, id) = pausing(&s).await;
        match k {
            0 => r.svc.set_main_red_ci_pause(false),
            1 => {
                lock(&r.forge.landings).insert(url(50), Err("rate limit".into()));
            }
            2 => set_pull(&r, 50, fix_landing(CiVerdict::Green, false)),
            _ => set_open(&r, vec![listed(70, "jesse/other70", OTHER_HEAD)]),
        }
        let t = now_ms();
        pass_all(&r, t).await;
        pass_all(&r, t + 1000).await;
        assert!(lock(&r.forge.cancels).is_empty(), "{k}");
        assert_eq!(health(&r).pause, None, "{k}");
        assert!(pushes(&r).is_empty(), "{k}");
        waits_for_main(&r, &id);
    }
}

#[tokio::test]
async fn an_old_red_record_starts_no_pause_until_main_is_read_again() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    r.svc
        .read_main_health("o/n", "main", t - 3 * MAIN_CHECK_EVERY_MS - 60_000);
    assert!(r.svc.drive_pause("o/n", t).is_empty());
    assert!(lock(&r.forge.cancels).is_empty());
    assert_eq!(health(&r).pause, None);
    // Read again and still red: the pause starts as before.
    paused(&r, t).await;
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
}

#[tokio::test]
async fn a_pause_that_cannot_be_saved_cancels_nothing() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    r.svc.read_main_health("o/n", "main", t);
    // A directory where the file goes: the write fails.
    let file = s.root().join(MAIN_HEALTH_FILE);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("x")).unwrap();
    assert!(r.svc.drive_pause("o/n", t).is_empty());
    assert!(lock(&r.forge.cancels).is_empty());
    assert_eq!(health(&r).pause, None);
}

/// The pause of [`pausing`] ends on `change` (at `at` after its start) and 700 runs again, once.
async fn ends(change: impl FnOnce(&Rig), at: u64, why: &str) {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    pass_all(&r, t + PAUSE_POLL_MS * 2).await;
    assert!(health(&r).pause.is_some(), "nothing ends it yet");
    assert!(lock(&r.forge.reruns).is_empty());
    change(&r);
    pass_all(&r, t + at).await;
    assert_eq!(health(&r).pause, None, "{why}");
    assert_eq!(*lock(&r.forge.reruns), vec![700]);
    let sent = pushes(&r);
    assert_eq!(sent.len(), 2, "one more when it ends: {sent:?}");
    assert!(sent[1].1.contains(why), "{}", sent[1].1);
    // Under way, then finished: let go, and never run a second time.
    pass_all(&r, t + at + PAUSE_POLL_MS).await;
    assert_eq!(health(&r).held.len(), 1);
    r.forge
        .workflow(700, |w, _| {
            w.completed = true;
            w.conclusion = "success".into();
        })
        .unwrap();
    pass_all(&r, t + at + 2 * PAUSE_POLL_MS).await;
    assert_eq!(health(&r).held, Vec::<HeldCi>::new());
    pass_all(&r, t + at + 3 * MAIN_CHECK_EVERY_MS).await;
    assert_eq!(*lock(&r.forge.reruns), vec![700]);
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
}

#[tokio::test]
async fn a_pause_ends_when_the_fix_merges() {
    let done = PullLanding {
        state: PrState::Merged,
        ..fix_landing(CiVerdict::Green, false)
    };
    ends(|r| set_pull(r, 50, done), 5 * 60_000, "the fix merged").await;
}

#[tokio::test]
async fn a_pause_ends_when_the_fix_closes() {
    let done = PullLanding {
        state: PrState::Closed,
        ..fix_landing(CiVerdict::Pending, true)
    };
    ends(|r| set_pull(r, 50, done), 5 * 60_000, "the fix was closed").await;
}

#[tokio::test]
async fn a_pause_ends_when_the_fixs_ci_finishes_red_not_at_its_first_failure() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    set_pull(&r, 50, fix_landing(CiVerdict::Red, true));
    pass_all(&r, t + 5 * 60_000).await;
    assert!(health(&r).pause.is_some());
    let done = fix_landing(CiVerdict::Red, false);
    ends(|r| set_pull(r, 50, done), 5 * 60_000, "the fix's CI is red").await;
}

#[tokio::test]
async fn a_pause_ends_after_ninety_minutes_even_with_github_unreadable() {
    ends(|_| {}, PAUSE_MAX_MS + 1000, "90 minutes").await;
    let unread = |r: &Rig| {
        lock(&r.forge.landings).insert(url(50), Err("rate limit".into()));
    };
    ends(unread, PAUSE_MAX_MS + 1000, "90 minutes").await;
}

#[tokio::test]
async fn a_pause_survives_a_restart_and_then_resumes() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    let before = paused(&r, t).await;
    let again = Arc::new(HostRuns::new(
        settings(&s),
        s.notes(),
        r.launcher.clone(),
        r.forge.clone(),
    ));
    again.set_main_red_repos(vec!["o/n".into()]);
    let h = again.health_record("o/n").unwrap();
    assert_eq!(h.pause, Some(before));
    assert_eq!(h.held.len(), 1);
    assert!(again.land_paused("o/n", &url(7)));
    assert!(again.ci_held("o/n", &url(70), Some(OTHER_HEAD)));
    let at = t + PAUSE_MAX_MS + 1000;
    assert_eq!(again.drive_pause("o/n", at).len(), 1);
    assert_eq!(*lock(&r.forge.reruns), vec![700]);
    // Stopped between the rerun and its record: the higher attempt says it was made.
    again
        .change_health("o/n", |h| h.held[0].rerun_at = None)
        .unwrap();
    again.drive_pause("o/n", at + PAUSE_POLL_MS);
    assert_eq!(*lock(&r.forge.reruns), vec![700], "once");
}

#[tokio::test]
async fn a_pause_found_with_the_setting_off_ends_and_gives_the_ci_back() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    r.svc.set_main_red_repos(Vec::new());
    assert!(!r.svc.land_paused("o/n", &url(7)));
    pass_all(&r, t + 5000).await;
    assert_eq!(health(&r).pause, None);
    assert_eq!(*lock(&r.forge.reruns), vec![700]);
}

#[tokio::test]
async fn only_the_pull_requests_current_head_that_did_end_cancelled_runs_again() {
    // The head moved: its new head has CI of its own.
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    set_pull(&r, 70, open(CiVerdict::Pending));
    pass_all(&r, t + PAUSE_MAX_MS + 1000).await;
    assert!(lock(&r.forge.reruns).is_empty());
    assert!(health(&r).held.is_empty());
    // GitHub never took the cancel and the run finished by itself.
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    lock(&r.forge.broken).insert(700);
    paused(&r, t).await;
    assert!(!health(&r).held[0].cancelled);
    lock(&r.forge.broken).clear();
    r.forge
        .workflow(700, |w, _| {
            w.completed = true;
            w.conclusion = "failure".into();
        })
        .unwrap();
    pass_all(&r, t + PAUSE_MAX_MS + 1000).await;
    assert!(lock(&r.forge.reruns).is_empty());
    assert!(health(&r).held.is_empty());
}

#[tokio::test]
async fn a_refused_rerun_is_tried_each_pass_and_reported_after_an_hour() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    lock(&r.forge.broken).insert(700);
    let end = t + PAUSE_MAX_MS + 1000;
    pass_all(&r, end).await;
    pass_all(&r, end + 15_000).await;
    assert_eq!(lock(&r.forge.reruns).len(), 2, "again on the next pass");
    assert_eq!(pushes(&r).len(), 2);
    pass_all(&r, end + RERUN_REPORT_MS).await;
    let sent = pushes(&r);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[2].1.contains(&url(70)), "{}", sent[2].1);
    assert_eq!(sent[2].2, "OTHER70");
    // Reported once, still pending, and still tried: it goes once GitHub takes it.
    let tried = lock(&r.forge.reruns).len();
    pass_all(&r, end + 2 * RERUN_REPORT_MS).await;
    assert_eq!(pushes(&r).len(), 3, "reported once");
    assert_eq!(lock(&r.forge.reruns).len(), tried + 1);
    assert!(r.svc.ci_held("o/n", &url(70), Some(OTHER_HEAD)));
    lock(&r.forge.broken).clear();
    pass_all(&r, end + 2 * RERUN_REPORT_MS + PAUSE_POLL_MS).await;
    assert_eq!(lock(&r.forge.reruns).len(), tried + 2);
    r.forge
        .workflow(700, |w, _| {
            w.completed = true;
            w.conclusion = "success".into();
        })
        .unwrap();
    pass_all(&r, end + 2 * RERUN_REPORT_MS + 2 * PAUSE_POLL_MS).await;
    assert!(health(&r).held.is_empty());
    assert_eq!(pushes(&r).len(), 3);
    // One GitHub takes in time is not reported.
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    paused(&r, t).await;
    lock(&r.forge.broken).insert(700);
    pass_all(&r, end).await;
    lock(&r.forge.broken).clear();
    pass_all(&r, end + 15_000).await;
    pass_all(&r, end + 2 * RERUN_REPORT_MS).await;
    assert_eq!(lock(&r.forge.reruns).len(), 2);
    assert_eq!(pushes(&r).len(), 2);
}

#[tokio::test]
async fn a_rerun_still_going_after_hours_is_still_held() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    let end = t + PAUSE_MAX_MS + 1000;
    pass_all(&r, end).await;
    assert_eq!(*lock(&r.forge.reruns), vec![700]);
    pass_all(&r, end + 2 * LAND_RED_WAIT_MS).await;
    assert!(r.svc.ci_held("o/n", &url(70), Some(OTHER_HEAD)));
    assert_eq!(*lock(&r.forge.reruns), vec![700]);
}

#[tokio::test]
async fn a_pause_is_for_the_fix_as_it_is_when_the_pause_starts() {
    let new_fix = "6060606060606060606060606060606060606060";
    for k in 0..2 {
        let s = Scratch::new();
        let (r, _) = pausing(&s).await;
        let t = now_ms();
        r.svc.read_main_health("o/n", "main", t);
        let theirs = listed(70, "jesse/other70", OTHER_HEAD);
        if k == 0 {
            // The one found is now against another branch: there is no fix.
            let moved = OpenPull {
                base: "next".into(),
                ..fix()
            };
            set_open(&r, vec![moved, theirs]);
            assert!(r.svc.drive_pause("o/n", t).is_empty());
            assert!(lock(&r.forge.cancels).is_empty());
            assert_eq!(health(&r).pause, None);
            continue;
        }
        // Another pull request of a run is the fix now: the pause is for it, and spares its CI.
        other_pull(&r, 60);
        lock(&r.forge.workflows).last_mut().unwrap().1.head_sha = new_fix.into();
        let other = OpenPull {
            labels: vec!["main-fix".into()],
            ..listed(60, "jesse/other60", new_fix)
        };
        set_open(&r, vec![listed(50, "fix-a", FIX_HEAD), other, theirs]);
        let landing = PullLanding {
            head_sha: Some(new_fix.into()),
            head_ref: Some("jesse/other60".into()),
            ..fix_landing(CiVerdict::Pending, true)
        };
        set_pull(&r, 60, landing);
        assert_eq!(r.svc.drive_pause("o/n", t).len(), 1);
        assert_eq!(*lock(&r.forge.cancels), vec![700]);
        assert_eq!(health(&r).pause.unwrap().fix, url(60));
    }
}

#[tokio::test]
async fn a_pull_request_on_a_branch_name_a_run_used_before_is_not_the_runs() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let dir = r.svc.settings.run_dir("OTHER70");
    for recorded in [Some(url(69)), None] {
        update_run(&dir, |x| {
            x.landing = recorded.clone().map(|u| Landing::after_round(None, u))
        })
        .unwrap();
        let t = now_ms();
        r.svc.read_main_health("o/n", "main", t);
        assert_eq!(r.svc.drive_pause("o/n", t).len(), 1);
        assert!(lock(&r.forge.cancels).is_empty(), "{recorded:?}");
        r.svc
            .change_health("o/n", |h| (h.pause, h.paused_failure) = (None, None))
            .unwrap();
    }
    // A run still at work owns its branch's before it has recorded one.
    update_run(&dir, |x| x.status = RunStatus::Running).unwrap();
    r.svc.drive_pause("o/n", now_ms());
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
}

#[tokio::test]
async fn a_slow_sweep_stops_cancelling_when_its_pause_is_over() {
    // Each workflow run takes `ms` to read, and the fix closes while the first is.
    for (ms, closes, cancelled) in [
        (PAUSE_MAX_MS / 2 + 1, false, 1),
        (PAUSE_POLL_MS + 1, true, 0),
        (PAUSE_POLL_MS + 1, false, 3),
    ] {
        let s = Scratch::new();
        let (r, _) = pausing(&s).await;
        for id in [701, 702] {
            workflow(&r, id, "jesse/other70", OTHER_HEAD, 0);
        }
        let t = now_ms();
        r.svc.read_main_health("o/n", "main", t);
        *lock(&r.forge.slow) = Some((r.svc.known_red.skew.clone(), ms));
        if closes {
            let running = fix_landing(CiVerdict::Pending, true);
            lock(&r.forge.landing_next).insert(url(50), vec![Ok(running.clone())]);
            let closed = PullLanding {
                state: PrState::Closed,
                ..running
            };
            set_pull(&r, 50, closed);
        }
        r.svc.drive_pause("o/n", t);
        assert_eq!(lock(&r.forge.cancels).len(), cancelled, "{ms} {closes}");
    }
}

#[tokio::test]
async fn a_land_round_queued_before_the_pause_waits_for_its_own_cancelled_ci() {
    let s = Scratch::new();
    let (r, id) = pausing(&s).await;
    r.svc.set_main_red_ci_pause(false);
    let t = now_ms();
    let conflicting = PullLanding {
        mergeable: Mergeable::Conflicting,
        ..ready()
    };
    set_pull(&r, 7, conflicting);
    pass_all(&r, t).await;
    assert_eq!(last_round(&r, &id).auto.as_deref(), Some(AUTO_LAND));
    workflow(&r, 77, "jesse/red", HEAD, 0);
    r.svc.set_main_red_ci_pause(true);
    r.svc.drive_pause("o/n", t);
    assert!(lock(&r.forge.cancels).contains(&77));
    let waits = |r: &Rig| {
        assert!(r.svc.take_for_cloud(&s.notes()).is_none());
        let rec = r.svc.get(&id).unwrap();
        assert_eq!(rec.waiting_for.as_deref(), Some("ci pause o/n"));
        // The Studio's queue asks the same question.
        let dir = r.svc.settings.run_dir(&id);
        assert!(r.svc.mark_ci_pause_wait(&dir, &rec));
    };
    waits(&r);
    // The pause is over and the rerun under way: not yet.
    let end = t + PAUSE_MAX_MS + 1000;
    r.svc.drive_pause("o/n", end);
    assert_eq!(health(&r).pause, None);
    assert!(lock(&r.forge.reruns).contains(&77));
    waits(&r);
    r.forge.workflow(77, |w, _| w.completed = true).unwrap();
    r.svc.drive_pause("o/n", end + PAUSE_POLL_MS);
    assert_eq!(r.svc.take_for_cloud(&s.notes()).unwrap().run_id, id);
}

#[tokio::test]
async fn a_check_the_pause_cancelled_is_pending_and_starts_no_land_round() {
    let s = Scratch::new();
    let (r, id) = pausing(&s).await;
    // Its own CI is the one held.
    set_pull(
        &r,
        7,
        PullLanding {
            failing_checks: Vec::new(),
            unfinished: true,
            ..open(CiVerdict::Pending)
        },
    );
    workflow(&r, 77, "jesse/red", HEAD, 0);
    let t = now_ms();
    paused(&r, t).await;
    assert!(lock(&r.forge.cancels).contains(&77));
    lock(&r.forge.pulls).clear();
    let cancelled = PullLanding {
        failing_checks: vec!["test".into(), "docs".into()],
        ..open(CiVerdict::Red)
    };
    set_pull(&r, 7, cancelled);
    let quiet = |r: &Rig, sent: usize| {
        let rec = r.svc.get(&id).unwrap();
        assert_eq!(rec.rounds.len(), 1, "{:?}", rec.round());
        assert_eq!(land_rounds_used(&rec), 0);
        assert!(rec.attention.is_none());
        assert_eq!(landing(r, &id).verdict.as_deref(), Some("pending"));
        assert_eq!(pushes(r).len(), sent);
    };
    pass_all(&r, t + LAND_CHECK_EVERY_MS).await;
    quiet(&r, 1);
    // The pause over, its rerun under way: still pending, however long the head has been.
    let end = t + PAUSE_MAX_MS + 1000;
    pass_all(&r, end).await;
    assert!(lock(&r.forge.reruns).contains(&77));
    pass_all(&r, end + LAND_CHECK_EVERY_MS).await;
    quiet(&r, 2);
    // Finished: what its checks say counts again, at once.
    r.forge
        .workflow(77, |w, _| {
            w.completed = true;
            w.conclusion = "failure".into();
        })
        .unwrap();
    pass_all(&r, end + LAND_CHECK_EVERY_MS + PAUSE_POLL_MS).await;
    pass_all(&r, end + LAND_CHECK_EVERY_MS + PAUSE_POLL_MS + 1000).await;
    assert_eq!(last_round(&r, &id).auto.as_deref(), Some(AUTO_LAND));
}

#[tokio::test]
async fn no_land_round_starts_during_a_pause_but_the_fixs_own() {
    let s = Scratch::new();
    let (r, id) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    // Now it conflicts: a land round, once the pause is over.
    let conflicting = PullLanding {
        mergeable: Mergeable::Conflicting,
        ..ready()
    };
    set_pull(&r, 7, conflicting);
    pass_all(&r, t + LAND_CHECK_EVERY_MS).await;
    assert_eq!(rounds(&r, &id), 1);
    assert_eq!(
        landing(&r, &id).verdict.as_deref(),
        Some("ci pause: main's fix goes first")
    );
    assert!(!r.svc.land_paused("o/n", &url(50)), "the fix's goes");
    assert!(!r.svc.land_paused("o/other", &url(7)));
    pass_all(&r, t + PAUSE_MAX_MS + 1000).await;
    pass_all(&r, t + PAUSE_MAX_MS + 2000).await;
    assert_eq!(last_round(&r, &id).auto.as_deref(), Some(AUTO_LAND));
    assert!(last_round(&r, &id).started_at.is_none());
    // One already queued when a pause begins does not start either, and goes when it ends.
    r.svc
        .change_health("o/n", |h| {
            h.pause = Some(CiPause {
                since: rfc(t),
                until: rfc(t + 10 * PAUSE_MAX_MS),
                fix: url(50),
                checked_at: None,
            })
        })
        .unwrap();
    assert!(r.svc.take_for_cloud(&s.notes()).is_none());
    assert_eq!(
        r.svc.get(&id).unwrap().waiting_for.as_deref(),
        Some("ci pause o/n")
    );
    r.svc.change_health("o/n", |h| h.pause = None).unwrap();
    let taken = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(taken.run_id, id);
}

#[tokio::test]
async fn a_new_failure_gets_its_own_pause_and_an_unread_main_does_not() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    let t = now_ms();
    paused(&r, t).await;
    let first = health(&r).failure;
    r.svc.change_health("o/n", |h| h.pause = None).unwrap();
    // `main` cannot be read, then is red on the same: the same failure, no second pause.
    lock(&r.forge.cis).insert(format!("o/n {M1}"), Err("rate limit".into()));
    assert!(
        !r.svc
            .read_main_health("o/n", "main", t + MAIN_CHECK_EVERY_MS)
            .red
    );
    main_at(&r, M1, vec![check("test", &[A])], &[]);
    let h = r
        .svc
        .read_main_health("o/n", "main", t + 2 * MAIN_CHECK_EVERY_MS);
    assert!(h.red);
    assert_eq!(h.failure, first);
    assert!(r
        .svc
        .drive_pause("o/n", t + 2 * MAIN_CHECK_EVERY_MS)
        .is_empty());
    // Red on another test: another failure.
    main_at(&r, M2, vec![check("test", &[B])], &[]);
    r.svc
        .read_main_health("o/n", "main", t + 3 * MAIN_CHECK_EVERY_MS);
    assert!(!r
        .svc
        .drive_pause("o/n", t + 3 * MAIN_CHECK_EVERY_MS)
        .is_empty());
    assert!(health(&r).pause.is_some());
}

#[tokio::test]
async fn one_repositorys_failure_fix_and_pause_never_touch_another() {
    let s = Scratch::new();
    let (r, _) = pausing(&s).await;
    r.svc.set_main_red_repos(vec!["o/n".into(), "o/m".into()]);
    let m = |n: u64| format!("https://github.com/o/m/pull/{n}");
    // `o/m`: green, with the same branch, head and pull request numbers.
    lock(&r.forge.heads).insert("o/m main".into(), M1.into());
    set_ci(&r, "o/m", M1, Vec::new(), &[]);
    lock(&r.forge.open).insert(
        "o/m".into(),
        vec![OpenPull {
            url: m(70),
            ..listed(70, "jesse/other70", OTHER_HEAD)
        }],
    );
    lock(&r.forge.workflows).push((
        "o/m".into(),
        WorkflowRun {
            id: 4242,
            event: "pull_request".into(),
            head_branch: "jesse/other70".into(),
            head_sha: OTHER_HEAD.into(),
            attempt: 1,
            ..WorkflowRun::default()
        },
        WorkflowJobs {
            total: 4,
            ..WorkflowJobs::default()
        },
    ));
    let t = now_ms();
    r.svc.read_main_health("o/m", "main", t);
    paused(&r, t).await;
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
    let other = r.svc.health_record("o/m").unwrap();
    assert!(!other.red);
    assert_eq!((other.fix, other.pause), (None, None));
    assert!(other.held.is_empty());
    assert!(!r.svc.land_paused("o/m", &m(7)));
    assert!(!r.svc.ci_held("o/m", &m(70), Some(OTHER_HEAD)));
    assert_eq!(r.svc.main_red_note("o/m", now_ms()), None);
    // Red too, on its own failure with no fix: it borrows neither the fix nor the pause.
    set_ci(&r, "o/m", M1, vec![check("test", &[A])], &[]);
    let h = r.svc.read_main_health("o/m", "main", t + 1);
    assert!(h.red);
    assert_eq!(h.fix, None);
    assert!(r.svc.drive_pause("o/m", t + 1).is_empty());
    assert_eq!(*lock(&r.forge.cancels), vec![700]);
    // And reading it changed nothing of `o/n`'s.
    assert!(health(&r).pause.is_some());
}

// ---- WHAT GITHUB SAYS ---------------------------------------------------------------------------

#[test]
fn a_jobs_log_names_its_failing_tests_and_any_failure_it_does_not_name() {
    use crate::hostrun::sys::failures_in_log;
    let stamp = |l: &str| format!("2026-12-28T15:42:45.2865770Z {l}\n");
    let log = |lines: &[&str]| failures_in_log(&lines.iter().map(|l| stamp(l)).collect::<String>());
    // A trovato shard, as its log reads.
    let shard = log(&[
        "  CACHE_ON_FAILURE: false",
        "test it_is_fine ... ok <0.1s>",
        "test roles_get_machine_names ... FAILED <0.888s>",
        "failures:",
        "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 784 filtered out",
        "##[error]a target of shard 5 failed (above)",
        "##[error]the shard's integration tests failed (exit 1)",
        "##[error]Process completed with exit code 1.",
    ]);
    assert_eq!(shard.tests, vec!["roles_get_machine_names"]);
    assert_eq!(shard.unexplained, None);
    let slow = log(&[
        "##[error]trovato-kernel::file_scan_slot_test took 451.3 s, over twice the 207.9 s its \
         @target line in .config/slow-tests.txt reads",
        "##[error]Process completed with exit code 1.",
    ]);
    assert_eq!(slow.tests, vec!["trovato-kernel::file_scan_slot_test"]);
    assert_eq!(slow.unexplained, None);
    // nextest, in colour; a retried test may have passed.
    let next = log(&[
        "\u{1b}[31;1m        FAIL\u{1b}[0m [   1.204s] (3/9) jesse-bridge it::a",
        "     TIMEOUT [  60.0s] (4/9) jesse-bridge it::b",
        "     SIGABRT [   0.2s] (5/9) jesse-bridge it::c",
        "  TRY 1 FAIL [   0.2s] (6/9) jesse-bridge it::d",
        "        PASS [   0.2s] (7/9) jesse-bridge it::e",
        "        SLOW [> 60.0s] (8/9) jesse-bridge it::f",
    ]);
    assert_eq!(
        next.tests,
        vec![
            "jesse-bridge::it::a",
            "jesse-bridge::it::b",
            "jesse-bridge::it::c"
        ]
    );
    assert_eq!(next.retried, vec!["jesse-bridge::it::d"]);
    assert_eq!(next.unexplained, None);
    for own in [
        "##[error]The changelog has no fragment",
        "error: could not compile `n` (lib) due to 1 previous error",
        "error: test failed: process didn't exit successfully (signal: 6, SIGABRT)",
        "test result: FAILED. 8 passed; 2 failed; 0 ignored",
    ] {
        let l = log(&["test a_known_one ... FAILED", own]);
        assert!(l.unexplained.is_some(), "{own}");
    }
}

#[test]
fn a_jobs_log_tells_binaries_and_failed_steps_apart() {
    use crate::hostrun::sys::failures_in_log;
    let tests = |lines: &[&str]| failures_in_log(&lines.join("\n")).tests;
    for (running, name) in [
        ("     Running tests/x_test.rs (bundle::x_test)", "x_test::a"),
        (
            "     Running tests/x_test.rs (target/debug/deps/x_test-0f3a9c1b2d4e5f60)",
            "x_test::a",
        ),
        (
            "     Running unittests src/lib.rs (target/debug/deps/n-0f3a9c1b2d4e5f60)",
            "n::a",
        ),
        ("   Doc-tests n", "n::a"),
    ] {
        assert_eq!(tests(&[running, "test a ... FAILED"]), vec![name]);
    }
    assert_eq!(
        tests(&[
            "        FAIL [   1.2s] (1/2) n::one same",
            "        FAIL [   1.2s] (2/2) n::two same",
        ]),
        vec!["n::one::same", "n::two::same"]
    );
    // One step fails on a test it names; a second one says nothing of why.
    let exit = "##[error]Process completed with exit code 1.";
    let known = failures_in_log(&["test a ... FAILED", exit].join("\n"));
    assert_eq!(known.unexplained, None);
    let more = failures_in_log(&["test a ... FAILED", exit, "some-check: bad", exit].join("\n"));
    assert!(more.unexplained.is_some());
}

#[test]
fn githubs_answers_are_read_whole_or_refused() {
    use crate::hostrun::sys::{parse_open_pulls, parse_workflow_jobs, parse_workflow_run};
    let jobs = parse_workflow_jobs(&json!({ "total_count": 4, "jobs": [
        { "name": "test", "status": "in_progress", "conclusion": null },
        { "name": "lint", "status": "queued", "conclusion": null },
        { "name": "docs", "status": "waiting", "conclusion": null },
        { "name": "flake", "status": "completed", "conclusion": "skipped" },
    ]}))
    .unwrap();
    assert_eq!(
        (jobs.started, jobs.total),
        (1, 3),
        "a skipped job never runs"
    );
    assert!(parse_workflow_jobs(&json!({ "total_count": 120, "jobs": [] })).is_err());
    let w = parse_workflow_run(&json!({
        "id": 5, "name": "CI", "path": ".github/workflows/ci.yml", "event": "pull_request",
        "status": "completed", "conclusion": "cancelled", "head_branch": "b", "head_sha": "c",
        "run_attempt": 2,
    }))
    .unwrap();
    assert_eq!(
        (w.id, w.completed, w.conclusion.as_str(), w.attempt),
        (5, true, "cancelled", 2)
    );
    assert!(parse_workflow_run(&json!({ "id": 5 })).is_err());
    let p = json!({
        "number": 50, "url": url(50), "title": "t", "body": "b", "labels": [{ "name": "main-fix" }],
        "isDraft": false, "headRefName": "fix-a", "headRefOid": FIX_HEAD, "baseRefName": "main",
        "isCrossRepository": false,
    });
    let got = parse_open_pulls(&json!([p])).unwrap();
    assert_eq!(got[0].labels, vec!["main-fix"]);
    assert!(!got[0].draft);
    assert!(
        parse_open_pulls(&json!([{ "number": 50 }])).is_err(),
        "a draft flag that is not there is not a no"
    );
    let v = json!({
        "state": "OPEN", "baseRefName": "main", "title": "T", "body": "B",
        "statusCheckRollup": [
            { "name": "test", "status": "COMPLETED", "conclusion": "FAILURE" },
            { "name": "lint", "status": "IN_PROGRESS" },
        ],
    });
    let p = crate::hostrun::sys::parse_pull_landing(&v).unwrap();
    assert_eq!(p.ci, CiVerdict::Red);
    assert!(p.unfinished, "red, and one still runs");
    assert_eq!(
        (p.title.as_deref(), p.body.as_deref()),
        (Some("T"), Some("B"))
    );
}

#[test]
fn a_squash_message_carries_no_marker_that_skips_ci() {
    for (from, to) in [
        ("Add a tile [Skip CI]", "Add a tile"),
        ("a [ci skip] b ***NO_CI*** c", "a  b  c"),
        ("[skip [skip ci]ci]x", "x"),
        ("What.\n\nSkip-Checks: true", "What."),
        ("Ünïcode [no ci] stays", "Ünïcode  stays"),
    ] {
        assert_eq!(knownred::without_ci_skips(from), to);
    }
}
