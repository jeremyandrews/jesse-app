use super::*;
use crate::devjob::{
    build_cloud_job, plan_start, render_report_for, render_report_with, report_rel_path,
    report_rel_path_stem, timeout_reduced_note, tool_descriptors, tool_descriptors_with_studio,
    with_cloud, Agent, ChainExtras, DevJobReport, DevJobToml, JobView, ReportInput, SpecAnnotation,
    StartPlan, TOOL_CANCEL, TOOL_START,
};
use crate::random_hex;

// ---- fixtures --------------------------------------------------------------------------

fn deny() -> Vec<String> {
    CloudSettings::default().merge_deny
}

fn args(v: Value) -> DevJobArgs {
    serde_json::from_value(v).unwrap()
}

fn plan(v: Value) -> Result<StartPlan, String> {
    plan_start(args(v), Agent::Claude)
}

fn cloud_start(v: Value) -> CloudStart {
    match plan(v) {
        Ok(StartPlan::Cloud(c)) => c,
        other => panic!("not a cloud start: {other:?}"),
    }
}

fn view(name: &str, created: u64, suspended: bool, finished: Option<bool>) -> JobView {
    JobView {
        name: name.into(),
        slug: name.into(),
        created_ms: created,
        started_ms: None,
        suspended,
        finished,
        finished_ms: None,
        reported: false,
        outcome: None,
        report_path: None,
        pull_request: None,
        origin: "turn".into(),
        spec: SpecAnnotation::default(),
        config_map: None,
        active_deadline_secs: None,
        failure_reason: None,
        run_id: Some(name.into()),
        cancelled: false,
        strand: None,
        strand_id: None,
    }
}

fn worker(name: &str, busy: bool, idle_min: u64, expires_min: Option<u64>) -> PoolWorker {
    PoolWorker {
        name: format!("kcb-{name}-1"),
        run: name.into(),
        ready: true,
        busy,
        idle_for: Duration::from_secs(idle_min * 60),
        expires_in: expires_min.map(|m| Duration::from_secs(m * 60)),
        age: None,
        job_left: None,
    }
}

/// [`worker`] with an age kc-burst reported, so [`remaining_life`] uses it rather than
/// `expires_in`.
fn aged_worker(name: &str, age_min: u64) -> PoolWorker {
    PoolWorker {
        age: Some(Duration::from_secs(age_min * 60)),
        ..worker(name, false, 0, None)
    }
}

const IDLE: Duration = Duration::from_secs(10 * 60);

/// The Jobs a [`Placement`] resumes, in order.
fn jobs(p: &Placement) -> Vec<&str> {
    p.resume.iter().map(|(j, _)| j.as_str()).collect()
}

// ---- settings ----------------------------------------------------------------------------

#[test]
fn the_cloud_is_off_by_default_and_the_deny_list_is_always_seeded() {
    let s = CloudSettings::default();
    assert!(!s.enabled);
    assert_eq!(s.namespace, "jesse-dev");
    assert_eq!(s.max_concurrent, 2);
    assert_eq!(s.burst_size, "g-4vcpu-16gb");
    assert_eq!(
        s.merge_deny,
        ["tag1consulting/scolta*", "tag1consulting/goose"]
    );
    assert_eq!(s.max_timeout_minutes, 1275);
    assert_eq!(s.worker_life_minutes, 1440);
    assert!(s.problems(false).is_empty(), "off asks for nothing");
    // The defaults fit exactly: 1275 + 30 (finish) + 120 (merge waits) + 15 (boot) = 1440, so
    // enabling the cloud with nothing else overridden never trips the fit refusal.
    let mut enabled = s.clone();
    enabled.enabled = true;
    let p = enabled.problems(true).join("\n");
    assert!(
        !p.contains("more than worker_life_minutes"),
        "the shipped defaults must fit: {p}"
    );
    // A config's own list adds to the seed and never replaces it.
    let t: DevJobToml = toml::from_str(
        "enabled = true\n[cloud]\nenabled = true\nmerge_deny = [\"acme/secret\", \"tag1consulting/goose\"]\n",
    )
    .unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    assert_eq!(
        s.merge_deny,
        [
            "tag1consulting/scolta*",
            "tag1consulting/goose",
            "acme/secret"
        ]
    );
    assert_eq!(s.kubeconfig, PathBuf::from("/home/u/.kube/kc1-devjob.yaml"));
    assert_eq!(
        s.ledger,
        PathBuf::from("/home/u/.jesse-bridge/devjob-cloud-ledger.json")
    );
    // A config without the resource keys gets the defaults sized for the 16 GB worker.
    assert_eq!(s.job_memory_gi, 14);
    assert_eq!(s.job_memory_request_gi, 12);
    assert_eq!(s.job_cpu, 4);
    assert_eq!(s.job_cpu_request, 3);
    assert_eq!(s.max_timeout_minutes, 1275);
    assert!(s.resource_problems().is_empty());
    // An unknown key is an error, as everywhere in [devjob].
    assert!(toml::from_str::<DevJobToml>("[cloud]\nnamespace_typo = 1\n").is_err());
}

#[test]
fn the_job_resources_and_time_cap_are_read_from_config() {
    let t: DevJobToml = toml::from_str(
        "[cloud]\nburst_size = \"g-8vcpu-32gb\"\njob_memory_gi = 30\njob_memory_request_gi = 28\n\
         job_cpu = 8\njob_cpu_request = 7\nmax_agent_minutes = 300\n",
    )
    .unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    assert_eq!(
        s.job_resources(),
        JobResources {
            memory_gi: 30,
            memory_request_gi: 28,
            cpu: 8,
            cpu_request: 7,
        }
    );
    // Bridge 0.219.0's name for the cap still sets it.
    assert_eq!(s.max_timeout_minutes, 300);
    assert!(s.resource_problems().is_empty());
    // The cloud's own cap: absent is the cap itself (DJ67), more is capped.
    let cap = |asked| cloud_capped_timeout_minutes(asked, s.max_timeout_minutes);
    assert_eq!(cap(None), 300);
    assert_eq!(cap(Some(280)), 280);
    assert_eq!(cap(Some(900)), 300);
    assert_eq!(
        cloud_capped_timeout_minutes(Some(400), CloudSettings::default().max_timeout_minutes),
        400
    );
    assert_eq!(
        cloud_capped_timeout_minutes(Some(600), CloudSettings::default().max_timeout_minutes),
        600
    );
    assert_eq!(
        cloud_capped_timeout_minutes(Some(2000), CloudSettings::default().max_timeout_minutes),
        1275
    );
}

/// DJ68: a burst worker may live 24 hours, kc-burst's `max_ttl` and the reaper's `--max-age`
/// once the companion k3s change raises them from 12, so a cloud run's default and cap rise by
/// the same formula: 1440 less the 15 minute boot, the 30 minute finish and the 120 minutes of
/// merge waits. The bridge still caps at kc-burst's own `max_ttl` as its config says, so with
/// the live config still at 12 hours nothing changes until it is raised.
#[test]
fn a_burst_worker_may_live_a_day_and_the_cloud_cap_follows() {
    assert_eq!(MAX_WORKER_LIFE_MINUTES, 1440);
    assert_eq!(DEFAULT_WORKER_LIFE_MINUTES, 1440);
    assert_eq!(DEFAULT_MAX_TIMEOUT_MINUTES, 1275);
    assert_eq!(
        DEFAULT_WORKER_LIFE_MINUTES
            - BOOT_ALLOWANCE_MINUTES
            - FINISH_ALLOWANCE_SECS / 60
            - MERGE_WAITS_MINUTES,
        DEFAULT_MAX_TIMEOUT_MINUTES
    );
    let day = CloudSettings {
        kc_burst_max_ttl_minutes: Some(1440),
        ..CloudSettings::default()
    };
    assert_eq!(day.effective_worker_life_minutes(), 1440);
    assert_eq!(day.effective_max_timeout_minutes(), 1275);
    assert_eq!(day.max_deadline_secs(), 1425 * 60);
    // kc-burst's live config still at 12 hours: exactly today's numbers.
    let twelve = CloudSettings {
        kc_burst_max_ttl_minutes: Some(720),
        ..CloudSettings::default()
    };
    assert_eq!(twelve.effective_worker_life_minutes(), 720);
    assert_eq!(twelve.effective_max_timeout_minutes(), 555);
}

/// DJ68: the longer deadline raises each fresh run's worst case under the daily cost cap, but at
/// the live config's numbers (`s-8vcpu-32gb-amd` at 0.23 EUR an hour, a 45 EUR cap, a 240
/// minute first TTL, two runs at once) the cap still admits every run `max_concurrent` allows,
/// as it did with a 12 hour worker; so does the shipped default config.
#[test]
fn a_day_long_worker_admits_as_many_concurrent_runs_under_the_cost_cap() {
    // How many fresh runs the cap admits from an empty day, through the runtime's own admission
    // ([`CloudRuntime::admit`] with [`CloudRuntime::fresh_worker_secs`]), each admitted run's
    // worst case added to the reserve as `carry_out` adds it; and one run's worst case in EUR.
    fn admit_all(s: CloudSettings) -> (usize, f64) {
        let base = std::env::temp_dir().join(format!("jesse-cloud-day-{}", random_hex()));
        let rt = CloudRuntime::new(
            CloudSettings {
                ledger: base.join("ledger.json"),
                ..s
            },
            Arc::new(Extends::default()),
        );
        let up_secs = rt.fresh_worker_secs();
        let worst = rt.settings.up_cost() + secs_eur(up_secs, rt.settings.hourly_cost_eur);
        let mut reserve = Reserve::default();
        let mut admitted = 0;
        while rt.admit(rt.settings.up_cost(), &reserve, up_secs).unwrap() {
            reserve.admit(up_secs);
            admitted += 1;
            assert!(admitted < 100);
        }
        let _ = std::fs::remove_dir_all(&base);
        (admitted, worst)
    }
    let live = |life: u64| CloudSettings {
        hourly_cost_eur: 0.23,
        daily_cost_cap_eur: 45.0,
        burst_ttl_minutes: 240,
        max_concurrent: 2,
        kc_burst_max_ttl_minutes: Some(life),
        ..CloudSettings::default()
    };
    let shipped = |life: u64| CloudSettings {
        kc_burst_max_ttl_minutes: Some(life),
        ..CloudSettings::default()
    };
    for (name, twelve, day) in [
        ("live", live(720), live(1440)),
        ("shipped", shipped(720), shipped(1440)),
    ] {
        let slots = day.max_concurrent;
        let (n12, w12) = admit_all(twelve);
        let (n24, w24) = admit_all(day);
        assert!(w24 > w12, "{name}: {w12} then {w24}");
        assert!(n24 < n12, "{name}: fewer fit in a day, {n12} then {n24}");
        assert!(
            n12.min(slots) == slots && n24.min(slots) == slots,
            "{name}: every slot is still admitted, {n12} then {n24} of {slots}"
        );
    }
    // The live numbers, named: 3.02 EUR a run and 14 runs with a 12 hour worker, 5.78 EUR and
    // 7 runs with a day.
    let (n, w) = admit_all(live(720));
    assert!((w - 3.017).abs() < 0.01 && n == 14, "{w} {n}");
    let (n, w) = admit_all(live(1440));
    assert!((w - 5.777).abs() < 0.01 && n == 7, "{w} {n}");
}

/// A config written for a 12 hour worker that names `worker_life_minutes` and no
/// `max_timeout_minutes` still boots: the cap follows the life it names, not the day long default.
#[test]
fn a_named_worker_life_with_no_cap_gets_the_cap_that_life_fits() {
    for (life, cap) in [(720, 555), (480, 315), (1440, 1275)] {
        let t: DevJobToml = toml::from_str(&format!(
            "enabled = true\n[cloud]\nenabled = true\nworker_life_minutes = {life}\n"
        ))
        .unwrap();
        let s = CloudSettings::from_toml(t.cloud, "/home/u");
        assert_eq!(s.max_timeout_minutes, cap, "{life}");
        assert_eq!(max_timeout_for_life(life), cap);
        let p = s.problems(true).join("\n");
        assert!(!p.contains("more than worker_life_minutes"), "{life}: {p}");
    }
    // A cap named beside it is kept as written, and checked as before.
    let t: DevJobToml = toml::from_str(
        "[cloud]\nenabled = true\nworker_life_minutes = 720\nmax_timeout_minutes = 600\n",
    )
    .unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    assert_eq!(s.max_timeout_minutes, 600);
    assert!(s
        .problems(true)
        .join("\n")
        .contains("more than worker_life_minutes (720)"));
}

#[test]
fn a_config_pinned_to_the_8gb_worker_keeps_a_job_that_fits_it() {
    // Only burst_size, as configs written before the resources came from config.
    let t: DevJobToml =
        toml::from_str("[cloud]\nenabled = true\nburst_size = \"s-4vcpu-8gb-intel\"\n").unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    assert_eq!(s.job_resources(), SMALL_WORKER_RESOURCES);
    assert_eq!(s.job_memory_request_gi, 6);
    assert_eq!(s.job_memory_gi, 7);
    assert!(
        s.resource_problems().is_empty(),
        "{:?}",
        s.resource_problems()
    );
    // The default size gets the 16 GB defaults.
    assert_eq!(
        CloudSettings::default().job_resources(),
        JobResources {
            memory_gi: 14,
            memory_request_gi: 12,
            cpu: 4,
            cpu_request: 3,
        }
    );
    // A request the named worker cannot hold is refused by name.
    let t: DevJobToml = toml::from_str(
        "[cloud]\nburst_size = \"s-4vcpu-8gb-intel\"\njob_memory_gi = 14\njob_memory_request_gi = 12\n\
         job_cpu = 8\njob_cpu_request = 6\n",
    )
    .unwrap();
    let p = CloudSettings::from_toml(t.cloud, "/home/u")
        .resource_problems()
        .join("\n");
    assert!(
        p.contains("job_memory_request_gi 12 does not fit burst_size \"s-4vcpu-8gb-intel\" (8 GB)"),
        "{p}"
    );
    assert!(
        p.contains("job_cpu_request 6 does not fit burst_size \"s-4vcpu-8gb-intel\" (4 vCPU)"),
        "{p}"
    );
    assert_eq!(size_shape("g-4vcpu-16gb"), (Some(16), Some(4)));
    assert_eq!(size_shape("custom"), (None, None));
}

#[test]
fn the_job_resources_are_refused_when_inconsistent() {
    let t: DevJobToml = toml::from_str(
        "[cloud]\nenabled = true\njob_memory_gi = 8\njob_memory_request_gi = 10\n\
         job_cpu = 2\njob_cpu_request = 3\n",
    )
    .unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    let p = s.problems(true).join("\n");
    for needle in [
        "job_memory_request_gi 10 is above job_memory_gi 8",
        "job_cpu_request 3 is above job_cpu 2",
    ] {
        assert!(p.contains(needle), "{needle} missing from:\n{p}");
    }
    let t: DevJobToml = toml::from_str(
        "[cloud]\nenabled = true\njob_memory_gi = 0\njob_memory_request_gi = 0\n\
         job_cpu = 0\njob_cpu_request = 0\n",
    )
    .unwrap();
    let p = CloudSettings::from_toml(t.cloud, "/home/u")
        .problems(true)
        .join("\n");
    for key in [
        "job_memory_gi",
        "job_memory_request_gi",
        "job_cpu",
        "job_cpu_request",
    ] {
        assert!(
            p.contains(&format!("{key} must be at least 1")),
            "{key} missing from:\n{p}"
        );
    }
}

#[test]
fn the_cloud_refuses_to_boot_on_each_problem_by_name() {
    let t: DevJobToml = toml::from_str(
        "[cloud]\nenabled = true\nkubeconfig = \"/nonexistent/kc.yaml\"\nimage_pin = \"ghcr.io/x:latest\"\n\
         kc_burst = \"/nonexistent/kc-burst\"\nmax_concurrent = 0\nburst_ttl_minutes = 1600\n\
         daily_cost_cap_eur = 0.0\nmerge_deny = [\"not a pattern\"]\nmax_timeout_minutes = 0\n\
         worker_life_minutes = 1500\n",
    )
    .unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    let p = s.problems(false).join("\n");
    for needle in [
        "needs [devjob] enabled",
        "kubeconfig /nonexistent/kc.yaml is unreadable",
        "is not pinned by digest",
        "max_concurrent must be at least 1",
        "kc_burst /nonexistent/kc-burst is not a file",
        "burst_ttl_minutes must be 30 to worker_life_minutes (1500), not 1600",
        "daily_cost_cap_eur must be above 0",
        "merge_deny \"not a pattern\"",
        "max_timeout_minutes must be at least 1",
        "worker_life_minutes must be 1440 or less: raise the burst system's own limits first",
    ] {
        assert!(p.contains(needle), "{needle} missing from:\n{p}");
    }
    // With [devjob] on, only the "needs" line goes.
    assert!(!s
        .problems(true)
        .join("\n")
        .contains("needs [devjob] enabled"));
    // A worker_life_minutes under the minimum (the boot allowance + the finish allowance + the
    // merge waits + 1 minute for the agent, 166) is refused too.
    let short = CloudSettings {
        enabled: true,
        worker_life_minutes: 165,
        ..CloudSettings::default()
    };
    assert!(short
        .problems(true)
        .join("\n")
        .contains("worker_life_minutes must be at least 166 minutes"));
    let floor = CloudSettings {
        enabled: true,
        worker_life_minutes: 166,
        max_timeout_minutes: 1,
        ..CloudSettings::default()
    };
    assert!(!floor
        .problems(true)
        .join("\n")
        .contains("worker_life_minutes must be at least"));
}

#[test]
fn the_cloud_refuses_a_timeout_and_worker_life_combination_that_does_not_fit() {
    // At the boundary: 555 + 30 + 120 + 15 = 720, exactly worker_life_minutes. Not refused.
    let fits = CloudSettings {
        enabled: true,
        max_timeout_minutes: 555,
        worker_life_minutes: 720,
        ..CloudSettings::default()
    };
    assert!(!fits
        .problems(true)
        .join("\n")
        .contains("more than worker_life_minutes"));
    // One minute over the boundary: refused, naming the numbers.
    let over = CloudSettings {
        enabled: true,
        max_timeout_minutes: 556,
        worker_life_minutes: 720,
        ..CloudSettings::default()
    };
    let p = over.problems(true).join("\n");
    assert!(
        p.contains(
            "max_timeout_minutes (556) + the finish allowance (30) + the merge waits \
                    (120) + a 15 minute boot allowance = 721 minutes, more than \
                    worker_life_minutes (720)"
        ),
        "{p}"
    );
}

#[test]
fn worker_life_minutes_is_refused_above_the_ceiling_and_accepted_at_it() {
    let over = CloudSettings {
        enabled: true,
        worker_life_minutes: 1441,
        max_timeout_minutes: 1,
        ..CloudSettings::default()
    };
    assert!(over
        .problems(true)
        .join("\n")
        .contains("worker_life_minutes must be 1440 or less"));
    let at = CloudSettings {
        enabled: true,
        worker_life_minutes: 1440,
        ..CloudSettings::default()
    };
    assert!(!at
        .problems(true)
        .join("\n")
        .contains("worker_life_minutes must be"));
}

#[test]
fn burst_ttl_minutes_is_capped_at_worker_life_minutes_not_a_fixed_number() {
    let over = CloudSettings {
        enabled: true,
        worker_life_minutes: 600,
        burst_ttl_minutes: 601,
        ..CloudSettings::default()
    };
    let p = over.problems(true).join("\n");
    assert!(
        p.contains("burst_ttl_minutes must be 30 to worker_life_minutes (600), not 601"),
        "{p}"
    );
    let equal = CloudSettings {
        enabled: true,
        worker_life_minutes: 600,
        burst_ttl_minutes: 600,
        ..CloudSettings::default()
    };
    assert!(!equal
        .problems(true)
        .join("\n")
        .contains("burst_ttl_minutes must be"));
}

#[test]
fn the_cloud_server_runs_with_kc1s_cluster_settings() {
    let home = DevJobSettings::default();
    let c = CloudSettings {
        enabled: true,
        image_pin: Some(format!(
            "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:{}",
            "a".repeat(64)
        )),
        ..CloudSettings::default()
    };
    let s = c.cluster_settings(&home);
    assert_eq!(s.namespace, "jesse-dev");
    assert_eq!(Some(s.image), c.image_pin);
    assert_eq!(s.max_concurrent, 2);
    assert_eq!(s.kubeconfig, c.kubeconfig);
    assert!(!s.cloud.enabled, "the cloud server has no cloud of its own");
    // What the ledger commits for an up: its 4 hour TTL.
    assert!((c.up_cost() - 0.0767 * 4.0).abs() < 1e-9);
}

#[test]
fn the_cloud_timeout_defaults_to_its_own_max_and_is_capped_there_not_at_the_clusters() {
    // DJ67: no timeout named is the cloud's own cap, not the cluster's 120 minute default.
    assert_eq!(cloud_capped_timeout_minutes(None, 315), 315);
    assert_eq!(cloud_capped_timeout_minutes(None, 60), 60);
    assert_eq!(cloud_capped_timeout_minutes(Some(200), 315), 200);
    // Under the cloud's own 315: granted in full.
    assert_eq!(cloud_capped_timeout_minutes(Some(300), 315), 300);
    // Over the cloud's own cap: capped there, whatever the cluster's.
    assert_eq!(cloud_capped_timeout_minutes(Some(10_000), 315), 315);
}

// ---- routing -----------------------------------------------------------------------------

#[test]
fn host_cloud_routes_a_strand_item_a_draft_or_a_free_prompt() {
    let item =
        cloud_start(json!({ "host": "cloud", "strand": "Gd", "item_id": "GD5", "merge": true }));
    assert_eq!(
        item.kind,
        CloudKind::Item {
            strand: "Gd".into(),
            item_id: "GD5".into(),
            repo: None
        }
    );
    assert_eq!(item.merge, Some(true));
    let d = cloud_start(
        json!({ "host": "cloud", "draft": "Projects/drafts/x.md", "repo": "o/n",
                                "test_command": "cargo test", "timeout_minutes": 30 }),
    );
    assert_eq!(
        d.kind,
        CloudKind::Draft {
            draft: "Projects/drafts/x.md".into(),
            repo: Some("o/n".into())
        }
    );
    assert_eq!(d.merge, None, "absent defers to the draft's devjob-merge");
    assert_eq!(d.test_command.as_deref(), Some("cargo test"));
    let f = cloud_start(json!({ "host": "cloud", "repo": "o/n", "prompt": "Fix it.",
                                "branch_slug": "fix-it", "agent": "codex" }));
    match f.kind {
        CloudKind::Free(spec) => {
            assert_eq!(spec.repo, "o/n");
            assert_eq!(spec.agent, Agent::Codex);
            assert_eq!(spec.branch_slug, "fix-it");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn host_cloud_refuses_what_the_cloud_cannot_do() {
    for (v, needle) in [
        (
            json!({ "host": "cloud", "prompt": "x", "branch_slug": "x" }),
            "repo is missing",
        ),
        (
            json!({ "host": "cloud", "repo": "local/scratch", "prompt": "x", "branch_slug": "x" }),
            "local repositories run only on the Studio",
        ),
        (
            json!({ "host": "cloud", "repo": "o/n", "prompt": "x", "branch_slug": "x", "again": true }),
            "again applies only",
        ),
        // A reviewer is the Studio's to check, by the Studio's words.
        (
            json!({ "host": "cloud", "repo": "o/n", "prompt": "x", "branch_slug": "x", "reviewer": "codex", "reviewers": ["glm"] }),
            "pass reviewer or reviewers, not both",
        ),
        // A free prompt may name its strand item, but still names its repository.
        (
            json!({ "host": "cloud", "strand": "Gd", "item_id": "GD5", "prompt": "x" }),
            "repo is missing",
        ),
        (
            json!({ "host": "cloud", "strand": "Gd", "item_id": "GD5", "branch_slug": "x" }),
            "takes its prompt and model from the file",
        ),
        (
            json!({ "host": "cloud", "strand": "Gd" }),
            "strand and item_id go together",
        ),
        (
            json!({ "host": "cloud", "draft": "a.md", "strand": "Gd" }),
            "strand and item_id go together",
        ),
        (
            json!({ "host": "cloud", "draft": "a.md", "agent": "llama" }),
            "is not one of claude",
        ),
        (
            json!({ "host": "cloud", "draft": "a.md", "timeout_minutes": 0 }),
            "at least 1",
        ),
        (json!({ "host": "moon" }), "is not cluster, studio or cloud"),
    ] {
        let e = plan(v.clone()).unwrap_err();
        assert!(e.contains(needle), "{v}: {e}");
    }
    // A cloud run is reviewed as a Studio run is: the reviewer and the focus go to the run's
    // creation, which resolves and checks them; `none` is no review.
    for (who, focus) in [("none", None), ("codex", Some("the bounds"))] {
        let mut v = json!({ "host": "cloud", "repo": "o/n", "prompt": "x", "branch_slug": "x", "reviewer": who });
        if let Some(f) = focus {
            v["review_focus"] = json!(f);
        }
        let c = cloud_start(v);
        assert_eq!(c.reviewer, Some(who.into()));
        assert_eq!(c.review_focus.as_deref(), focus);
    }
}

#[test]
fn merge_belongs_to_the_cloud_and_the_studio_and_the_cluster_path_is_unchanged_without_it() {
    for host in [json!(null), json!("cluster")] {
        let mut v = json!({ "repo": "o/n", "prompt": "x", "branch_slug": "x", "merge": true });
        if !host.is_null() {
            v["host"] = host.clone();
        }
        let e = plan(v).unwrap_err();
        assert!(
            e.contains("merge applies only with host \"studio\" or \"cloud\""),
            "{host}: {e}"
        );
    }
    // A Studio start carries it to the run's merge decision.
    for m in [true, false] {
        let v = json!({ "host": "studio", "repo": "o/n", "prompt": "x", "branch_slug": "x",
                        "merge": m });
        match plan(v).unwrap() {
            StartPlan::Studio { merge, .. } => assert_eq!(merge, Some(m)),
            other => panic!("{other:?}"),
        }
    }
    // Without merge, no host is the cluster, exactly as before.
    match plan(json!({ "repo": "o/n", "prompt": "x", "branch_slug": "x" })).unwrap() {
        StartPlan::Cluster(spec) => assert_eq!(spec.repo, "o/n"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_draft_declares_where_it_may_run() {
    let d = |host: &str| format!("---\nstrand: Gd\n{host}---\n# x\n");
    assert_eq!(DraftHost::of(&d("")), DraftHost::Unset);
    assert_eq!(
        DraftHost::of(&d("devjob-host: studio\n")),
        DraftHost::Studio
    );
    assert_eq!(DraftHost::of(&d("devjob-host: cloud\n")), DraftHost::Cloud);
    assert_eq!(DraftHost::of(&d("devjob-host: \"any\"\n")), DraftHost::Any);
    assert_eq!(
        DraftHost::of(&d("devjob-host: cluster\n")),
        DraftHost::Other
    );
    let capable: Vec<bool> = [
        "",
        "devjob-host: studio\n",
        "devjob-host: cloud\n",
        "devjob-host: any\n",
    ]
    .iter()
    .map(|h| DraftHost::of(&d(h)).cloud_capable())
    .collect();
    assert_eq!(capable, [false, false, true, true]);
    let drains: Vec<bool> = [
        "",
        "devjob-host: studio\n",
        "devjob-host: cloud\n",
        "devjob-host: any\n",
    ]
    .iter()
    .map(|h| DraftHost::of(&d(h)).drains_to_cloud())
    .collect();
    assert_eq!(
        drains,
        [false, false, false, true],
        "only any drains; no declaration keeps today's queue"
    );
    let e = check_cloud_capable("Projects/drafts/x.md", &d("devjob-host: studio\n")).unwrap_err();
    assert!(e.contains("does not say devjob-host: cloud or any"), "{e}");
    assert!(draft_merge(&d("devjob-merge: true\n")));
    assert!(!draft_merge(&d("devjob-merge: yes\n")));
    assert!(!draft_merge(&d("")));
}

// ---- the deny list and the merge decision -------------------------------------------------

#[test]
fn the_deny_list_matches_exact_names_and_prefixes_without_case() {
    let deny = deny();
    for r in [
        "tag1consulting/scolta",
        "tag1consulting/scolta-php",
        "tag1consulting/scolta.js",
        "Tag1Consulting/Scolta-Drupal",
        "tag1consulting/goose",
        "TAG1CONSULTING/GOOSE",
    ] {
        assert!(denied_by(r, &deny).is_some(), "{r}");
    }
    for r in [
        "tag1consulting/goose-eggs",
        "tag1consulting/gooses",
        "tag1consulting/scol",
        "jeremyandrews/trovato",
        "other/scolta",
    ] {
        assert_eq!(denied_by(r, &deny), None, "{r}");
    }
    assert!(valid_deny_pattern("tag1consulting/scolta*"));
    assert!(valid_deny_pattern("acme/*"));
    assert!(valid_deny_pattern("acme/x.y_z"));
    for bad in ["acme", "acme/", "/x", "acme/x y", "a*/b", "acme/x/y"] {
        assert!(!valid_deny_pattern(bad), "{bad}");
    }
}

#[test]
fn a_run_merges_only_when_asked_and_never_on_the_deny_list() {
    let deny = deny();
    assert_eq!(
        merge_decision("jeremyandrews/trovato", true, &deny),
        MergeDecision::AtGreen
    );
    assert_eq!(
        merge_decision("jeremyandrews/trovato", false, &deny),
        MergeDecision::No
    );
    assert_eq!(
        merge_decision("tag1consulting/scolta-wp", true, &deny),
        MergeDecision::Denied("tag1consulting/scolta*".into())
    );
    assert_eq!(
        merge_decision("tag1consulting/goose", false, &deny),
        MergeDecision::No
    );
    // What the Job is given.
    assert_eq!(MergeDecision::AtGreen.auto_merge_env(), "true");
    assert_eq!(MergeDecision::No.auto_merge_env(), "");
    assert_eq!(MergeDecision::Denied("x/y".into()).auto_merge_env(), "");
    assert_eq!(
        MergeDecision::Denied("x/y".into()).annotation(),
        "denied: x/y"
    );
}

#[test]
fn the_cloud_job_carries_the_merge_guard_and_the_pool_and_nothing_of_the_home_cluster() {
    let spec = DevJobSpec::validate(
        // Two hours, named since DJ68 made the cluster's default 12.
        args(
            json!({ "repo": "tag1consulting/goose", "prompt": "x", "branch_slug": "gd5-x", "timeout_minutes": 120 }),
        ),
        Agent::Claude,
    )
    .unwrap();
    let extras = |merge| CloudJobExtras {
        run_id: "GD5".into(),
        merge,
        merge_deny: CloudSettings::default().merge_deny_env(),
        resources: CloudSettings::default().job_resources(),
        services: CloudSettings::default().services,
        agent_idle_minutes: DEFAULT_AGENT_IDLE_MINUTES,
        chain: None,
        review: None,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
    };
    let image = format!(
        "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:{}",
        "b".repeat(64)
    );
    let job = build_cloud_job(
        "jesse-dev",
        "agent-gd5-x-abcde",
        "prompt-gd5-x-abcde",
        &image,
        &spec,
        &extras(MergeDecision::Denied("tag1consulting/goose".into())),
        "turn",
    );
    let v = serde_json::to_value(&job).unwrap();
    assert_eq!(
        v["spec"]["suspend"], true,
        "always queued until a worker is idle"
    );
    assert_eq!(v["metadata"]["labels"][LABEL_RUN_ID], "GD5");
    assert_eq!(
        v["metadata"]["annotations"][ANN_MERGE],
        "denied: tag1consulting/goose"
    );
    let pod = &v["spec"]["template"]["spec"];
    assert_eq!(pod["nodeSelector"][BURST_LABEL], "true");
    assert_eq!(pod["nodeSelector"][POOL_LABEL], "devjob");
    assert_eq!(pod["tolerations"][0]["key"], BURST_LABEL);
    // One dev job per worker, whatever the requests: no two cloud pods share a node.
    let anti =
        &pod["affinity"]["podAntiAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0];
    assert_eq!(anti["topologyKey"], "kubernetes.io/hostname");
    assert_eq!(
        anti["labelSelector"]["matchExpressions"][0]["key"],
        LABEL_RUN_ID
    );
    assert_eq!(
        anti["labelSelector"]["matchExpressions"][0]["operator"],
        "Exists"
    );
    assert_eq!(
        v["spec"]["template"]["metadata"]["labels"][LABEL_RUN_ID], "GD5",
        "the pod carries the label its own rule selects"
    );
    assert_eq!(pod["tolerations"][0]["effect"], "NoSchedule");
    let c = &pod["containers"][0];
    assert_eq!(c["image"], image);
    // The defaults, sized for the 16 GB worker, less Postgres's and Redis's share.
    assert_eq!(c["resources"]["requests"]["cpu"], "2250m");
    assert_eq!(c["resources"]["requests"]["memory"], "11648Mi");
    assert_eq!(c["resources"]["limits"]["cpu"], "3250m");
    assert_eq!(c["resources"]["limits"]["memory"], "13056Mi");
    let env: BTreeMap<String, String> = c["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                // JOB_UID has no literal "value": it comes from a fieldRef.
                e["value"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        env["AUTO_MERGE"], "",
        "a denied repository is never told to merge"
    );
    assert_eq!(
        env["MERGE_DENY"],
        "tag1consulting/scolta* tag1consulting/goose"
    );
    assert_eq!(env["AGENT_GITHUB"], "none");
    assert_eq!(env["REBASE_ON_MAIN"], "true");
    assert_eq!(env["RUN_ID"], "GD5");
    assert_eq!(env["JESSE_RUN_REPORT"], RUN_REPORT_FILE);
    assert_eq!(env["CARGO_PROFILE_DEV_DEBUG"], "0");
    assert_eq!(
        env["CARGO_BUILD_JOBS"], "3",
        "no more rustcs than the agent has CPUs"
    );
    // No cache claim on a disposable worker: one emptyDir, the caches under it.
    let vols = pod["volumes"].as_array().unwrap();
    assert!(vols
        .iter()
        .all(|v| v.get("persistentVolumeClaim").is_none()));
    assert_eq!(vols[1]["emptyDir"]["sizeLimit"], "300Gi");
    // The deadline: the agent's two hours, plus the 30 minute finish allowance, plus three CI
    // waits — not the cluster's doubled timeout.
    assert_eq!(v["spec"]["activeDeadlineSeconds"], 7200 + 1800 + 3 * 2400);
    assert_eq!(cloud_deadline_secs(&spec), 7200 + 1800 + 3 * 2400);
    let merging = build_cloud_job(
        "jesse-dev",
        "a",
        "p",
        &image,
        &spec,
        &extras(MergeDecision::AtGreen),
        "turn",
    );
    let v = serde_json::to_value(&merging).unwrap();
    let auto = v["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "AUTO_MERGE")
        .unwrap()["value"]
        .clone();
    assert_eq!(auto, "true");
}

// ---- what the agent is told ---------------------------------------------------------------

#[test]
fn the_cloud_agent_is_told_it_has_no_credential_and_how_its_run_ends() {
    let p = cloud_paragraph("GD5", "o/n", "jesse/gd5-x", &MergeDecision::AtGreen, false);
    for needle in [
        "### Run ID and report",
        "dev job GD5 on kc1",
        "branch jesse/gd5-x, cut from a freshly fetched origin/main",
        "You have no GitHub credential. Do not push, open a pull request or merge",
        "rebases your branch onto a freshly fetched origin/main",
        "Merging origin/main into your own branch is not one of these: when you are told to, do it",
        "merge the origin/main this clone already has",
        "other runs may be working on this repository at the same time",
        "titled [GD5]",
        "merges it once every CI run on its exact head commit has passed",
        "JESSE_RUN_REPORT",
        "NEEDS YOU:",
        "His answer comes to a further run of this task, on the same branch and pull request.",
    ] {
        assert!(p.contains(needle), "{needle}");
    }
    let no = cloud_paragraph("GD5", "o/n", "jesse/gd5-x", &MergeDecision::No, false);
    assert!(no.contains("leaves it open for Jeremy: this run does not merge"));
    let denied = cloud_paragraph(
        "GD5",
        "tag1consulting/goose",
        "jesse/gd5-x",
        &MergeDecision::Denied("tag1consulting/goose".into()),
        false,
    );
    assert!(denied.contains("tag1consulting/goose is on the merge deny list"));
    let full = cloud_prompt(
        "Do it.\n\n",
        "GD5",
        "o/n",
        "jesse/gd5-x",
        &MergeDecision::No,
        false,
    );
    assert!(full.starts_with("Do it.\n\n### Run ID and report\n\n"));
}

#[test]
fn a_cloud_runs_slug_is_its_studio_branch_name_cut_short() {
    // Its run id is the Studio's own (`allocate_run_id`), so only the slug is the cloud's.
    assert_eq!(
        cloud_slug("GD5", Some("Run the thing on the Studio.")),
        "gd5-run-the-thing-on-the-studio"
    );
    assert_eq!(cloud_slug("s-fix", None), "s-fix");
    let long = cloud_slug("DJ1", Some(&"word ".repeat(40)));
    assert!(
        long.chars().count() <= crate::devjob::MAX_SLUG_CHARS && crate::devjob::valid_slug(&long),
        "{long}"
    );
}

// ---- slots ---------------------------------------------------------------------------------

#[test]
fn a_cloud_slot_is_free_while_active_and_queued_are_under_the_cap() {
    let running = view("a", 1, false, None);
    let queued = view("b", 2, true, None);
    let done = view("c", 0, false, Some(true));
    assert!(cloud_slot_free(&[], 2));
    assert!(cloud_slot_free(&[running.clone(), done.clone()], 2));
    assert!(
        !cloud_slot_free(&[running.clone(), queued.clone()], 2),
        "a queued one holds a slot"
    );
    assert!(!cloud_slot_free(&[running.clone(), running.clone()], 2));
}

#[test]
fn a_queued_cloud_job_starts_only_onto_an_idle_ready_worker() {
    let views = vec![view("old", 1, true, None), view("new", 2, true, None)];
    let life = 480;
    let one = [worker("w1", false, 0, Some(999))];
    let two = [
        worker("w1", false, 0, Some(999)),
        worker("w2", false, 0, Some(999)),
    ];
    // No worker: nothing starts, however free the slots.
    assert!(jobs(&cloud_resumable(&views, 2, &[], 0, life)).is_empty());
    // One idle worker: the oldest only.
    assert_eq!(jobs(&cloud_resumable(&views, 2, &one, 0, life)), ["old"]);
    // Two: both, oldest first.
    assert_eq!(
        jobs(&cloud_resumable(&views, 2, &two, 0, life)),
        ["old", "new"]
    );
    // A released Job still waiting for its pod to be placed takes one of them.
    assert_eq!(jobs(&cloud_resumable(&views, 2, &two, 1, life)), ["old"]);
    // The cap still holds: one running, cap two, two idle workers: one more.
    let mut v = views.clone();
    v.push(view("busy", 0, false, None));
    assert_eq!(jobs(&cloud_resumable(&v, 2, &two, 0, life)), ["old"]);
}

#[test]
fn cloud_resumable_skips_a_worker_whose_remaining_life_is_short_of_the_jobs_deadline() {
    let job = JobView {
        active_deadline_secs: Some(3600),
        ..view("gd5", 1, true, None)
    };
    let views = vec![job];
    // 470 of 480 minutes already spent: 10 minutes left, short of the Job's 60 minute deadline.
    let old = aged_worker("old", 470);
    assert!(
        jobs(&cloud_resumable(&views, 2, &[old], 0, 480)).is_empty(),
        "stays queued: no idle worker outlives it"
    );
    // 10 minutes old: 470 left, plenty.
    let young = aged_worker("young", 10);
    assert_eq!(jobs(&cloud_resumable(&views, 2, &[young], 0, 480)), ["gd5"]);
}

#[test]
fn a_resumed_job_is_pinned_to_the_worker_that_outlives_it() {
    let job = JobView {
        active_deadline_secs: Some(3600),
        ..view("gd5", 1, true, None)
    };
    // Listed first, the old one has 10 minutes left; the young one 470.
    let idle = [aged_worker("old", 470), aged_worker("young", 10)];
    let p = cloud_resumable(&[job], 2, &idle, 0, 480);
    assert_eq!(p.resume, [("gd5".to_string(), "kcb-young-1".to_string())]);
    assert!(p.spent.is_empty(), "every Job found a worker");
    // The resume carries the pin, so the scheduler cannot pick the old worker instead.
    let patch = pin_to_worker("kcb-young-1");
    assert_eq!(patch["spec"]["suspend"], false);
    assert_eq!(
        patch["spec"]["template"]["spec"]["affinity"]["nodeAffinity"]
            ["requiredDuringSchedulingIgnoredDuringExecution"]["nodeSelectorTerms"][0]
            ["matchFields"][0],
        json!({ "key": "metadata.name", "operator": "In", "values": ["kcb-young-1"] })
    );
}

#[test]
fn a_queued_job_too_long_for_the_only_idle_worker_gets_a_fresh_one() {
    let job = JobView {
        active_deadline_secs: Some(3600),
        ..view("gd5", 1, true, None)
    };
    let old = aged_worker("old", 470);
    let p = cloud_resumable(&[job], 2, std::slice::from_ref(&old), 0, 480);
    assert!(p.resume.is_empty());
    assert_eq!(p.spent, ["kcb-old-1"]);
    // Plain plan_burst counts the old worker as the queue's capacity and starts nothing.
    assert_eq!(plan_burst(std::slice::from_ref(&old), 0, 1, 2, IDLE).up, 0);
    // Left out as spent, the queued Job gets a fresh worker at once.
    let plan = plan_pass(std::slice::from_ref(&old), &p.spent, 0, 1, 2, IDLE);
    assert_eq!(plan.up, 1);
    assert!(plan.down.is_empty(), "not idle long enough yet");
    // Once idle the configured minutes, the spent worker is stopped.
    let idle_old = PoolWorker {
        idle_for: IDLE,
        ..old.clone()
    };
    assert_eq!(
        plan_pass(&[idle_old], &p.spent, 0, 1, 2, IDLE).down,
        ["old"]
    );
    // A worker that does cover a queued Job is never spent.
    let young = aged_worker("young", 10);
    let job = JobView {
        active_deadline_secs: Some(3600),
        ..view("gd5", 1, true, None)
    };
    assert!(cloud_resumable(&[job], 2, &[young], 0, 480)
        .spent
        .is_empty());
}

#[test]
fn an_idle_worker_with_no_known_age_is_sized_by_its_current_expiry() {
    let job = JobView {
        active_deadline_secs: Some(3600),
        ..view("gd5", 1, true, None)
    };
    let views = vec![job];
    // No age reported: 50 minutes left by kc-burst's own `expires`, short of the deadline.
    let short = worker("w", false, 0, Some(50));
    assert!(jobs(&cloud_resumable(&views, 2, &[short], 0, 480)).is_empty());
    // 70 minutes left: covers it.
    let enough = worker("w2", false, 0, Some(70));
    assert_eq!(
        jobs(&cloud_resumable(&views, 2, &[enough], 0, 480)),
        ["gd5"]
    );
}

#[test]
fn remaining_life_prefers_age_over_expires_and_falls_back_when_age_is_unknown() {
    let w = aged_worker("a", 100);
    assert_eq!(
        remaining_life(&w, 480),
        Duration::from_secs(380 * 60),
        "480 - 100"
    );
    let no_age = worker("b", false, 0, Some(45));
    assert_eq!(remaining_life(&no_age, 480), Duration::from_secs(45 * 60));
    let unknown = worker("c", false, 0, None);
    assert_eq!(remaining_life(&unknown, 480), Duration::ZERO);
}

// ---- burst workers -------------------------------------------------------------------------

#[test]
fn workers_are_started_for_demand_up_to_the_cap_and_never_twice() {
    // Nothing to do, nothing running: nothing.
    assert_eq!(plan_burst(&[], 0, 0, 2, IDLE), BurstPlan::default());
    // One queued run: one worker.
    assert_eq!(plan_burst(&[], 0, 1, 2, IDLE).up, 1);
    // Five queued: two, the cap.
    assert_eq!(plan_burst(&[], 0, 5, 2, IDLE).up, 2);
    // One already starting counts.
    assert_eq!(plan_burst(&[], 1, 5, 2, IDLE).up, 1);
    // One up and busy, one starting: none more.
    assert_eq!(
        plan_burst(&[worker("aaaaaa", true, 0, Some(200))], 1, 5, 2, IDLE).up,
        0
    );
}

#[test]
fn an_idle_worker_is_stopped_only_after_idle_minutes_and_only_when_nothing_wants_it() {
    let w = [worker("aaaaaa", false, 9, Some(200))];
    // Idle 9 minutes of 10: kept.
    assert!(plan_burst(&w, 0, 0, 2, IDLE).down.is_empty());
    let w = [worker("aaaaaa", false, 10, Some(200))];
    assert_eq!(plan_burst(&w, 0, 0, 2, IDLE).down, ["aaaaaa"]);
    // A queued run wants it: kept, however long idle.
    assert!(plan_burst(&w, 0, 1, 2, IDLE).down.is_empty());
    // Two idle, one wanted: the longest idle goes.
    let w = [
        worker("aaaaaa", false, 12, None),
        worker("bbbbbb", false, 30, None),
    ];
    assert_eq!(plan_burst(&w, 0, 1, 2, IDLE).down, ["bbbbbb"]);
    // A busy worker is never stopped.
    let w = [worker("aaaaaa", true, 0, None)];
    assert!(plan_burst(&w, 0, 0, 2, IDLE).down.is_empty());
}

#[test]
fn a_busy_worker_near_its_expiry_is_extended_and_an_idle_one_is_not() {
    // Each busy worker holds a Job with 300 minutes left.
    let held = |w: PoolWorker| PoolWorker {
        job_left: Some(Duration::from_secs(300 * 60)),
        ..w
    };
    let w = [
        held(worker("aaaaaa", true, 0, Some(29))),
        held(worker("bbbbbb", true, 0, Some(31))),
        worker("cccccc", false, 0, Some(5)),
        held(worker("dddddd", true, 0, None)),
    ];
    assert_eq!(plan_burst(&w, 0, 3, 4, IDLE).extend, ["aaaaaa"]);
}

#[tokio::test(start_paused = true)]
async fn idle_time_runs_on_the_tokio_clock_and_resets_when_a_pod_lands() {
    let mut c = IdleClock::default();
    let a = "kcb-aaaaaa-1".to_string();
    assert_eq!(c.observe(&[(a.clone(), false)])[&a], Duration::ZERO);
    tokio::time::advance(Duration::from_secs(9 * 60)).await;
    assert_eq!(
        c.observe(&[(a.clone(), false)])[&a],
        Duration::from_secs(9 * 60)
    );
    // A pod lands: busy, and idleness starts again from zero once it goes.
    assert_eq!(c.observe(&[(a.clone(), true)])[&a], Duration::ZERO);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert_eq!(c.observe(&[(a.clone(), false)])[&a], Duration::ZERO);
    tokio::time::advance(Duration::from_secs(10 * 60)).await;
    let idle = c.observe(&[(a.clone(), false)])[&a];
    assert_eq!(idle, IDLE);
    // Which is exactly when the plan stops it.
    let w = [PoolWorker {
        name: a.clone(),
        run: "aaaaaa".into(),
        ready: true,
        busy: false,
        idle_for: idle,
        expires_in: None,
        age: None,
        job_left: None,
    }];
    assert_eq!(plan_burst(&w, 0, 0, 2, IDLE).down, ["aaaaaa"]);
    // A worker that is gone is forgotten.
    assert!(c.observe(&[]).is_empty());
}

#[test]
fn the_ledger_is_a_hard_daily_cap_that_starts_again_each_day() {
    let mut l = Ledger::default();
    assert!(l.try_commit("2026-11-23", 0.30, 1.0));
    assert!(l.try_commit("2026-11-23", 0.30, 1.0));
    assert!(l.try_commit("2026-11-23", 0.30, 1.0));
    assert!(
        !l.try_commit("2026-11-23", 0.30, 1.0),
        "the fourth would pass the cap"
    );
    assert!((l.committed_eur - 0.90).abs() < 1e-9);
    l.refund("2026-11-23", 0.30);
    assert!(l.try_commit("2026-11-23", 0.30, 1.0));
    // Yesterday's refund does not touch today; a new day starts at zero.
    l.refund("2026-11-22", 5.0);
    assert!((l.committed_eur - 0.90).abs() < 1e-9);
    assert!(l.try_commit("2026-11-24", 1.0, 1.0));
    assert!((l.committed_eur - 1.0).abs() < 1e-9);
    // On disk, and back.
    let dir = std::env::temp_dir().join(format!("jesse-cloud-ledger-{}", crate::random_hex()));
    let path = dir.join("nested/ledger.json");
    l.save(&path).unwrap();
    assert_eq!(Ledger::load(&path), l);
    assert_eq!(Ledger::load(&dir.join("missing.json")), Ledger::default());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kc_bursts_json_lines_parse() {
    let status = r#"{"name":"kcb-abcdef-1","provider":"digitalocean","run":"abcdef","id":"1","age":"5m","age_seconds":300,"time_left":"3h55m","expires":1795440000,"node_status":"Ready","hourly_eur":0.0767,"cost_so_far_eur":0.0064,"cost_full_ttl_eur":0.3068}
{"cost_full_ttl_eur":0.3068,"cost_so_far_eur":0.0064,"workers":1,"tailnet_orphans":0}"#;
    assert_eq!(
        parse_status(status),
        [BurstWorker {
            name: "kcb-abcdef-1".into(),
            run: "abcdef".into(),
            expires: Some(1795440000),
            age_seconds: Some(300),
            cost_so_far_eur: 0.0064,
        }]
    );
    assert!(parse_status(r#"{"workers":0}"#).is_empty());
    // No `age_seconds` at all: an older kc-burst, or a worker just up: unknown, not zero.
    let no_age =
        r#"{"name":"kcb-abcdef-1","run":"abcdef","expires":1795440000,"cost_so_far_eur":0.0064}"#;
    assert_eq!(parse_status(no_age)[0].age_seconds, None);
    let up =
        r#"{"name":"kcb-qwerty-1","run":"qwerty","public_ipv4":"1.2.3.4","node_status":"Ready"}"#;
    assert_eq!(parse_up(up).as_deref(), Some("qwerty"));
    assert_eq!(parse_up("progress\n{}"), None);
}

// ---- reports and tools ---------------------------------------------------------------------

#[test]
fn a_cloud_report_is_named_and_marked_like_a_studio_run_and_the_home_report_is_unchanged() {
    let spec = SpecAnnotation {
        repo: "o/n".into(),
        agent: "claude".into(),
        branch_slug: "gd5-x".into(),
        timeout_minutes: 120,
        ..SpecAnnotation::default()
    };
    let report = DevJobReport {
        status: "ok".into(),
        pull_request: Some("https://github.com/o/n/pull/7".into()),
        ..DevJobReport::default()
    };
    let input = ReportInput {
        job_name: "agent-gd5-x-abcde",
        slug: "gd5-x",
        spec: &spec,
        prompt: Some("Do it."),
        report: &report,
        log_tail: &[],
        queued_ms: 0,
        started_ms: None,
        finished_ms: None,
    };
    assert_eq!(
        render_report_with(&input, None, None),
        render_report_for(&input, None)
    );
    let c = render_report_with(&input, None, Some("GD5"));
    assert!(c.starts_with(
        "---\ndevjob: agent-gd5-x-abcde\nrepo: o/n\noutcome: pull request opened\nhost: cloud\nrun: GD5\n---\n\n# Cloud run GD5: pull request opened\n"
    ), "{c}");
    assert_eq!(
        report_rel_path_stem("2026-11-23", "run-GD5", |_| false),
        "Inbox/2026-11-23-run-GD5.md"
    );
    assert_eq!(
        report_rel_path("2026-11-23", "gd5-x", |_| false),
        "Inbox/2026-11-23-dev-job-gd5-x.md",
        "the home cluster's name is unchanged"
    );
}

#[test]
fn the_tools_name_the_cloud_only_when_it_is_attached() {
    let names = |t: &[Value]| -> Vec<String> {
        t.iter()
            .map(|x| x["name"].as_str().unwrap().to_string())
            .collect()
    };
    for base in [tool_descriptors(), tool_descriptors_with_studio()] {
        let before = base.clone();
        let with = with_cloud(base, 315);
        let start = with.iter().find(|t| t["name"] == TOOL_START).unwrap();
        let hosts = start["inputSchema"]["properties"]["host"]["enum"]
            .as_array()
            .unwrap();
        assert!(hosts.contains(&json!("cloud")));
        assert!(hosts.contains(&json!("cluster")));
        assert_eq!(
            start["inputSchema"]["properties"]["merge"]["type"],
            "boolean"
        );
        assert!(start["description"]
            .as_str()
            .unwrap()
            .contains("host \"cloud\""));
        // The cloud's time cap is the config's, and says so.
        assert!(start["description"]
            .as_str()
            .unwrap()
            .contains("capped at 315 by the bridge's [devjob.cloud] max_timeout_minutes"));
        assert!(
            start["inputSchema"]["properties"]["timeout_minutes"]["description"]
                .as_str()
                .unwrap()
                .contains("with host cloud, at 315 from [devjob.cloud] max_timeout_minutes")
        );
        // DJ67: and that cap is the cloud's default too.
        assert!(
            start["inputSchema"]["properties"]["timeout_minutes"]["description"]
                .as_str()
                .unwrap()
                .contains("at 315 from [devjob.cloud] max_timeout_minutes, both default and cap")
        );
        assert!(start["description"]
            .as_str()
            .unwrap()
            .contains("none named is the cloud's most) capped at 315"));
        assert!(names(&with).contains(&TOOL_CANCEL.to_string()));
        // Every tool the base listed is still listed, in its order.
        let n = names(&with);
        assert_eq!(&n[..before.len()], names(&before).as_slice());
    }
    // Without the cloud the cluster's three are exactly what they were.
    assert_eq!(names(&tool_descriptors()), crate::devjob::DEVJOB_TOOLS);
    // And none of them offers a host this bridge does not have.
    for base in [tool_descriptors(), tool_descriptors_with_studio()] {
        let text = serde_json::to_string(&base).unwrap();
        assert!(!text.contains("cloud"), "{text}");
    }
}

// ---- resources from config, and a memory kill ---------------------------------------------

#[test]
fn the_cloud_job_takes_its_resources_from_config_and_never_literals() {
    let spec = DevJobSpec::validate(
        args(json!({ "repo": "jeremyandrews/trovato", "prompt": "x", "branch_slug": "dj17-x" })),
        Agent::Claude,
    )
    .unwrap();
    let extras = CloudJobExtras {
        run_id: "DJ17".into(),
        merge: MergeDecision::No,
        merge_deny: String::new(),
        resources: JobResources {
            memory_gi: 30,
            memory_request_gi: 28,
            cpu: 8,
            cpu_request: 7,
        },
        services: false,
        agent_idle_minutes: DEFAULT_AGENT_IDLE_MINUTES,
        chain: None,
        review: None,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
    };
    let job = build_cloud_job("jesse-dev", "a", "p", "img", &spec, &extras, "turn");
    let v = serde_json::to_value(&job).unwrap();
    let c = &v["spec"]["template"]["spec"]["containers"][0];
    assert_eq!(c["resources"]["requests"]["memory"], "28Gi");
    assert_eq!(c["resources"]["requests"]["cpu"], "7");
    assert_eq!(c["resources"]["requests"]["ephemeral-storage"], "20Gi");
    assert_eq!(c["resources"]["limits"]["memory"], "30Gi");
    assert_eq!(c["resources"]["limits"]["cpu"], "8");
    let jobs = c["env"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "CARGO_BUILD_JOBS")
        .unwrap()["value"]
        .clone();
    assert_eq!(jobs, "8");
}

fn oom_pod(reason: &str, last: bool) -> k8s_openapi::api::core::v1::Pod {
    let terminated = json!({ "terminated": { "exitCode": 137, "reason": reason } });
    let (state, last_state) = if last {
        (
            json!({ "waiting": { "reason": "CrashLoopBackOff" } }),
            terminated,
        )
    } else {
        (terminated, json!({}))
    };
    serde_json::from_value(json!({
        "metadata": { "name": "agent-dj17-x-abcde-xyz" },
        "spec": { "containers": [{
            "name": "agent",
            "image": "img",
            "resources": { "limits": { "cpu": "4", "memory": "14Gi" } },
        }] },
        "status": { "containerStatuses": [{
            "name": "agent",
            "image": "img",
            "imageID": "",
            "ready": false,
            "restartCount": 0,
            "state": state,
            "lastState": last_state,
        }] },
    }))
    .unwrap()
}

#[test]
fn a_cloud_run_killed_for_memory_says_so_in_its_failure_line() {
    let pod = oom_pod("OOMKilled", false);
    let line = crate::devjob::oom_killed_line(&pod).unwrap();
    assert_eq!(line, "killed at the 14 Gi memory limit (OOMKilled)");
    assert_eq!(
        crate::devjob::oom_killed_line(&oom_pod("OOMKilled", true)).as_deref(),
        Some("killed at the 14 Gi memory limit (OOMKilled)"),
        "the last state counts as well"
    );
    assert_eq!(
        crate::devjob::oom_killed_line(&oom_pod("Error", false)),
        None
    );

    // No report in the log, the Job failed at its backoff limit: the kill leads the line.
    let mut report = DevJobReport::missing("no report in the log");
    crate::devjob::explain_failure(
        &mut report,
        Some("BackoffLimitExceeded: Job has reached the specified backoff limit"),
        Some(&line),
    );
    assert_eq!(report.status, "failed");
    assert_eq!(
        report.failure.as_deref(),
        Some(
            "killed at the 14 Gi memory limit (OOMKilled); the Job failed \
             (BackoffLimitExceeded: Job has reached the specified backoff limit); \
             no report in the log"
        )
    );
    // Without a memory kill the line is exactly what it was.
    let mut report = DevJobReport::missing("no report in the log");
    crate::devjob::explain_failure(&mut report, Some("BackoffLimitExceeded"), None);
    assert_eq!(
        report.failure.as_deref(),
        Some("the Job failed (BackoffLimitExceeded); no report in the log")
    );
}

// ---- DJ22: a cloud Job retries a killed pod once, from its checkpoint --------------------

#[test]
fn the_cloud_job_retries_only_a_killed_pod_once_and_tells_it_the_jobs_uid() {
    let (spec, extras) = chain_spec(120);
    let job = build_cloud_job("jesse-dev", "a", "p", "img", &spec, &extras, "turn");
    let v = serde_json::to_value(&job).unwrap();
    assert_eq!(
        v["spec"]["backoffLimit"], 1,
        "one retry, never more: the k3s template's own number"
    );
    let rule = &v["spec"]["podFailurePolicy"]["rules"][0];
    assert_eq!(rule["action"], "FailJob");
    assert_eq!(
        rule["onExitCodes"]["containerName"], "agent",
        "the container the Job actually runs the agent in"
    );
    assert_eq!(rule["onExitCodes"]["operator"], "NotIn");
    assert_eq!(
        rule["onExitCodes"]["values"],
        json!([137, 143]),
        "only a pod killed from outside (OOM or SIGTERM) gets the retry"
    );
    let env = v["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap();
    let job_uid = env
        .iter()
        .find(|e| e["name"] == "JOB_UID")
        .expect("JOB_UID is set");
    assert!(
        job_uid.get("value").is_none(),
        "JOB_UID has no literal value: it comes from the downward API"
    );
    assert_eq!(
        job_uid["valueFrom"]["fieldRef"]["fieldPath"],
        "metadata.labels['batch.kubernetes.io/controller-uid']"
    );
}

/// A pod with no container status at all: lost with its node, before Kubernetes ever recorded
/// a terminated state for it.
fn lost_pod(name: &str, created: &str) -> Pod {
    serde_json::from_value(json!({
        "metadata": { "name": name, "creationTimestamp": created },
    }))
    .unwrap()
}

/// A pod whose agent container exited on its own, for a reason that is not a memory kill.
fn exited_pod(name: &str, created: &str, exit_code: i32, reason: &str) -> Pod {
    serde_json::from_value(json!({
        "metadata": { "name": name, "creationTimestamp": created },
        "status": { "containerStatuses": [{
            "name": "agent", "image": "img", "imageID": "", "ready": false, "restartCount": 0,
            "state": { "terminated": { "exitCode": exit_code, "reason": reason } },
        }] },
    }))
    .unwrap()
}

#[test]
fn pods_oldest_first_puts_a_retrys_pod_last_so_its_the_one_a_report_reads() {
    let killed = exited_pod("agent-x-abcde-q1", "2026-11-20T10:00:00Z", 137, "OOMKilled");
    let retry = exited_pod("agent-x-abcde-q2", "2026-11-20T10:05:00Z", 0, "Completed");
    // Fed newest first, on purpose: the sort is what must put the retry last, not the input.
    let sorted = crate::devjob::pods_oldest_first(vec![retry.clone(), killed.clone()]);
    assert_eq!(sorted[0].metadata.name, killed.metadata.name);
    assert_eq!(
        sorted.last().unwrap().metadata.name,
        retry.metadata.name,
        "the retry is read last, and so is what a finished report comes from"
    );
}

#[test]
fn a_job_whose_retry_also_died_is_explained_by_both_its_pods() {
    // Fewer than two pods: explained exactly as before, by oom_killed_line alone.
    assert_eq!(crate::devjob::explain_both_pods(&[]), None);
    assert_eq!(
        crate::devjob::explain_both_pods(&[oom_pod("OOMKilled", false)]),
        None
    );

    // The first pod killed for memory, the retry lost with its node.
    let killed = oom_pod("OOMKilled", false);
    let lost = lost_pod("agent-x-abcde-q2", "2026-11-20T10:05:00Z");
    let explained = crate::devjob::explain_both_pods(&[killed, lost]).unwrap();
    assert_eq!(
        explained,
        "the first pod killed at the 14 Gi memory limit (OOMKilled); \
         the retry lost with its node"
    );

    // Both pods exited on their own, for reasons that are not a memory kill.
    let first = exited_pod("agent-x-abcde-q1", "2026-11-20T10:00:00Z", 1, "Error");
    let retry = exited_pod("agent-x-abcde-q2", "2026-11-20T10:05:00Z", 1, "Error");
    let explained = crate::devjob::explain_both_pods(&[first, retry]).unwrap();
    assert_eq!(
        explained,
        "the first pod exited 1 (Error); the retry exited 1 (Error)"
    );
}

// ---- A run evicted for its work disk (DJ51) ---------------------------------------------

/// A kubelet event on `pod`, shaped as kc1 recorded one on 2026-12-04.
fn pod_event(pod: &str, reason: &str, message: &str) -> k8s_openapi::api::core::v1::Event {
    serde_json::from_value(json!({
        "metadata": { "name": format!("{pod}.18edf756777e7da2"), "namespace": "jesse-dev" },
        "involvedObject": { "kind": "Pod", "name": pod, "namespace": "jesse-dev" },
        "reason": reason,
        "message": message,
        "type": "Warning",
    }))
    .unwrap()
}

const WORK_OVER_60: &str = "Usage of EmptyDir volume \"work\" exceeds the limit \"60Gi\". ";

#[test]
fn a_run_evicted_for_its_work_disk_is_named_with_the_limit() {
    use crate::devjob::work_disk_eviction_line;
    // The first pod killed (137), its retry terminated (143), both evicted for `work`.
    let first = exited_pod("agent-x-abcde-q1", "2026-12-04T05:00:00Z", 137, "Error");
    let retry = exited_pod("agent-x-abcde-q2", "2026-12-04T05:50:00Z", 143, "Error");
    let events = [
        pod_event("agent-x-abcde-q1", "Evicted", WORK_OVER_60),
        pod_event("agent-x-abcde-q2", "Evicted", WORK_OVER_60),
    ];
    let pods = [first.clone(), retry.clone()];
    assert_eq!(
        work_disk_eviction_line(&pods, &events).as_deref(),
        Some("EVICTED: work disk over 60Gi")
    );
    // Only the retry's own event left (the first's expired): still named.
    assert_eq!(
        work_disk_eviction_line(&pods, &events[1..]).as_deref(),
        Some("EVICTED: work disk over 60Gi")
    );
    // A message with no limit in it: the limit is the pod's own `work` volume's.
    let mut sized = exited_pod("agent-x-abcde-q3", "2026-12-04T06:00:00Z", 137, "Error");
    sized.spec = Some(
        serde_json::from_value(json!({
            "containers": [{ "name": "agent", "image": "img" }],
            "volumes": [
                { "name": "prompt", "configMap": { "name": "p" } },
                { "name": "work", "emptyDir": { "sizeLimit": "300Gi" } },
            ],
        }))
        .unwrap(),
    );
    let bare = [pod_event(
        "agent-x-abcde-q3",
        "Evicted",
        "Usage of EmptyDir volume \"work\" exceeds its limit.",
    )];
    assert_eq!(
        work_disk_eviction_line(&[sized], &bare).as_deref(),
        Some("EVICTED: work disk over 300Gi")
    );
}

#[test]
fn only_a_pod_killed_from_outside_and_evicted_for_work_is_named() {
    use crate::devjob::work_disk_eviction_line;
    let killed = exited_pod("agent-x-abcde-q1", "2026-12-04T05:00:00Z", 137, "Error");
    // The run's own failing exit: never an eviction, whatever an event says.
    let own = exited_pod("agent-x-abcde-q1", "2026-12-04T05:00:00Z", 1, "Error");
    let work = [pod_event("agent-x-abcde-q1", "Evicted", WORK_OVER_60)];
    assert_eq!(work_disk_eviction_line(&[own], &work), None);
    // Killed, but no event at all (expired, or never recorded): nothing is claimed.
    assert_eq!(
        work_disk_eviction_line(std::slice::from_ref(&killed), &[]),
        None
    );
    // The event expired, or the events could not be read, but the evicted pod's own status
    // says the same: named.
    let mut evicted = killed.clone();
    evicted.status.as_mut().unwrap().reason = Some("Evicted".into());
    evicted.status.as_mut().unwrap().message = Some(WORK_OVER_60.into());
    assert_eq!(
        work_disk_eviction_line(&[evicted], &[]).as_deref(),
        Some("EVICTED: work disk over 60Gi")
    );
    // Evicted for another volume, or for the node's memory: not the work disk.
    let pgdata = [pod_event(
        "agent-x-abcde-q1",
        "Evicted",
        "Usage of EmptyDir volume \"pgdata\" exceeds the limit \"4Gi\". ",
    )];
    assert_eq!(
        work_disk_eviction_line(std::slice::from_ref(&killed), &pgdata),
        None
    );
    let memory = [pod_event(
        "agent-x-abcde-q1",
        "Evicted",
        "The node was low on resource: memory. ",
    )];
    assert_eq!(
        work_disk_eviction_line(std::slice::from_ref(&killed), &memory),
        None
    );
    // The work volume named, but not an eviction.
    let warned = [pod_event("agent-x-abcde-q1", "FailedMount", WORK_OVER_60)];
    assert_eq!(
        work_disk_eviction_line(std::slice::from_ref(&killed), &warned),
        None
    );
    // Another pod's eviction is not this run's.
    let other = [pod_event("agent-y-fghij-q1", "Evicted", WORK_OVER_60)];
    assert_eq!(work_disk_eviction_line(&[killed], &other), None);
}

#[test]
fn only_the_attempt_a_run_ended_on_can_name_a_disk_eviction() {
    use crate::devjob::work_disk_eviction_line;
    // The first pod evicted for its work disk, its event still there.
    let first = exited_pod("agent-x-abcde-q1", "2026-12-04T05:00:00Z", 137, "Error");
    let events = [pod_event("agent-x-abcde-q1", "Evicted", WORK_OVER_60)];
    // The retry succeeded: the run is not called evicted.
    let passed = exited_pod("agent-x-abcde-q2", "2026-12-04T05:50:00Z", 0, "Completed");
    assert_eq!(
        work_disk_eviction_line(&[first.clone(), passed], &events),
        None
    );
    // The retry failed on its own: its failure is the run's, not the first pod's eviction.
    let failed = exited_pod("agent-x-abcde-q2", "2026-12-04T05:50:00Z", 1, "Error");
    assert_eq!(
        work_disk_eviction_line(&[first.clone(), failed], &events),
        None
    );
    // The retry killed too, but for something other than its work disk.
    let killed = exited_pod("agent-x-abcde-q2", "2026-12-04T05:50:00Z", 143, "Error");
    assert_eq!(work_disk_eviction_line(&[first, killed], &events), None);
}

#[test]
fn every_push_of_a_disk_evicted_run_leads_with_the_eviction() {
    use crate::devjob::eviction_push_body;
    let line = "EVICTED: work disk over 300Gi";
    assert_eq!(
        eviction_push_body(Some(line), "GD5 in the cloud · 2h 10m".into()),
        "EVICTED: work disk over 300Gi · GD5 in the cloud · 2h 10m"
    );
    // The attribution push names it too.
    assert_eq!(
        eviction_push_body(Some(line), "gd5-x · a hit".into()),
        "EVICTED: work disk over 300Gi · gd5-x · a hit"
    );
    assert_eq!(
        eviction_push_body(None, "gd5-x · a hit".into()),
        "gd5-x · a hit"
    );
}

// ---- Postgres and Redis beside the agent ------------------------------------------------

/// The live kc1 size: 28 Gi and 8 CPU limits, 26 Gi and 7 CPU requests.
fn live_resources() -> JobResources {
    JobResources {
        memory_gi: 28,
        memory_request_gi: 26,
        cpu: 8,
        cpu_request: 7,
    }
}

fn trovato_job(services: bool) -> Value {
    // Two hours, as the goldens were rendered, named since DJ68 made the cluster's default 12.
    let spec = DevJobSpec::validate(
        args(
            json!({ "repo": "jeremyandrews/trovato", "prompt": "x", "branch_slug": "dj25-x", "timeout_minutes": 120 }),
        ),
        Agent::Claude,
    )
    .unwrap();
    let extras = CloudJobExtras {
        run_id: "DJ25".into(),
        merge: MergeDecision::AtGreen,
        merge_deny: CloudSettings::default().merge_deny_env(),
        resources: live_resources(),
        services,
        agent_idle_minutes: DEFAULT_AGENT_IDLE_MINUTES,
        chain: None,
        review: None,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
    };
    let job = build_cloud_job(
        "jesse-dev",
        "agent-dj25-x-abcde",
        "prompt-dj25-x-abcde",
        "img",
        &spec,
        &extras,
        "turn",
    );
    serde_json::to_value(&job).unwrap()
}

fn mebibytes(q: &Value) -> u32 {
    let q = q.as_str().unwrap();
    match (q.strip_suffix("Gi"), q.strip_suffix("Mi")) {
        (Some(n), _) => n.parse::<u32>().unwrap() * 1024,
        (_, Some(n)) => n.parse().unwrap(),
        _ => panic!("not Gi or Mi: {q}"),
    }
}

fn millicores(q: &Value) -> u32 {
    let q = q.as_str().unwrap();
    match q.strip_suffix('m') {
        Some(n) => n.parse().unwrap(),
        None => q.parse::<u32>().unwrap() * 1000,
    }
}

fn env_of(c: &Value) -> BTreeMap<String, String> {
    c["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                // JOB_UID has no literal "value": it comes from a fieldRef.
                e["value"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

#[test]
fn a_cloud_pod_runs_postgres_and_redis_as_native_sidecars_before_the_agent() {
    let v = trovato_job(true);
    let pod = &v["spec"]["template"]["spec"];
    let init = pod["initContainers"].as_array().unwrap();
    let names: Vec<&str> = init.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["postgres", "redis"], "Postgres first, then Redis");
    for c in init {
        assert_eq!(c["restartPolicy"], "Always", "a native sidecar");
        assert_eq!(c["imagePullPolicy"], "IfNotPresent");
        let sc = &c["securityContext"];
        assert_eq!(sc["runAsUser"], 999);
        assert_eq!(sc["runAsGroup"], 999);
        assert_eq!(sc["runAsNonRoot"], true);
        assert_eq!(sc["allowPrivilegeEscalation"], false);
        assert_eq!(sc["capabilities"]["drop"], json!(["ALL"]));
        assert_eq!(sc["seccompProfile"]["type"], "RuntimeDefault");
        assert!(c.get("ports").is_none(), "nothing exposed outside the pod");
        assert!(c["startupProbe"]["exec"]["command"].is_array());
        assert!(c.get("envFrom").is_none(), "no secret reaches a sidecar");
    }
    let (pg, redis) = (&init[0], &init[1]);
    assert_eq!(pg["image"], "postgres:16");
    let pg_env = env_of(pg);
    assert_eq!(pg_env["POSTGRES_USER"], "trovato");
    assert_eq!(pg_env["POSTGRES_PASSWORD"], "trovato");
    assert_eq!(pg_env["POSTGRES_DB"], "trovato_test");
    assert_eq!(pg_env["PGDATA"], "/var/lib/postgresql/data/pgdata");
    assert_eq!(
        pg["volumeMounts"][0],
        json!({ "name": "pgdata", "mountPath": "/var/lib/postgresql/data" })
    );
    assert_eq!(
        pg["startupProbe"]["exec"]["command"],
        json!([
            "pg_isready",
            "-h",
            "127.0.0.1",
            "-U",
            "trovato",
            "-d",
            "trovato_test"
        ])
    );
    assert_eq!(
        pg["args"],
        json!(["postgres", "-c", "listen_addresses=localhost"])
    );
    assert_eq!(redis["image"], "redis:7");
    assert_eq!(
        redis["args"],
        json!([
            "--save",
            "",
            "--appendonly",
            "no",
            "--bind",
            "127.0.0.1",
            "-::1"
        ])
    );
    assert_eq!(
        redis["startupProbe"]["exec"]["command"],
        json!(["redis-cli", "-h", "127.0.0.1", "ping"])
    );
    let vols = pod["volumes"].as_array().unwrap();
    assert!(vols
        .iter()
        .any(|v| v["name"] == "pgdata" && v["emptyDir"].is_object()));

    // The agent's env: today's, plus trovato CI's two URLs.
    let agent = &pod["containers"][0];
    assert_eq!(pod["containers"].as_array().unwrap().len(), 1);
    let env = env_of(agent);
    assert_eq!(
        env["DATABASE_URL"],
        "postgres://trovato:trovato@localhost:5432/trovato_test"
    );
    assert_eq!(env["REDIS_URL"], "redis://127.0.0.1:6379");
    let today = env_of(&trovato_job(false)["spec"]["template"]["spec"]["containers"][0]);
    let mut rest = env.clone();
    rest.remove("DATABASE_URL");
    rest.remove("REDIS_URL");
    rest.remove("CARGO_BUILD_JOBS");
    let mut today_rest = today.clone();
    today_rest.remove("CARGO_BUILD_JOBS");
    assert_eq!(rest, today_rest, "nothing else in the env changes");
    assert_eq!(today["CARGO_BUILD_JOBS"], "8");
    assert_eq!(
        env["CARGO_BUILD_JOBS"], "7",
        "the agent's 7.25 CPU limit, rounded down"
    );

    // Agent and sidecars together are exactly the configured pod.
    let all: Vec<&Value> = std::iter::once(agent).chain(init.iter()).collect();
    let sum = |kind: &str, res: &str, f: fn(&Value) -> u32| -> u32 {
        all.iter().map(|c| f(&c["resources"][kind][res])).sum()
    };
    assert_eq!(sum("requests", "memory", mebibytes), 26 * 1024);
    assert_eq!(sum("limits", "memory", mebibytes), 28 * 1024);
    assert_eq!(sum("requests", "cpu", millicores), 7000);
    assert_eq!(sum("limits", "cpu", millicores), 8000);
    assert_eq!(agent["resources"]["limits"]["memory"], "27392Mi");
    assert_eq!(agent["resources"]["requests"]["memory"], "25984Mi");
    assert_eq!(agent["resources"]["limits"]["cpu"], "7250m");
    assert_eq!(agent["resources"]["requests"]["cpu"], "6250m");
    assert_eq!(agent["resources"]["requests"]["ephemeral-storage"], "20Gi");
    // The scheduling rules are today's.
    let off = trovato_job(false);
    let off_pod = &off["spec"]["template"]["spec"];
    for key in [
        "affinity",
        "nodeSelector",
        "tolerations",
        "securityContext",
        "restartPolicy",
    ] {
        assert_eq!(pod[key], off_pod[key], "{key}");
    }
}

#[test]
fn with_services_off_the_cloud_job_is_byte_for_byte_the_single_container_pod() {
    // Rendered by bridge 0.222.0's build_cloud_job for the same spec and extras, updated for
    // DJ28's and DJ29's JOB_DEADLINE_SECONDS, CONTINUATION and terminationGracePeriodSeconds,
    // DJ33's mailbox (the optional `steer` ConfigMap mount and JESSE_RUN_MAILBOX), and DJ40's
    // IDLE_WATCHDOG_SECONDS, and DJ51's 300Gi `work` volume (CLOUD_WORK_DISK, was 60Gi), and
    // DJ72's MODEL, the pool's model for a Claude Job with none of its own (was empty).
    let today = include_str!("../../../golden/cloud-job-single-container.json");
    let now = serde_json::to_string_pretty(&trovato_job(false)).unwrap() + "\n";
    assert_eq!(now, today);
}

// ---- continuations: the Job JSON ----------------------------------------------------------

fn job_env_of(job: &Value) -> BTreeMap<String, String> {
    env_of(&job["spec"]["template"]["spec"]["containers"][0])
}

/// A spec and extras for the continuation JSON tests, a timeout named.
fn chain_spec(timeout_minutes: u64) -> (DevJobSpec, CloudJobExtras) {
    let mut spec = DevJobSpec::validate(
        args(json!({ "repo": "o/n", "prompt": "x", "branch_slug": "gd5-x" })),
        Agent::Claude,
    )
    .unwrap();
    spec.timeout_minutes = timeout_minutes;
    let extras = CloudJobExtras {
        run_id: "GD5".into(),
        merge: MergeDecision::No,
        merge_deny: String::new(),
        resources: CloudSettings::default().job_resources(),
        services: false,
        agent_idle_minutes: DEFAULT_AGENT_IDLE_MINUTES,
        chain: None,
        review: None,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
    };
    (spec, extras)
}

// `job_deadline_seconds_always_equals_active_deadline_seconds`, further down, covers
// JOB_DEADLINE_SECONDS == activeDeadlineSeconds for two timeouts (now also a drift guard on the
// named 555 minute deadline, from the worker life change beside this one).

#[test]
fn the_pods_termination_grace_period_is_the_checkpoint_grace() {
    let (spec, extras) = chain_spec(120);
    let job = build_cloud_job("jesse-dev", "a", "p", "img", &spec, &extras, "turn");
    let v = serde_json::to_value(&job).unwrap();
    assert_eq!(
        v["spec"]["template"]["spec"]["terminationGracePeriodSeconds"],
        CHECKPOINT_GRACE_SECS
    );
}

#[test]
fn a_continuations_run_id_env_is_the_chain_root_while_its_label_is_the_new_link() {
    let (spec, mut extras) = chain_spec(120);
    extras.run_id = "B248-c2".into();
    extras.chain = Some(ChainExtras {
        root: "B248".into(),
        link: 1,
        continuation_of: "B248".into(),
        chain_json: "[]".into(),
    });
    let job = build_cloud_job("jesse-dev", "a", "p", "img", &spec, &extras, "turn");
    let v = serde_json::to_value(&job).unwrap();
    assert_eq!(v["metadata"]["labels"][LABEL_RUN_ID], "B248-c2");
    let env = job_env_of(&v);
    assert_eq!(env["RUN_ID"], "B248", "the pull request stays [B248]");
    assert_eq!(env["CONTINUATION"], "1");
    let ann = &v["metadata"]["annotations"];
    assert_eq!(ann[ANN_CHAIN_ROOT], "B248");
    assert_eq!(ann[ANN_CONTINUATION], "1");
    assert_eq!(ann[ANN_CONTINUATION_OF], "B248");
    assert_eq!(ann[ANN_CHAIN], "[]");
}

#[test]
fn link_0_carries_no_chain_annotations_and_its_continuation_env_is_0() {
    let (spec, extras) = chain_spec(120);
    let job = build_cloud_job("jesse-dev", "a", "p", "img", &spec, &extras, "turn");
    let v = serde_json::to_value(&job).unwrap();
    assert_eq!(job_env_of(&v)["RUN_ID"], "GD5");
    assert_eq!(job_env_of(&v)["CONTINUATION"], "0");
    let ann = v["metadata"]["annotations"].as_object().unwrap();
    for key in [
        ANN_CHAIN_ROOT,
        ANN_CONTINUATION,
        ANN_CONTINUATION_OF,
        ANN_CHAIN,
    ] {
        assert!(!ann.contains_key(key), "{key}");
    }
}

// ---- continuation create-or-reuse, and stopped_at_time_limit ------------------------------

#[test]
fn a_continuation_is_created_once_and_reused_on_a_retried_pass() {
    let existing = ["GD5".to_string(), "GD5-c2".to_string()];
    assert_eq!(
        continuation_create_or_reuse(&existing, "GD5-c3"),
        ContinuationCreate::Create,
        "no Job named GD5-c3 yet"
    );
    assert_eq!(
        continuation_create_or_reuse(&existing, "GD5-c2"),
        ContinuationCreate::Reuse,
        "a retried finalize pass must not create a second Job for the same link"
    );
}

#[test]
fn stopped_at_time_limit_reads_the_companion_keys_or_the_agents_own_wording() {
    let mut report = DevJobReport::default();
    assert!(!stopped_at_time_limit(&report, None), "nothing said so");

    report
        .extra
        .insert("stopped_at_limit".into(), "agent".into());
    assert!(stopped_at_time_limit(&report, None));

    let report = DevJobReport {
        failure: Some("agent hit the 18900s wall clock limit".into()),
        ..DevJobReport::default()
    };
    assert!(stopped_at_time_limit(&report, None));

    let report = DevJobReport {
        failure: Some(
            "the pod was stopped (SIGTERM) before the run finished; its work as of the SIGTERM \
             is checkpointed to jesse/gd5-x-wip on origin"
                .into(),
        ),
        ..DevJobReport::default()
    };
    assert!(
        !stopped_at_time_limit(&report, Some("OOMKilled")),
        "a SIGTERM the Job's own deadline does not explain is not the time limit"
    );
    assert!(stopped_at_time_limit(
        &report,
        Some("DeadlineExceeded: Job was active longer than specified deadline")
    ));

    let report = DevJobReport {
        failure: Some("cargo test exited 101".into()),
        ..DevJobReport::default()
    };
    assert!(!stopped_at_time_limit(&report, None));
}

// ---- continuation_decision --------------------------------------------------------------

fn checkpoint(tree: &str) -> crate::hostrun::sys::Checkpoint {
    crate::hostrun::sys::Checkpoint {
        sha: "deadbeef".into(),
        tree: tree.into(),
        subject: "checkpoint of jesse/gd5-x at 2026-11-26T10:00:00Z [skip ci]".into(),
        parent_count: 1,
    }
}

/// [`continuation_decision`]'s defaults: nothing cancelled or killed, no pull request, stopped
/// at the limit, no question, a usable checkpoint, link 0 of at most 3, no previous to compare.
struct Case<'a> {
    cancelled: bool,
    oom_killed: bool,
    has_pull_request: bool,
    stopped_at_limit: bool,
    needs_you: bool,
    checkpoint: Result<crate::hostrun::sys::Checkpoint, &'a str>,
    current_link: u32,
    max_continuations: u32,
    previous: Option<(&'a str, &'a str)>,
}

impl Default for Case<'_> {
    fn default() -> Self {
        Case {
            cancelled: false,
            oom_killed: false,
            has_pull_request: false,
            stopped_at_limit: true,
            needs_you: false,
            checkpoint: Ok(checkpoint("tree1")),
            current_link: 0,
            max_continuations: 3,
            previous: None,
        }
    }
}

fn decide(c: Case) -> ContinuationDecision {
    continuation_decision(
        c.cancelled,
        c.oom_killed,
        c.has_pull_request,
        c.stopped_at_limit,
        c.needs_you,
        c.checkpoint.as_ref().map_err(|e| *e),
        c.current_link,
        c.max_continuations,
        c.previous,
    )
}

fn stops(d: &ContinuationDecision, needle: &str) -> bool {
    matches!(d, ContinuationDecision::Stop(why) if why.contains(needle))
}

#[test]
fn continuation_decision_follows_its_rules_in_order() {
    // The B248 shape: capped, checkpoint present, link 0, max 3: continue as link 1.
    assert_eq!(
        decide(Case::default()),
        ContinuationDecision::Continue { link: 1 }
    );
    // The B247 shape: capped, no checkpoint: stop, naming why.
    assert!(stops(
        &decide(Case {
            checkpoint: Err("jesse/gd5-x-wip does not exist on origin"),
            ..Case::default()
        }),
        "does not exist"
    ));
    // Rule 1: cancelled, first match, whatever else is true.
    assert!(stops(
        &decide(Case {
            cancelled: true,
            ..Case::default()
        }),
        "cancelled"
    ));
    // Rule 2: killed for memory.
    assert!(stops(
        &decide(Case {
            oom_killed: true,
            ..Case::default()
        }),
        "memory"
    ));
    // A pull request already (DJ67): no longer a stop of its own. The run goes on, on that
    // pull request ([`a_capped_run_with_a_pull_request_continues_on_it`]).
    assert_eq!(
        decide(Case {
            has_pull_request: true,
            ..Case::default()
        }),
        ContinuationDecision::ContinueOnPullRequest { link: 1 }
    );
    // Rule 4: did not stop at its time limit.
    assert!(stops(
        &decide(Case {
            stopped_at_limit: false,
            ..Case::default()
        }),
        "did not stop"
    ));
    // Rule 5: the agent asked a question.
    assert!(stops(
        &decide(Case {
            needs_you: true,
            ..Case::default()
        }),
        "NEEDS YOU"
    ));
    // Rule 6: the checkpoint could not be read (collapsed with "no checkpoint" by the caller).
    assert!(stops(
        &decide(Case {
            checkpoint: Err("the checkpoint could not be read: rate limited"),
            ..Case::default()
        }),
        "rate limited"
    ));
    // Rule 7: already at the cap.
    assert!(stops(
        &decide(Case {
            current_link: 3,
            max_continuations: 3,
            ..Case::default()
        }),
        "max_continuations"
    ));
    assert_eq!(
        decide(Case {
            current_link: 2,
            max_continuations: 3,
            ..Case::default()
        }),
        ContinuationDecision::Continue { link: 3 }
    );
    // 0 turns continuations off outright, even at link 0.
    assert!(stops(
        &decide(Case {
            max_continuations: 0,
            ..Case::default()
        }),
        "max_continuations"
    ));
    // Rule 8: no progress since the checkpoint this run itself resumed from.
    assert!(stops(
        &decide(Case {
            previous: Some(("GD5", "tree1")),
            ..Case::default()
        }),
        "no progress since GD5"
    ));
    // Different tree: real progress, continues.
    assert_eq!(
        decide(Case {
            previous: Some(("GD5", "tree0")),
            ..Case::default()
        }),
        ContinuationDecision::Continue { link: 1 }
    );
}

fn stops_for_reply(d: &ContinuationDecision, needle: &str) -> bool {
    matches!(d, ContinuationDecision::StopForReply(why) if why.contains(needle))
}

/// DJ67 (a): a capped run whose report names a pull request, stopped at its limit with a usable
/// checkpoint, under the cap and with progress since the previous link, continues on that pull
/// request, numbered as any other link.
#[test]
fn a_capped_run_with_a_pull_request_continues_on_it() {
    // Link 0 with a pull request is in the rules test above.
    assert_eq!(
        decide(Case {
            has_pull_request: true,
            current_link: 2,
            max_continuations: 3,
            previous: Some(("B419f-c2", "tree0")),
            ..Case::default()
        }),
        ContinuationDecision::ContinueOnPullRequest { link: 3 }
    );
    // Without a pull request it is today's continuation.
    assert_eq!(
        decide(Case {
            current_link: 2,
            previous: Some(("B419f-c2", "tree0")),
            ..Case::default()
        }),
        ContinuationDecision::Continue { link: 3 }
    );
}

/// DJ67 (b): the cap, the no progress check and an unusable checkpoint apply to a link on a
/// pull request exactly as to the others; with a pull request the stop waits on a reply.
#[test]
fn a_capped_run_with_a_pull_request_still_stops_at_the_cap_without_progress_or_checkpoint() {
    let pr = |c: Case<'static>| {
        decide(Case {
            has_pull_request: true,
            ..c
        })
    };
    assert!(stops_for_reply(
        &pr(Case {
            previous: Some(("B419f", "tree1")),
            ..Case::default()
        }),
        "no progress since B419f"
    ));
    assert!(stops_for_reply(
        &pr(Case {
            current_link: 3,
            max_continuations: 3,
            ..Case::default()
        }),
        "max_continuations"
    ));
    assert!(stops_for_reply(
        &pr(Case {
            max_continuations: 0,
            ..Case::default()
        }),
        "max_continuations"
    ));
    assert!(stops_for_reply(
        &pr(Case {
            checkpoint: Err("jesse/gd5-x-wip does not exist on origin"),
            ..Case::default()
        }),
        "does not exist"
    ));
    // Without a pull request the same stops are plain ones (the rules test above).
}

/// A continuation on a pull request runs as a reply's next Job does: held while the run's
/// review is not answered, else answering. Never with no `REVIEW`, which the entrypoint refuses
/// while the branch is on origin.
#[test]
fn a_continuation_on_a_pull_request_continues_the_branch_in_every_review_mode() {
    for (capped, next) in [
        (Some(ReviewMode::Hold), ReviewMode::ContinueHold),
        (Some(ReviewMode::ContinueHold), ReviewMode::ContinueHold),
        (Some(ReviewMode::Answer), ReviewMode::Answer),
        (None, ReviewMode::Answer),
    ] {
        assert_eq!(pull_request_continuation_review(capped), next, "{capped:?}");
    }
}

/// DJ67 (c): cancelled, killed for memory, `NEEDS YOU` and a run that did not stop at its limit
/// still stop as today, whatever the pull request: they come before the pull request matters.
#[test]
fn cancelled_oom_and_needs_you_stop_before_the_pull_request_rule() {
    for (case, needle) in [
        (
            Case {
                cancelled: true,
                ..Case::default()
            },
            "cancelled",
        ),
        (
            Case {
                oom_killed: true,
                ..Case::default()
            },
            "memory",
        ),
        (
            Case {
                needs_you: true,
                ..Case::default()
            },
            "NEEDS YOU",
        ),
        (
            Case {
                stopped_at_limit: false,
                ..Case::default()
            },
            "did not stop",
        ),
    ] {
        let d = decide(Case {
            has_pull_request: true,
            ..case
        });
        assert!(stops(&d, needle), "{needle}: {d:?}");
    }
}

/// DJ67 (e): a cloud start that names no timeout gets the cloud's effective maximum, not the
/// cluster's 120 minute default.
#[test]
fn a_cloud_run_with_no_timeout_gets_the_effective_cloud_maximum() {
    let s = CloudSettings::default();
    let max = s.effective_max_timeout_minutes();
    assert!(max > crate::devjob::DEFAULT_TIMEOUT_MINUTES, "{max}");
    assert_eq!(cloud_capped_timeout_minutes(None, max), max);
    // An asked for timeout is still granted as asked, under the cap.
    assert_eq!(cloud_capped_timeout_minutes(Some(90), max), 90);
}

#[test]
fn max_continuations_defaults_to_3_0_parses_and_11_is_refused() {
    assert_eq!(CloudSettings::default().max_continuations, 3);
    let s = |max: u32| {
        CloudSettings::from_toml(
            Some(CloudToml {
                enabled: true,
                max_continuations: Some(max),
                ..CloudToml::default()
            }),
            "",
        )
    };
    assert_eq!(s(0).max_continuations, 0);
    assert!(s(0)
        .problems(true)
        .iter()
        .all(|p| !p.contains("max_continuations")));
    assert!(s(11)
        .problems(true)
        .iter()
        .any(|p| p.contains("max_continuations")));
}

// ---- the continuation prompt --------------------------------------------------------------

#[test]
fn the_continuation_prompt_is_pinned_and_strips_any_earlier_section() {
    let base = "Do the thing.\n";
    let input = ContinuationPromptInput {
        link: 1,
        max: 3,
        root: "B248",
        previous: "B248",
        minutes: 315,
        branch: "jesse/gd5-x",
        sha: "deadbeef",
        base: "main",
        main_red_note: None,
    };
    let want = "Do the thing.\n\n### Continuation\n\n\
        First run `git fetch origin` and merge `origin/main` into this branch: never rebase, \
        never force push. Commit the uncommitted changes in the work tree before that merge.\n\n\
        This is continuation 1 of at most 3 of cloud run B248. The attempt before this one \
        (B248) reached its 315 minute time limit before it finished, and its work was saved: \
        your branch jesse/gd5-x starts from its checkpoint deadbeef, with its commits on the \
        branch and its uncommitted changes in the work tree. If the environment variable \
        JESSE_PROGRESS_FILE names a file that exists, read it first: it says what the earlier \
        attempts finished and what they meant to do next. Continue the task above from there. \
        Do not start over, and do not redo work that is already committed and passing. Keep \
        that file up to date as you go (what is done, what is next), never put this prompt's \
        text or any secret in it, because it is pushed to the repository with your checkpoints, \
        and commit after each step you finish: you have the same time limit.\n";
    assert_eq!(continuation_prompt(base, &input), want);

    // A prompt that already has one section keeps exactly one, with the pinned text.
    let already = "Do the thing.\n\n### Continuation\n\nstale text here.\n";
    let again = continuation_prompt(already, &input);
    assert_eq!(again, want);
    assert_eq!(again.matches("### Continuation").count(), 1);

    // While the base is red the section says so, once, even when the capped Job's prompt did.
    let note = "`main` is red.";
    let red = ContinuationPromptInput {
        main_red_note: Some(note),
        ..input
    };
    let told = continuation_prompt(base, &red);
    assert_eq!(told, format!("{}\n\n{note}\n", want.trim_end()));
    let base = format!("Do the thing.\n\n{note}\n");
    assert_eq!(continuation_prompt(&base, &red).matches(note).count(), 1);
}

/// The whole prompt a pod is given, not one section of it: a further round's Job, and the
/// continuation of each kind of Job, say the merge once, where what comes next begins.
#[test]
fn a_pods_whole_prompt_says_the_merge_once_whatever_job_it_continues() {
    use crate::hostrun::{mergebase, Round, RunRecord};
    let first = mergebase::merge_base_first("main");
    let prompt = |text: Option<&str>| {
        let mut rec = RunRecord {
            run_id: "GD5".into(),
            repo: "o/n".into(),
            branch: "jesse/gd5-x".into(),
            rounds: vec![Round {
                n: 1,
                ..Round::default()
            }],
            ..RunRecord::default()
        };
        if let Some(t) = text {
            rec.rounds.push(Round {
                n: 2,
                text: Some(mergebase::with_merge_base_first(t, "main", None)),
                ..Round::default()
            });
        }
        record_job(
            &rec,
            "Do it.",
            MergeDecision::No,
            Agent::Claude,
            240,
            None,
            &[],
        )
        .unwrap()
        .spec
        .prompt
    };
    let input = ContinuationPromptInput {
        link: 1,
        max: 3,
        root: "GD5",
        previous: "GD5",
        minutes: 60,
        branch: "jesse/gd5-x",
        sha: "deadbeef",
        base: "main",
        main_red_note: None,
    };
    let handoff = crate::hostrun::review::handoff_reply(&[], None);
    for text in [None, Some("Go on."), Some(handoff.as_str())] {
        let job = prompt(text);
        assert_eq!(job.matches(&first).count(), usize::from(text.is_some()));
        if text.is_some() {
            assert!(
                job.contains(&format!("What comes next:\n\n{first}\n\n")),
                "{job}"
            );
        }
        for next in [
            continuation_prompt(&job, &input),
            pull_request_continuation_prompt(&job, &input, "https://github.com/o/n/pull/7"),
        ] {
            assert_eq!(next.matches(&first).count(), 1, "{next}");
            assert!(
                next.contains(&format!("{CONTINUATION_HEADER}\n\n{first} ")),
                "{next}"
            );
            if let Some(t) = text {
                assert!(
                    next.contains(t.trim()),
                    "the round's own text stays: {next}"
                );
            }
            // And a continuation of that continuation.
            assert_eq!(
                continuation_prompt(&next, &input).matches(&first).count(),
                1
            );
        }
    }
}

#[test]
fn services_are_on_by_default_and_one_switch_turns_them_off() {
    assert!(CloudSettings::default().services);
    let t: DevJobToml = toml::from_str("[cloud]\nservices = false\n").unwrap();
    assert!(!CloudSettings::from_toml(t.cloud, "/home/u").services);
    let t: DevJobToml = toml::from_str("[cloud]\nservices = true\n").unwrap();
    assert!(CloudSettings::from_toml(t.cloud, "/home/u").services);
    // The live size leaves the agent plenty.
    let live = CloudSettings {
        burst_size: "s-8vcpu-32gb-amd".into(),
        job_memory_gi: 28,
        job_memory_request_gi: 26,
        job_cpu: 8,
        job_cpu_request: 7,
        ..CloudSettings::default()
    };
    assert!(
        live.resource_problems().is_empty(),
        "{:?}",
        live.resource_problems()
    );
    assert_eq!(
        live.job_resources().agent(true),
        AgentResources {
            memory_request_mi: 25984,
            memory_limit_mi: 27392,
            cpu_request_milli: 6250,
            cpu_limit_milli: 7250,
        }
    );
    // Off, the agent has the whole pod, as before.
    assert_eq!(
        live.job_resources().agent(false),
        AgentResources {
            memory_request_mi: 26 * 1024,
            memory_limit_mi: 28 * 1024,
            cpu_request_milli: 7000,
            cpu_limit_milli: 8000,
        }
    );
    // The 8 GB worker's defaults still fit beside the sidecars.
    let small = CloudSettings {
        burst_size: "s-4vcpu-8gb-intel".into(),
        ..CloudSettings::from_toml(
            toml::from_str::<DevJobToml>("[cloud]\nburst_size = \"s-4vcpu-8gb-intel\"\n")
                .unwrap()
                .cloud,
            "/home/u",
        )
    };
    assert!(
        small.resource_problems().is_empty(),
        "{:?}",
        small.resource_problems()
    );
}

#[test]
fn the_bridge_refuses_a_size_that_leaves_the_agent_under_2gi_or_1_cpu() {
    // A 3 Gi limit leaves the agent 1.75 Gi once the sidecars have their 1.25 Gi.
    let t: DevJobToml = toml::from_str(
        "[cloud]\nenabled = true\njob_memory_gi = 3\njob_memory_request_gi = 2\n\
         job_cpu = 1\njob_cpu_request = 1\n",
    )
    .unwrap();
    let s = CloudSettings::from_toml(t.cloud, "/home/u");
    let p = s.problems(true).join("\n");
    for needle in [
        "job_memory_request_gi 2 / job_memory_gi 3 leave the agent 1408Mi / 1792Mi once \
         Postgres and Redis have theirs, less than 2Gi",
        "job_cpu_request 1 / job_cpu 1 leave the agent 250m / 250m CPU once Postgres and Redis \
         have theirs, less than 1",
    ] {
        assert!(p.contains(needle), "{needle} missing from:\n{p}");
    }
    // At the floor exactly: 2 Gi and 1 CPU left to the agent's limits is allowed, a request
    // under it is not.
    let floor = CloudSettings {
        job_memory_gi: 4,
        job_memory_request_gi: 3,
        job_cpu: 2,
        job_cpu_request: 2,
        ..CloudSettings::default()
    };
    assert_eq!(floor.job_resources().agent(true).memory_limit_mi, 2816);
    assert!(
        floor.resource_problems().is_empty(),
        "{:?}",
        floor.resource_problems()
    );
    let cpu_short = CloudSettings {
        job_cpu: 2,
        job_cpu_request: 1,
        ..CloudSettings::default()
    };
    assert!(cpu_short
        .resource_problems()
        .join("\n")
        .contains("job_cpu_request 1 / job_cpu 2 leave the agent 250m / 1250m CPU"));
    // A request equal to its limit would give the agent a request above its own limit.
    let equal = CloudSettings {
        job_memory_gi: 14,
        job_memory_request_gi: 14,
        ..CloudSettings::default()
    };
    assert!(equal.resource_problems().join("\n").contains(
        "job_memory_request_gi 14 must be below job_memory_gi 14 with services on: the agent \
         would request 13696Mi under a 13056Mi limit"
    ));
    // Services off: the same sizes are today's, and boot.
    for c in [&s, &equal] {
        let off = CloudSettings {
            services: false,
            ..(*c).clone()
        };
        assert!(
            off.resource_problems().is_empty(),
            "{:?}",
            off.resource_problems()
        );
    }
}

#[test]
fn a_memory_kill_at_the_agents_share_reads_in_gi() {
    let mut pod = oom_pod("OOMKilled", false);
    pod.spec.as_mut().unwrap().containers[0]
        .resources
        .as_mut()
        .unwrap()
        .limits
        .as_mut()
        .unwrap()
        .insert(
            "memory".into(),
            k8s_openapi::apimachinery::pkg::api::resource::Quantity("27392Mi".into()),
        );
    assert_eq!(
        crate::devjob::oom_killed_line(&pod).as_deref(),
        Some("killed at the 26.75 Gi memory limit (OOMKilled)")
    );
}

#[test]
fn the_largest_configured_sizes_convert_exactly_with_services_on_or_off() {
    let huge = JobResources {
        memory_gi: u32::MAX,
        memory_request_gi: 12,
        cpu: u32::MAX,
        cpu_request: 3,
    };
    let on = huge.agent(true);
    assert_eq!(on.memory_limit_mi, u64::from(u32::MAX) * 1024 - 1280);
    assert_eq!(on.cpu_limit_milli, u64::from(u32::MAX) * 1000 - 750);
    assert_eq!(on.build_jobs(), u64::from(u32::MAX) - 1);
    let off = huge.agent(false);
    assert_eq!(off.memory_limit_mi, u64::from(u32::MAX) * 1024);
    assert_eq!(memory_quantity(off.memory_limit_mi), "4294967295Gi");
    assert_eq!(cpu_quantity(off.cpu_limit_milli), "4294967295");
    // The size that wrapped to 16 Gi in u32 keeps its full limit.
    let wrapping = JobResources {
        memory_gi: 4_194_320,
        ..huge
    };
    assert_eq!(
        memory_quantity(wrapping.agent(false).memory_limit_mi),
        "4194320Gi"
    );
    assert_eq!(
        wrapping.agent(true).memory_limit_mi,
        4_194_320u64 * 1024 - 1280
    );
}

// ---- kc-burst's own max_ttl, and the effective caps that follow it ------------------------

fn write_kc_burst_config(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

#[test]
fn kc_bursts_own_config_reads_max_ttl_or_explains_why_not() {
    let dir = std::env::temp_dir().join(format!("jesse-kcburst-{}", random_hex()));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        read_kc_burst_max_ttl(&write_kc_burst_config(
            &dir,
            "eight.toml",
            "max_ttl = \"8h\"\n"
        )),
        Some(480)
    );
    assert_eq!(
        read_kc_burst_max_ttl(&write_kc_burst_config(
            &dir,
            "twelve.toml",
            "max_ttl = \"12h\"\n"
        )),
        Some(720)
    );
    assert_eq!(
        read_kc_burst_max_ttl(&write_kc_burst_config(
            &dir,
            "mixed.toml",
            "max_ttl = \"11h 30m\"\n"
        )),
        Some(690)
    );
    assert_eq!(
        read_kc_burst_max_ttl(&dir.join("missing.toml")),
        None,
        "a missing file"
    );
    assert_eq!(
        read_kc_burst_max_ttl(&write_kc_burst_config(&dir, "no_key.toml", "other = 1\n")),
        None,
        "no top level max_ttl"
    );
    assert_eq!(
        read_kc_burst_max_ttl(&write_kc_burst_config(
            &dir,
            "not_toml.toml",
            "{{{ this is not toml at all"
        )),
        None,
        "not TOML"
    );
    assert_eq!(
        read_kc_burst_max_ttl(&write_kc_burst_config(
            &dir,
            "unparseable.toml",
            "max_ttl = \"soon\"\n"
        )),
        None,
        "max_ttl does not parse as a duration"
    );
}

#[test]
fn effective_caps_follow_kc_bursts_live_max_ttl_when_it_is_lower() {
    let base = CloudSettings {
        worker_life_minutes: 720,
        max_timeout_minutes: 555,
        ..CloudSettings::default()
    };
    let eight_hours = CloudSettings {
        kc_burst_max_ttl_minutes: Some(480),
        ..base.clone()
    };
    assert_eq!(eight_hours.effective_worker_life_minutes(), 480);
    assert_eq!(eight_hours.effective_max_timeout_minutes(), 315);

    let twelve_hours = CloudSettings {
        kc_burst_max_ttl_minutes: Some(720),
        ..base.clone()
    };
    assert_eq!(twelve_hours.effective_worker_life_minutes(), 720);
    assert_eq!(twelve_hours.effective_max_timeout_minutes(), 555);

    let unread = CloudSettings {
        kc_burst_max_ttl_minutes: None,
        ..base.clone()
    };
    assert_eq!(unread.effective_worker_life_minutes(), 720);
    assert_eq!(unread.effective_max_timeout_minutes(), 555);

    // A configured max_timeout_minutes below every ceiling above stays exactly what it is.
    for kc_burst_max_ttl_minutes in [Some(480), Some(720), None] {
        let s = CloudSettings {
            max_timeout_minutes: 200,
            kc_burst_max_ttl_minutes,
            ..base.clone()
        };
        assert_eq!(s.effective_max_timeout_minutes(), 200);
    }
}

#[test]
fn cloud_capped_timeout_minutes_is_fed_the_effective_cap() {
    let base = CloudSettings {
        worker_life_minutes: 720,
        max_timeout_minutes: 555,
        ..CloudSettings::default()
    };
    let eight_hours = CloudSettings {
        kc_burst_max_ttl_minutes: Some(480),
        ..base.clone()
    };
    let granted =
        cloud_capped_timeout_minutes(Some(600), eight_hours.effective_max_timeout_minutes());
    assert_eq!(granted, 315);
    assert!(timeout_reduced_note(Some(600), granted, "the cloud").is_some());

    let twelve_hours = CloudSettings {
        kc_burst_max_ttl_minutes: Some(720),
        ..base.clone()
    };
    let granted =
        cloud_capped_timeout_minutes(Some(600), twelve_hours.effective_max_timeout_minutes());
    assert_eq!(granted, 555);
    assert!(timeout_reduced_note(Some(600), granted, "the cloud").is_some());
}

#[test]
fn job_deadline_seconds_always_equals_active_deadline_seconds() {
    for minutes in [555u64, 60u64] {
        let mut spec = DevJobSpec::validate(
            args(json!({ "repo": "jeremyandrews/trovato", "prompt": "x", "branch_slug": "gd5-x" })),
            Agent::Claude,
        )
        .unwrap();
        spec.timeout_minutes = minutes;
        let extras = CloudJobExtras {
            run_id: "GD5".into(),
            merge: MergeDecision::No,
            merge_deny: CloudSettings::default().merge_deny_env(),
            resources: CloudSettings::default().job_resources(),
            services: CloudSettings::default().services,
            agent_idle_minutes: DEFAULT_AGENT_IDLE_MINUTES,
            chain: None,
            review: None,
            secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
            claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
        };
        let image = format!(
            "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:{}",
            "c".repeat(64)
        );
        let job = build_cloud_job(
            "jesse-dev",
            "agent-gd5-x-abcde",
            "prompt-gd5-x-abcde",
            &image,
            &spec,
            &extras,
            "turn",
        );
        let v = serde_json::to_value(&job).unwrap();
        let deadline = v["spec"]["activeDeadlineSeconds"].as_u64().unwrap();
        let env: BTreeMap<String, String> = v["spec"]["template"]["spec"]["containers"][0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["name"].as_str().unwrap().to_string(),
                    // JOB_UID has no literal "value": it comes from a fieldRef.
                    e["value"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        assert_eq!(env["JOB_DEADLINE_SECONDS"], deadline.to_string());
        assert_eq!(cloud_deadline_secs(&spec), deadline);
    }
    // Named numbers, as a guard against drift: 555 minutes is 705 minutes (42300s) of deadline.
    let mut spec555 = DevJobSpec::validate(
        args(json!({ "repo": "jeremyandrews/trovato", "prompt": "x", "branch_slug": "gd5-x" })),
        Agent::Claude,
    )
    .unwrap();
    spec555.timeout_minutes = 555;
    assert_eq!(cloud_deadline_secs(&spec555), 42300);
}

// ---- one run pipeline: a continuation and an unnamed take, found from kc1's Jobs ----------

fn annotated(
    name: &str,
    created: u64,
    continuation_of: Option<&str>,
) -> (k8s_openapi::api::batch::v1::Job, JobView) {
    let mut job = k8s_openapi::api::batch::v1::Job::default();
    if let Some(of) = continuation_of {
        job.metadata.annotations = Some(
            [(ANN_CONTINUATION_OF.to_string(), of.to_string())]
                .into_iter()
                .collect(),
        );
    }
    (job, view(name, created, true, None))
}

#[test]
fn a_capped_links_continuation_is_found_by_its_annotation_on_every_pass() {
    let jobs = vec![
        annotated("agent-b248-1", 1, None),
        annotated("agent-b248-2", 5, Some("B248")),
        annotated("agent-x-2", 6, Some("X1")),
    ];
    assert_eq!(
        continuation_job(&jobs, "B248").as_deref(),
        Some("agent-b248-2")
    );
    assert_eq!(continuation_job(&jobs, "B248-c2"), None);
    // A retried pass that made it twice: the newest.
    let mut two = jobs.clone();
    two.push(annotated("agent-b248-3", 9, Some("B248")));
    assert_eq!(
        continuation_job(&two, "B248").as_deref(),
        Some("agent-b248-3")
    );
}

#[test]
fn a_run_taken_before_a_restart_adopts_only_its_own_job_made_after_the_take() {
    let taken_ms = 1_794_000_000_000u64;
    let rec = crate::hostrun::RunRecord {
        run_id: "GD5".into(),
        cloud: Some(crate::hostrun::CloudPart {
            taken_at: Some(crate::hostrun::rfc(taken_ms)),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut older = view("agent-gd5-old", taken_ms - 10 * 60_000, false, Some(true));
    older.run_id = Some("GD5".into());
    let mut other = view("agent-gd6-new", taken_ms + 1000, true, None);
    other.run_id = Some("GD6".into());
    assert!(adopted_job(&[older.clone(), other.clone()], &rec).is_none());
    // Kubernetes stamps whole seconds: a Job a moment "before" the take is still its own.
    let mut own = view("agent-gd5-new", taken_ms - 500, true, None);
    own.run_id = Some("GD5".into());
    assert_eq!(
        adopted_job(&[older, own, other], &rec).map(|v| v.name.as_str()),
        Some("agent-gd5-new")
    );
}

#[test]
fn devjob_list_lists_a_cloud_run_once_as_its_record_not_again_as_its_job() {
    let mut listed = json!({
        "running": [{ "job_name": "agent-a", "run_id": "s-a" }],
        "queued": [{ "job_name": "agent-b", "run_id": "s-b-c2" }],
        "finished": [{ "job_name": "agent-old", "run_id": "s-old" }, { "run_id": "x" }],
    });
    let owned: std::collections::HashSet<String> = ["agent-a", "agent-b"]
        .map(String::from)
        .into_iter()
        .collect();
    crate::devjob::drop_owned(&mut listed, &owned);
    assert_eq!(
        listed,
        json!({
            "running": [],
            "queued": [],
            "finished": [{ "job_name": "agent-old", "run_id": "s-old" }, { "run_id": "x" }],
        })
    );
}

// ---- the mailbox (DJ33) ----------------------------------------------------------------------

#[test]
fn the_cloud_job_mounts_the_runs_mailbox_read_only_and_optional() {
    let v = trovato_job(false);
    let pod = &v["spec"]["template"]["spec"];
    let vols = pod["volumes"].as_array().unwrap();
    let steer = vols
        .iter()
        .find(|v| v["name"] == "steer")
        .expect("a mailbox volume");
    assert_eq!(steer["configMap"]["name"], "steer-dj25");
    assert_eq!(
        steer["configMap"]["optional"], true,
        "a Job whose ConfigMap is gone still starts"
    );
    let agent = &pod["containers"][0];
    let mount = agent["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "steer")
        .expect("the agent mounts it");
    assert_eq!(
        mount["mountPath"],
        crate::hostrun::mailbox::CLOUD_MAILBOX_PATH
    );
    assert_eq!(mount["readOnly"], true);
    assert_eq!(
        env_of(agent)[crate::hostrun::mailbox::MAILBOX_ENV],
        crate::hostrun::mailbox::CLOUD_MAILBOX_PATH
    );
}

#[test]
fn a_continuation_mounts_the_mailbox_of_the_chains_run() {
    let spec = DevJobSpec::validate(
        args(json!({ "repo": "jeremyandrews/trovato", "prompt": "x", "branch_slug": "dj25-x" })),
        Agent::Claude,
    )
    .unwrap();
    let extras = CloudJobExtras {
        run_id: "DJ25-c2".into(),
        merge: MergeDecision::AtGreen,
        merge_deny: CloudSettings::default().merge_deny_env(),
        resources: live_resources(),
        services: false,
        agent_idle_minutes: DEFAULT_AGENT_IDLE_MINUTES,
        chain: Some(ChainExtras {
            root: "DJ25".into(),
            link: 1,
            continuation_of: "DJ25".into(),
            chain_json: "[]".into(),
        }),
        review: None,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: crate::devjob::cloud::DEFAULT_CLOUD_MODEL.into(),
    };
    let job = build_cloud_job("jesse-dev", "a", "p", "img", &spec, &extras, "turn");
    let v = serde_json::to_value(&job).unwrap();
    let vols = v["spec"]["template"]["spec"]["volumes"].as_array().unwrap();
    assert!(vols
        .iter()
        .any(|v| v["name"] == "steer" && v["configMap"]["name"] == "steer-dj25"));
}

#[test]
fn the_mailbox_config_map_holds_the_waiting_messages_and_drops_the_settled() {
    use crate::hostrun::{mailbox, RunMessage, RunRecord};
    let m = |id: &str, delivered: Option<&str>, channel: &str| RunMessage {
        id: id.into(),
        text: format!("text {id}"),
        queued_at: "2026-11-27T15:00:00.000Z".into(),
        delivered_at: delivered.map(str::to_string),
        channel: channel.into(),
        round: 1,
        carried_to_round: None,
        merge_base: false,
    };
    let rec = RunRecord {
        run_id: "DJ33".into(),
        messages: vec![
            m("ma", None, mailbox::CHANNEL_TOOL_CALL),
            m(
                "mb",
                Some("2026-11-27T15:01:00.000Z"),
                mailbox::CHANNEL_TOOL_CALL,
            ),
            m("mc", None, mailbox::CHANNEL_NEXT_ROUND),
        ],
        ..RunRecord::default()
    };
    let waiting = waiting_steer(&rec);
    assert_eq!(waiting.len(), 1, "only what the hook is to hand over");
    let (key, body) = waiting.iter().next().unwrap();
    assert_eq!(key, &rec.messages[0].file_name());
    let back: mailbox::MailMessage = serde_json::from_str(body).unwrap();
    assert_eq!(back.text, "text ma");
    assert_eq!(settled_steer(&rec), vec![rec.messages[1].file_name()]);
    let cm = steer_config_map("jesse-dev", "DJ33", &waiting);
    assert_eq!(cm["metadata"]["name"], "steer-dj33");
    assert_eq!(cm["metadata"]["labels"][LABEL_RUN_ID], "DJ33");
    let parsed: k8s_openapi::api::core::v1::ConfigMap = serde_json::from_value(cm).unwrap();
    assert_eq!(parsed.data.unwrap().len(), 1);
}

// ---- the mailbox against a fake API server ---------------------------------------------------

/// Every request the fake API server saw: `METHOD path?query`.
type Seen = Arc<Mutex<Vec<String>>>;

/// A Kubernetes API that answers each request with `answer(method, path)`.
fn fake_kube(answer: fn(&str, &str) -> (u16, String)) -> (kube::Client, Seen) {
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let svc = tower::service_fn(move |req: axum::http::Request<kube::client::Body>| {
        let (method, uri) = (req.method().to_string(), req.uri().clone());
        log.lock().unwrap().push(format!(
            "{method} {}{}",
            uri.path(),
            uri.query()
                .filter(|q| !q.is_empty())
                .map(|q| format!("?{q}"))
                .unwrap_or_default()
        ));
        let (code, body) = answer(&method, uri.path());
        async move {
            Ok::<_, std::convert::Infallible>(
                axum::http::Response::builder()
                    .status(code)
                    .header("content-type", "application/json")
                    .body(kube::client::Body::from(body.into_bytes()))
                    .unwrap(),
            )
        }
    });
    (kube::Client::new(svc, "jesse-dev"), seen)
}

fn status(code: u16) -> (u16, String) {
    (
        code,
        json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "message": "no",
                "reason": "x", "code": code })
        .to_string(),
    )
}

fn ok_config_map(name: &str) -> (u16, String) {
    (
        200,
        json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": { "name": name } })
            .to_string(),
    )
}

struct NoBurst;

impl Burst for NoBurst {
    fn up(&self, _: &str, _: u64) -> BurstFuture<'_, String> {
        Box::pin(async { Err("no".into()) })
    }
    fn down(&self, _: &str) -> BurstFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn extend(&self, _: &str, _: Duration) -> BurstFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn status(&self) -> BurstFuture<'_, Vec<BurstWorker>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// A cloud server on the fake API, with a Studio holding the run `DJ33` on the Job `job-a` and
/// one message waiting for the hook, queued ten seconds ago.
fn steer_rig(answer: fn(&str, &str) -> (u16, String)) -> (DevJobs, Seen, PathBuf) {
    use crate::hostrun::{mailbox, HostRunSettings, HostRunToml, HostRuns, RunMessage, RunRecord};
    let base = std::env::temp_dir().join(format!("jesse-steer-kube-{}", random_hex()));
    let st = HostRunSettings::from_toml(
        Some(HostRunToml {
            enabled: true,
            root: Some(base.join("root")),
            ..HostRunToml::default()
        }),
        &base.to_string_lossy(),
        "/bin/echo",
    );
    let dir = st.run_dir("DJ33");
    std::fs::create_dir_all(&dir).unwrap();
    let queued = crate::hostrun::rfc(crate::hostrun::now_ms() - 10_000);
    let rec = RunRecord {
        run_id: "DJ33".into(),
        repo: "o/n".into(),
        status: crate::hostrun::RunStatus::Running,
        cloud: Some(crate::hostrun::CloudPart {
            taken_at: Some(queued.clone()),
            job_name: Some("job-a".into()),
            jobs: vec!["job-a".into()],
            ..Default::default()
        }),
        messages: vec![RunMessage {
            id: "m1".into(),
            text: "Narrow the scope.".into(),
            queued_at: queued,
            channel: mailbox::CHANNEL_TOOL_CALL.into(),
            round: 1,
            ..Default::default()
        }],
        ..RunRecord::default()
    };
    std::fs::write(dir.join("run.json"), serde_json::to_vec(&rec).unwrap()).unwrap();
    let studio = Arc::new(HostRuns::production(st, base.join("notes")));
    let (client, seen) = fake_kube(answer);
    let jobs = DevJobs {
        settings: DevJobSettings {
            namespace: "jesse-dev".into(),
            ..DevJobSettings::default()
        },
        default_agent: Agent::Claude,
        client,
        sink: std::sync::OnceLock::new(),
        tails: Mutex::new(HashMap::new()),
        full_logs: Mutex::new(HashMap::new()),
        unowned_logs: Mutex::new(std::collections::HashSet::new()),
        wake: Arc::new(tokio::sync::Notify::new()),
        gate: tokio::sync::Mutex::new(()),
        studio: std::sync::OnceLock::new(),
        cloud: std::sync::OnceLock::new(),
        rt: Some(CloudRuntime::new(
            CloudSettings::default(),
            Arc::new(NoBurst),
        )),
        peers: std::sync::OnceLock::new(),
    };
    let _ = jobs.studio.set(studio);
    (jobs, seen, base)
}

#[tokio::test]
async fn a_delivery_line_is_found_however_much_the_agent_printed_after_it() {
    let (jobs, seen, base) = steer_rig(|method, path| match (method, path) {
        ("GET", p) if p.ends_with("/pods/pod-a/log") => {
            // The delivery, then far more than any fixed tail would keep.
            let mut log =
                String::from("building\nJESSE_MESSAGE_DELIVERED m1 2026-11-27T15:00:07.000Z\n");
            for i in 0..6000 {
                log.push_str(&format!("compiling crate {i}\n"));
            }
            (200, log)
        }
        ("PATCH", "/api/v1/namespaces/jesse-dev/configmaps/steer-dj33") => {
            ok_config_map("steer-dj33")
        }
        _ => status(500),
    });
    let rec = jobs
        .settle_delivered("job-a", Some("pod-a"), None, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rec.messages[0].delivered_at.as_deref(),
        Some("2026-11-27T15:00:07.000Z")
    );
    let seen = seen.lock().unwrap().clone();
    let read = seen.iter().find(|c| c.contains("/log")).unwrap();
    assert!(
        read.contains("sinceSeconds="),
        "read from the message on: {read}"
    );
    assert!(!read.contains("tailLines"), "not a fixed tail: {read}");
    // The delivered message comes out of the ConfigMap.
    assert!(seen
        .iter()
        .any(|c| c == "PATCH /api/v1/namespaces/jesse-dev/configmaps/steer-dj33"));
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn a_delivered_message_still_in_the_config_map_stops_what_would_mount_it() {
    // The trim fails: settling answers an error, so the Job's report (and any continuation
    // that would mount the ConfigMap) waits for the next pass.
    let (jobs, _seen, base) = steer_rig(|method, path| match (method, path) {
        ("GET", p) if p.ends_with("/log") => (
            200,
            "JESSE_MESSAGE_DELIVERED m1 2026-11-27T15:00:07.000Z\n".into(),
        ),
        _ => status(500),
    });
    let e = jobs
        .settle_delivered("job-a", Some("pod-a"), None, false)
        .await
        .unwrap_err();
    assert!(e.contains("could not trim steer-dj33"), "{e}");
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn an_unread_merge_message_leaves_the_config_map_before_a_continuation_can_mount_it() {
    for (code, ended) in [(200, false), (200, true), (500, true)] {
        let answer: fn(&str, &str) -> (u16, String) = match code {
            200 => |method, path| match (method, path) {
                ("GET", p) if p.ends_with("/log") => (200, "building\n".into()),
                ("PATCH", _) => ok_config_map("steer-dj33"),
                _ => status(500),
            },
            _ => |method, path| match (method, path) {
                ("GET", p) if p.ends_with("/log") => (200, "building\n".into()),
                _ => status(500),
            },
        };
        let (jobs, seen, base) = steer_rig(answer);
        let studio = jobs.studio.get().unwrap();
        crate::hostrun::update_run(&studio.settings.run_dir("DJ33"), |r| {
            r.messages[0].merge_base = true;
        })
        .unwrap();
        let got = jobs
            .settle_delivered("job-a", Some("pod-a"), None, ended)
            .await;
        let patched = seen.lock().unwrap().iter().any(|c| c.starts_with("PATCH"));
        // While the Job runs its agent may still read it. Once it ended it comes out, and one
        // that cannot come out stops what would mount it.
        assert_eq!(patched, ended);
        assert_eq!(got.is_err(), code == 500);
        let _ = std::fs::remove_dir_all(base);
    }
}

#[tokio::test]
async fn a_job_that_cannot_be_made_leaves_no_mailbox_behind() {
    let (jobs, seen, base) = steer_rig(|method, path| match (method, path) {
        ("GET", "/apis/batch/v1/namespaces/jesse-dev/jobs") => (
            200,
            json!({ "apiVersion": "batch/v1", "kind": "JobList", "metadata": {}, "items": [] })
                .to_string(),
        ),
        ("PATCH", p) if p.ends_with("/configmaps/steer-dj33") => status(404),
        ("POST", "/api/v1/namespaces/jesse-dev/configmaps") => ok_config_map("x"),
        ("DELETE", p) if p.contains("/configmaps/") => ok_config_map("x"),
        _ => status(500),
    });
    let rec = jobs.studio.get().unwrap().get("DJ33").unwrap();
    let run = record_job(
        &rec,
        "Do it.",
        MergeDecision::No,
        Agent::Claude,
        240,
        None,
        &[],
    )
    .unwrap();
    assert!(jobs.make_record_job(&run, "DJ33", "turn").await.is_err());
    let seen = seen.lock().unwrap().clone();
    let at = |c: &str| seen.iter().position(|x| x == c);
    let made = at("POST /api/v1/namespaces/jesse-dev/configmaps").expect("the mailbox was made");
    let gone = at("DELETE /api/v1/namespaces/jesse-dev/configmaps/steer-dj33")
        .unwrap_or_else(|| panic!("the mailbox was left behind: {seen:?}"));
    assert!(made < gone);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn the_delivery_read_starts_before_the_oldest_waiting_message() {
    use crate::hostrun::{mailbox, RunMessage, RunRecord};
    let now = 1_795_000_100_000;
    let m = |id: &str, at: u64, delivered: bool| RunMessage {
        id: id.into(),
        text: "t".into(),
        queued_at: crate::hostrun::rfc(at),
        delivered_at: delivered.then(|| "x".to_string()),
        channel: mailbox::CHANNEL_TOOL_CALL.into(),
        ..Default::default()
    };
    let rec = RunRecord {
        messages: vec![
            m("ma", now - 90_000, true),
            m("mb", now - 30_500, false),
            m("mc", now - 1_000, false),
        ],
        ..RunRecord::default()
    };
    let lp = steer_log_params(&rec, now).unwrap();
    assert_eq!(lp.since_seconds, Some(31 + STEER_LOG_SKEW_SECS));
    assert_eq!(lp.tail_lines, None);
    assert_eq!(lp.limit_bytes, Some(STEER_LOG_BYTES));
    assert!(steer_log_params(&RunRecord::default(), now).is_none());
}

// ---- DJ40: a worker a Job is pinned to is never idle -----------------------------------

/// A cloud Job as the bridge leaves it after [`pin_to_worker`]: released (or still queued) and
/// pinned to `worker`, unfinished unless `finished` says so.
fn pinned_job(name: &str, worker: Option<&str>, suspended: bool, finished: bool) -> (Job, JobView) {
    let mut j = json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": { "name": name, "labels": { "jesse.dev/devjob": "true" } },
        "spec": {
            "suspend": suspended,
            "template": { "spec": { "containers": [{ "name": "agent", "image": "x" }] } }
        },
    });
    if let Some(w) = worker {
        let pin = pin_to_worker(w);
        j["spec"]["template"]["spec"]["affinity"] =
            pin["spec"]["template"]["spec"]["affinity"].clone();
    }
    if finished {
        j["status"] = json!({ "conditions": [{ "type": "Failed", "status": "True", "reason": "DeadlineExceeded" }] });
    }
    let job: Job = serde_json::from_value(j).unwrap();
    let v = JobView::of(&job);
    (job, v)
}

fn pod_on(node: Option<&str>, phase: &str) -> Pod {
    let mut p = json!({
        "metadata": { "name": "p" },
        "spec": { "containers": [{ "name": "agent", "image": "x" }] },
        "status": { "phase": phase },
    });
    if let Some(n) = node {
        p["spec"]["nodeName"] = json!(n);
    }
    serde_json::from_value(p).unwrap()
}

/// B347, B348 and B326's continuation: resumed onto a fresh worker, whose pod was not bound yet
/// (the quota refused it, or the scheduler had not run), so the next pass saw the worker with no
/// pod, long idle since it joined, and stopped it; the pod pinned to it then waited for a node
/// that no longer existed until the Job's deadline.
#[test]
fn a_worker_a_released_job_is_pinned_to_is_busy_before_its_pod_is_bound() {
    let jobs = vec![pinned_job("agent-b347", Some("kcb-hegobx-1"), false, false)];
    let pods = vec![pod_on(None, "Pending")];
    let busy = busy_workers(&pods, &jobs);
    assert!(busy.contains("kcb-hegobx-1"), "{busy:?}");
    // So the pass never stops it as idle, however long it has been up.
    let w = PoolWorker {
        busy: busy.contains("kcb-hegobx-1"),
        ..worker("hegobx", false, 120, Some(200))
    };
    let plan = plan_pass(
        std::slice::from_ref(&w),
        &[],
        0,
        0,
        2,
        Duration::from_secs(600),
    );
    assert!(plan.down.is_empty(), "{plan:?}");
}

#[test]
fn a_finished_or_queued_job_does_not_hold_its_worker() {
    let jobs = vec![
        pinned_job("done", Some("kcb-a-1"), false, true),
        pinned_job("queued", Some("kcb-b-1"), true, false),
        pinned_job("unpinned", None, false, false),
    ];
    let busy = busy_workers(&[], &jobs);
    assert!(busy.is_empty(), "{busy:?}");
    // A live pod bound to a node still makes it busy, as before.
    let busy = busy_workers(&[pod_on(Some("kcb-c-1"), "Running")], &[]);
    assert!(busy.contains("kcb-c-1"));
    let busy = busy_workers(&[pod_on(Some("kcb-c-1"), "Failed")], &[]);
    assert!(busy.is_empty());
}

// ---- DJ41: the worker time a Job's extensions can add ----------------------------------------

/// A busy worker as `kc-burst` treats it, one watcher pass every 15 s: while its Job lasts (its
/// deadline in `left_min`, then the pod's grace), [`plan_burst`] extends it once within
/// [`EXTEND_WITHIN`] of its expiry, and `kc-burst extend` moves the expiry to now plus
/// [`EXTEND_BY`]. Returns the worker time the extensions added ([`extension_added_secs`], what
/// `carry_out` charges) and whether the worker expired under the Job.
fn simulate_extensions(expires_min: u64, left_min: u64) -> (u64, bool) {
    let end = left_min * 60 + CHECKPOINT_GRACE_SECS;
    let mut expiry = expires_min * 60;
    let mut added = 0;
    let mut t = 0;
    let reserved = extension_secs(
        Some(Duration::from_secs(expiry)),
        Duration::from_secs(left_min * 60),
    );
    while t < end {
        // While the Job runs, what was charged and what is still reserved never pass what was
        // reserved at the start: a run's reserve never grows. (In the pod's grace after the
        // deadline a pass cannot tell how much grace is left, so it counts it whole; the total
        // charged is still checked against the start below.)
        let now_reserved = extension_secs(
            Some(Duration::from_secs(expiry.saturating_sub(t))),
            Duration::from_secs((left_min * 60).saturating_sub(t)),
        );
        assert!(
            t >= left_min * 60 || added + now_reserved <= reserved,
            "expires {expires_min} min, left {left_min} min, at {t} s: {added} + {now_reserved} > {reserved}"
        );
        if expiry <= t {
            return (added, true);
        }
        let w = PoolWorker {
            job_left: Some(Duration::from_secs((left_min * 60).saturating_sub(t))),
            ..worker("sim", true, 0, None)
        };
        let w = PoolWorker {
            expires_in: Some(Duration::from_secs(expiry - t)),
            ..w
        };
        if !plan_burst(std::slice::from_ref(&w), 0, 1, 2, IDLE)
            .extend
            .is_empty()
        {
            added += extension_added_secs(w.expires_in);
            expiry = t + EXTEND_BY.as_secs();
        }
        t += 15;
    }
    (added, false)
}

/// What extensions can add to a worker is reserved in full: for every expiry and deadline the
/// simulated passes never charge more than [`extension_secs`] and never let the worker expire
/// under its Job.
#[test]
fn the_reserve_covers_every_extension_kc_burst_makes_and_the_worker_outlives_its_job() {
    for (expires, left) in [
        (225, 705),
        (240, 705),
        (20, 400),
        (165, 645),
        (60, 30),
        (30, 28),
        (90, 58),
        (200, 30),
        (31, 0),
        (5, 0),
        (720, 1),
        // DJ68: the longest deadline a day long worker allows, 1275 + 30 + 120.
        (225, 1425),
    ] {
        let (added, expired) = simulate_extensions(expires, left);
        let reserved = extension_secs(
            Some(Duration::from_secs(expires * 60)),
            Duration::from_secs(left * 60),
        );
        assert!(!expired, "expires {expires} min, left {left} min");
        assert!(
            added <= reserved,
            "expires {expires} min, left {left} min: added {added} s, reserved {reserved} s"
        );
    }
    // A 705 minute Job on a worker 225 minutes from its expiry: its end (705 + 2 minutes of
    // grace) plus the last hour plus 5 minutes of margin, less 225 minutes.
    assert_eq!(
        extension_secs(
            Some(Duration::from_secs(225 * 60)),
            Duration::from_secs(705 * 60)
        ),
        547 * 60
    );
    // A worker that already outlives its Job by the lead reserves nothing.
    assert_eq!(
        extension_secs(Some(Duration::from_secs(720 * 60)), Duration::from_secs(60)),
        0
    );
    // An extension at 20 minutes left adds 40.
    assert_eq!(
        extension_added_secs(Some(Duration::from_secs(20 * 60))),
        40 * 60
    );
}

// ---- DJ40: a Job whose worker is gone ends now, with the reason ------------------------------

fn pod_of_job(job: &str, node: Option<&str>, phase: &str) -> Pod {
    let mut p = pod_on(node, phase);
    p.metadata.labels = Some(
        [("batch.kubernetes.io/job-name".to_string(), job.to_string())]
            .into_iter()
            .collect(),
    );
    p
}

#[test]
fn a_released_job_pinned_to_a_worker_that_is_gone_is_lost() {
    let jobs = vec![
        // B343's continuation today: its worker stopped, its new pod Pending on no node.
        pinned_job("lost", Some("kcb-xbfnmc-1"), false, false),
        pinned_job("alive", Some("kcb-udyelf-1"), false, false),
        pinned_job("queued", Some("kcb-gone-1"), true, false),
        pinned_job("done", Some("kcb-gone-1"), false, true),
    ];
    let pods = vec![pod_of_job("lost", None, "Pending")];
    let nodes: HashSet<String> = ["kcb-udyelf-1".to_string()].into_iter().collect();
    assert_eq!(
        lost_worker_jobs(&jobs, &pods, &nodes),
        [("lost".to_string(), "kcb-xbfnmc-1".to_string())]
    );
    // A pod still running there (the node object lags its droplet) is not lost yet.
    let running = vec![pod_of_job("lost", Some("kcb-xbfnmc-1"), "Running")];
    assert!(lost_worker_jobs(&jobs, &running, &nodes).is_empty());
    // Once marked, it is not ended twice.
    let mut marked = pinned_job("lost", Some("kcb-xbfnmc-1"), false, false);
    marked.0.metadata.annotations = Some(
        [(ANN_LOST_WORKER.to_string(), "kcb-xbfnmc-1".to_string())]
            .into_iter()
            .collect(),
    );
    assert!(lost_worker_jobs(&[marked], &pods, &nodes).is_empty());
    assert!(lost_worker_failure("kcb-xbfnmc-1").starts_with("its worker kcb-xbfnmc-1 is gone"));
}

// ---- DJ40: the idle watchdog's setting reaches the entrypoint --------------------------------

#[test]
fn the_idle_watchdog_is_45_minutes_unless_configured_and_reaches_the_pod() {
    assert_eq!(CloudSettings::default().agent_idle_minutes, 45);
    let t: CloudToml = toml::from_str("agent_idle_minutes = 0").unwrap();
    assert_eq!(
        CloudSettings::from_toml(Some(t), "/h").agent_idle_minutes,
        0
    );
    let v = trovato_job(true);
    let agent = v["spec"]["template"]["spec"]["containers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "agent")
        .unwrap()
        .clone();
    assert_eq!(env_of(&agent)["IDLE_WATCHDOG_SECONDS"], "2700");
}

// ---- DJ40: the wiring of the paid extensions and the kept log --------------------------------

#[derive(Default)]
struct Extends(Mutex<Vec<String>>);

impl Burst for Extends {
    fn up(&self, _: &str, _: u64) -> BurstFuture<'_, String> {
        self.0.lock().unwrap().push("up".into());
        Box::pin(async { Err("no".into()) })
    }
    fn down(&self, _: &str) -> BurstFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn extend(&self, run: &str, _: Duration) -> BurstFuture<'_, ()> {
        self.0.lock().unwrap().push(run.to_string());
        Box::pin(async { Ok(()) })
    }
    fn status(&self) -> BurstFuture<'_, Vec<BurstWorker>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test]
async fn a_running_pods_whole_log_is_kept_in_its_run_record_and_never_overwritten_with_less() {
    let (jobs, _, base) = steer_rig(|_, _| status(500));
    let dir = base.join("root/runs/DJ33");
    let mut log = String::new();
    for i in 0..300 {
        log.push_str(&format!("line {i}\n"));
    }
    jobs.keep_full_log("job-a", "job-a-x1y2z", &log).await;
    let path = dir.join("agent-job-a-x1y2z.log");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), log);
    // Rotated by the kubelet: the API now serves less. The longer copy is set aside.
    jobs.keep_full_log("job-a", "job-a-x1y2z", "line 300\n")
        .await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "line 300\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("agent-job-a-x1y2z.log.1")).unwrap(),
        log
    );
    // Read back for a report, from what this bridge wrote and, after a restart, from the
    // record directory.
    let kept = jobs.kept_full_log("job-a", &[]).await.expect("kept");
    assert_eq!(kept, (path.clone(), "line 300\n".to_string()));
    jobs.full_logs.lock().unwrap().clear();
    assert_eq!(jobs.kept_full_log("job-a", &[]).await, Some(kept));
    // A Job no run record owns keeps nothing, and the records are searched for it once.
    jobs.keep_full_log("job-b", "job-b-aaaaa", "x\n").await;
    assert!(!dir.join("agent-job-b-aaaaa.log").exists());
    assert!(jobs.unowned_logs.lock().unwrap().contains("job-b-aaaaa"));
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn a_kept_log_is_set_aside_not_overwritten_when_a_restarted_bridge_reads_less() {
    // Kept before the restart; the kubelet has since rotated the log, so the API serves less,
    // and this bridge remembers nothing about the copy.
    let (jobs, _, base) = steer_rig(|_, _| status(500));
    let dir = base.join("root/runs/DJ33");
    let path = dir.join("agent-job-a-x1y2z.log");
    crate::write_atomic(&path, b"line 1\nline 2\nline 3\n").unwrap();
    jobs.keep_full_log("job-a", "job-a-x1y2z", "line 9\n").await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "line 9\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("agent-job-a-x1y2z.log.1")).unwrap(),
        "line 1\nline 2\nline 3\n"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_worker_a_job_is_resumed_onto_is_not_stopped_in_the_same_pass() {
    // Two long idle workers, one run: the plan wants one gone, and the longest idle is the one
    // the run was just placed on.
    let a = worker("aaaaaa", false, 30, Some(200));
    let b = worker("bbbbbb", false, 20, Some(200));
    let resume = vec![("job".to_string(), a.name.clone())];
    assert_eq!(
        plan_pass(
            &[a.clone(), b.clone()],
            &[],
            0,
            1,
            2,
            Duration::from_secs(600)
        )
        .down,
        ["aaaaaa"],
        "without it, the resumed worker goes"
    );
    let workers = with_resumed_not_idle(vec![a, b], &resume);
    assert_eq!(
        plan_pass(&workers, &[], 0, 1, 2, Duration::from_secs(600)).down,
        ["bbbbbb"]
    );
}

/// A worker near its expiry that a Job is resumed onto is not extended in that pass: the resume
/// admitted its worst case, counted from the expiry it has now, and the next pass extends it,
/// busy, like any other.
#[test]
fn a_near_expiry_worker_a_job_is_resumed_onto_is_not_extended_in_that_pass() {
    let w = worker("cccccc", false, 30, Some(20));
    let resume = vec![("job".to_string(), w.name.clone())];
    let plan = plan_pass(
        &with_resumed_not_idle(vec![w], &resume),
        &[],
        0,
        1,
        2,
        Duration::from_secs(600),
    );
    assert!(plan.extend.is_empty() && plan.down.is_empty(), "{plan:?}");
}

// ---- DJ41: the cap gates starts only; a started run is extended to its deadline -------------

/// The settings these tests use: an hour costs 0.25 EUR, a fresh worker lives 240 minutes (1 EUR
/// up front), and the day's cap is `cap`. A 12 hour worker and its 555 minute cap, so the
/// longest cloud deadline is 705 minutes, as the numbers below were worked out (named since
/// DJ68 raised the defaults to a day; `a_day_long_worker_admits_as_many_concurrent_runs_under_
/// the_cost_cap` covers those).
fn cap_settings(ledger: &Path, cap: f64) -> CloudSettings {
    CloudSettings {
        ledger: ledger.to_path_buf(),
        daily_cost_cap_eur: cap,
        hourly_cost_eur: 0.25,
        burst_ttl_minutes: 240,
        worker_life_minutes: 720,
        max_timeout_minutes: 555,
        ..CloudSettings::default()
    }
}

/// A released Job pinned to `worker`, started `ran_min` minutes before `now_ms`, with a
/// `deadline_min` minute `activeDeadlineSeconds`.
fn running_job(
    name: &str,
    worker: &str,
    deadline_min: i64,
    ran_min: u64,
    now_ms: u64,
) -> (Job, JobView) {
    let (job, _) = pinned_job(name, Some(worker), false, false);
    let mut j = serde_json::to_value(&job).unwrap();
    j["spec"]["activeDeadlineSeconds"] = json!(deadline_min * 60);
    let start = chrono::DateTime::from_timestamp_millis((now_ms - ran_min * 60_000) as i64)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    j["status"] = json!({ "startTime": start });
    let job: Job = serde_json::from_value(j).unwrap();
    let v = JobView::of(&job);
    (job, v)
}

/// [`worker`] busy with a Job that has `left_min` minutes to its deadline.
fn held_worker(name: &str, expires_min: u64, left_min: u64) -> PoolWorker {
    PoolWorker {
        job_left: Some(Duration::from_secs(left_min * 60)),
        ..worker(name, true, 0, Some(expires_min))
    }
}

/// B292, B349 and B350: each ran on a worker that lived 240 minutes, to be extended an hour at
/// a time; the day's cap was reached by then, every extension was refused, and kc-burst reaped
/// the worker mid run. A worker a Job holds is now always extended, and the time it adds is
/// recorded as spent even past the cap.
#[tokio::test]
async fn a_worker_running_a_job_at_a_cap_already_reached_is_extended_and_the_spend_recorded() {
    let (jobs, _, base) = steer_rig(|_, _| status(500));
    let ledger = base.join("ledger.json");
    let burst = Arc::new(Extends::default());
    let rt = CloudRuntime::new(cap_settings(&ledger, 1.0), burst.clone());
    rt.charge(1.0).unwrap();
    let held = held_worker("xhhpkd", 20, 400);
    let plan = plan_pass(std::slice::from_ref(&held), &[], 0, 1, 2, IDLE);
    assert_eq!(plan.extend, ["xhhpkd"]);
    let mut reserve = Reserve::of(std::slice::from_ref(&held));
    // 402 minutes to its end, plus the last extension's hour and the margin, less the 20 it has.
    assert_eq!(reserve.secs(), 447 * 60);
    for _ in 0..3 {
        jobs.carry_out(
            &rt,
            &plan,
            (std::slice::from_ref(&held), tokio::time::Instant::now()),
            &mut reserve,
            0,
        )
        .await;
    }
    assert_eq!(*burst.0.lock().unwrap(), ["xhhpkd", "xhhpkd", "xhhpkd"]);
    // Each extension at 20 minutes left adds 40 minutes: 3 x 40 min at 0.25 EUR an hour.
    let spent = Ledger::load(&ledger).committed_eur;
    assert!((spent - 1.5).abs() < 1e-9, "past the cap: {spent}");
    // A worker no Job holds is never extended.
    let idle = worker("idle", false, 0, Some(20));
    assert!(plan_pass(&[idle], &[], 0, 1, 2, IDLE).extend.is_empty());
    let _ = std::fs::remove_dir_all(&base);
}

/// [`running_job`], finished: Kubernetes marked it `Complete`.
fn ended_job(job: (Job, JobView)) -> (Job, JobView) {
    let mut j = serde_json::to_value(&job.0).unwrap();
    j["status"]["conditions"] = json!([{ "type": "Complete", "status": "True" }]);
    let job: Job = serde_json::from_value(j).unwrap();
    let v = JobView::of(&job);
    (job, v)
}

/// The reserve is what the Jobs running now can still cost, computed from them each pass: a Job
/// that ends early frees its own at once, so a queued run is admitted the same day. Before, the
/// hours paid at its resume stayed charged to the day and kept the next run queued.
#[test]
fn a_run_that_ends_early_frees_its_reserve_so_a_queued_run_is_admitted_the_same_day() {
    let base = std::env::temp_dir().join(format!("jesse-cloud-reserve-{}", random_hex()));
    let ledger = base.join("ledger.json");
    let rt = CloudRuntime::new(cap_settings(&ledger, 4.0), Arc::new(Extends::default()));
    let now = 1_800_000_000_000;
    // A 705 minute Job resumed 60 minutes ago onto a worker that now expires in 165 minutes.
    let a_job = running_job("a", "kcb-aaaaaa-1", 705, 60, now);
    let held_by = |jobs: &[(Job, JobView)], at: u64| PoolWorker {
        job_left: job_time_left(jobs, &[], at).get("kcb-aaaaaa-1").copied(),
        ..worker("aaaaaa", true, 0, Some(165))
    };
    let a = held_by(std::slice::from_ref(&a_job), now);
    assert_eq!(a.job_left, Some(Duration::from_secs(645 * 60)));
    // A second worker, idle, expiring in 225 minutes, and a queued 705 minute Job for it.
    let b = worker("bbbbbb", false, 30, Some(225));
    let need = extension_secs(b.expires_in, Duration::from_secs(705 * 60));
    assert_eq!(need, 547 * 60);
    rt.charge(1.0).unwrap();
    // A's reserve is 547 minutes too (2.28 EUR): 1 + 2.28 + 2.28 does not fit 4.
    let reserve = Reserve::of(&[a, b.clone()]);
    assert_eq!(reserve.secs(), 547 * 60);
    assert!(!rt.admit(0.0, &reserve, need).unwrap());
    // An hour later A has ended, early, and is still listed, finished: the next pass admits B's
    // Job.
    let later = now + 3_600_000;
    let a = held_by(&[ended_job(a_job)], later);
    assert_eq!(a.job_left, None);
    let reserve = Reserve::of(&[PoolWorker { busy: false, ..a }, b]);
    assert_eq!(reserve.secs(), 0);
    assert!(rt.admit(0.0, &reserve, need).unwrap());
    let _ = std::fs::remove_dir_all(&base);
}

/// A new run is admitted only when its whole worst case (a fresh worker's TTL and its own
/// extensions to its deadline) fits beside the day's spend and the reserve of the runs already
/// going; refused, it stays queued, and the reason names both amounts.
#[tokio::test]
async fn a_new_run_that_does_not_fit_beside_spend_and_reserve_stays_queued_and_says_why() {
    let (jobs, _, base) = steer_rig(|_, _| status(500));
    let ledger = base.join("ledger.json");
    let burst = Arc::new(Extends::default());
    let rt = CloudRuntime::new(cap_settings(&ledger, 6.0), burst.clone());
    rt.charge(1.5).unwrap();
    // One Job running, with 457 minutes of extension still possible (1.90 EUR).
    let held = held_worker("aaaaaa", 210, 600);
    let mut reserve = Reserve::of(std::slice::from_ref(&held));
    assert_eq!(reserve.secs(), 457 * 60);
    // A fresh worker: 1 EUR up front, then 547 minutes (2.28 EUR) for a 705 minute Job on what
    // is left of its TTL once booted. Without the reserve it would fit (1.5 + 1 + 2.28 = 4.78);
    // with it, it does not (6.68).
    let up_secs = rt.fresh_worker_secs();
    assert_eq!(up_secs, 547 * 60);
    let plan = BurstPlan {
        up: 1,
        ..BurstPlan::default()
    };
    let why = jobs
        .carry_out(
            &rt,
            &plan,
            (std::slice::from_ref(&held), tokio::time::Instant::now()),
            &mut reserve,
            up_secs,
        )
        .await;
    assert!(burst.0.lock().unwrap().is_empty(), "no worker started");
    assert!((Ledger::load(&ledger).committed_eur - 1.5).abs() < 1e-9);
    let why = why.expect("queued with a reason");
    assert!(why.contains("1.50 EUR committed today"), "{why}");
    assert!(why.contains("1.90 EUR reserved"), "{why}");
    assert!(why.contains("6.00 EUR"), "{why}");
    // The drain's own check agrees.
    assert!(!rt.can_add_worker(&reserve));
    assert!(rt.can_add_worker(&Reserve::default()));
    let _ = std::fs::remove_dir_all(&base);
}

/// The cap still bounds the day: runs are admitted on fresh workers until one does not fit, then
/// every admitted run lasts to its deadline, every extension kc-burst makes charged with no
/// check. The day's spend never passes the cap.
#[test]
fn admission_keeps_the_days_whole_worst_case_within_the_cap() {
    let base = std::env::temp_dir().join(format!("jesse-cloud-bound-{}", random_hex()));
    let ledger = base.join("ledger.json");
    let rt = CloudRuntime::new(cap_settings(&ledger, 10.0), Arc::new(Extends::default()));
    let mut reserve = Reserve::default();
    let mut admitted = 0;
    // Each run, as `carry_out` admits it: 1 EUR up front, then 547 minutes (2.28 EUR).
    let up_secs = rt.fresh_worker_secs();
    while rt.admit(rt.settings.up_cost(), &reserve, up_secs).unwrap() {
        reserve.admit(up_secs);
        admitted += 1;
        assert!(admitted < 10);
    }
    assert_eq!(admitted, 3, "3 x 3.28 fits 10; a fourth does not");
    // A resume onto an idle worker is held to the same check: 0.16 EUR, 38 minutes, are left.
    assert!(!rt.admit(0.0, &reserve, 3600).unwrap());
    assert!(rt.admit(0.0, &reserve, 30 * 60).unwrap());
    // The resumed run spends its whole reserve too.
    rt.charge(secs_eur(30 * 60, rt.settings.hourly_cost_eur))
        .unwrap();
    // Every admitted run lasts its whole 705 minute deadline on its worker, booted with 225
    // minutes left, and each extension kc-burst makes is charged, unchecked.
    let (added, expired) = simulate_extensions(225, 705);
    assert!(!expired);
    for _ in 0..admitted {
        rt.charge(secs_eur(added, rt.settings.hourly_cost_eur))
            .unwrap();
    }
    let spent = Ledger::load(&ledger).committed_eur;
    assert!(spent <= 10.0 + 1e-9, "{spent}");
    let _ = std::fs::remove_dir_all(&base);
}

/// Where each worker's Job stands: a Job not started yet has its whole deadline, one never
/// pinned is found by its pod, a worker with two keeps the longer, and a finished Job holds
/// nothing.
#[test]
fn job_time_left_finds_each_workers_job_and_its_time() {
    let now = 1_800_000_000_000;
    let (mut unstarted, _) = pinned_job("u", Some("kcb-u-1"), false, false);
    unstarted.spec.as_mut().unwrap().active_deadline_seconds = Some(600);
    let unstarted = (unstarted.clone(), JobView::of(&unstarted));
    let (mut unpinned, _) = pinned_job("p", None, false, false);
    unpinned.spec.as_mut().unwrap().active_deadline_seconds = Some(1200);
    let unpinned = (unpinned.clone(), JobView::of(&unpinned));
    let jobs = vec![
        unstarted,
        unpinned,
        running_job("x", "kcb-two-1", 100, 50, now),
        running_job("y", "kcb-two-1", 300, 50, now),
        ended_job(running_job("z", "kcb-done-1", 300, 10, now)),
    ];
    let pods = vec![pod_of_job("p", Some("kcb-p-1"), "Running")];
    let left = job_time_left(&jobs, &pods, now);
    assert_eq!(left["kcb-u-1"], Duration::from_secs(600));
    assert_eq!(left["kcb-p-1"], Duration::from_secs(1200));
    assert_eq!(left["kcb-two-1"], Duration::from_secs(250 * 60));
    assert!(!left.contains_key("kcb-done-1"));
}

/// A ledger 0.234.0 wrote, with the `prepaid` map, loads: the map is ignored.
#[test]
fn a_ledger_file_with_a_prepaid_key_loads() {
    let dir = std::env::temp_dir().join(format!("jesse-cloud-ledger-{}", random_hex()));
    let path = dir.join("ledger.json");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        &path,
        r#"{"day":"2026-11-30","committed_eur":12.5,"prepaid":{"xhhpkd":8,"qcsrvz":3}}"#,
    )
    .unwrap();
    let l = Ledger::load(&path);
    assert_eq!(l.day, "2026-11-30");
    assert!((l.committed_eur - 12.5).abs() < 1e-9);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An `up` admitted at a tight cap is not undone by its sibling's extensions or its own boot:
/// once booted, its Job's resume still fits, because a running Job's reserve only shrinks as
/// it is charged and the `up` was held to the booted worker's expiry.
#[test]
fn a_worker_admitted_at_a_tight_cap_still_takes_its_job_once_booted() {
    let base = std::env::temp_dir().join(format!("jesse-cloud-tight-{}", random_hex()));
    let ledger = base.join("ledger.json");
    let hourly = 0.25;
    // A sibling running, 40 minutes from its expiry, 300 minutes left; the cap leaves room for
    // exactly one more run.
    let sibling = held_worker("ssssss", 40, 300);
    let fresh = extension_secs(
        Some(Duration::from_secs(225 * 60)),
        Duration::from_secs(705 * 60),
    );
    let cap =
        2.0 + secs_eur(
            extension_secs(sibling.expires_in, sibling.job_left.unwrap()),
            hourly,
        ) + 1.0
            + secs_eur(fresh, hourly);
    let rt = CloudRuntime::new(cap_settings(&ledger, cap), Arc::new(Extends::default()));
    rt.charge(2.0).unwrap();
    assert_eq!(rt.fresh_worker_secs(), fresh);
    let reserve = Reserve::of(std::slice::from_ref(&sibling));
    assert!(rt.admit(rt.settings.up_cost(), &reserve, fresh).unwrap());
    // Ten minutes later the sibling, at 30 minutes left, is extended: 30 minutes charged.
    rt.charge(secs_eur(30 * 60, hourly)).unwrap();
    let sibling = PoolWorker {
        expires_in: Some(EXTEND_BY),
        job_left: Some(Duration::from_secs(290 * 60)),
        ..sibling
    };
    // The new worker joins with 225 minutes left; its Job's resume fits.
    let booted = worker("nnnnnn", false, 0, Some(225));
    let need = extension_secs(booted.expires_in, Duration::from_secs(705 * 60));
    assert!(rt
        .admit(0.0, &Reserve::of(&[sibling, booted]), need)
        .unwrap());
    let _ = std::fs::remove_dir_all(&base);
}

/// A worker busy only with a pod that outlived its Job (a node gone bad can keep it `Running`
/// for ever) is no Job's worker: it is never extended, so it cannot spend, hour after hour, what
/// the cap holds for the runs admitted. A Job's worker beside it still is.
#[test]
fn a_worker_busy_only_with_a_pod_that_outlived_its_job_is_never_extended() {
    let stray = worker("stray", true, 0, Some(20));
    let held = held_worker("held", 20, 300);
    let plan = plan_pass(&[stray.clone(), held], &[], 0, 1, 2, IDLE);
    assert_eq!(plan.extend, ["held"]);
    assert!(plan.down.is_empty(), "a busy worker is not stopped either");
    assert_eq!(Reserve::of(&[stray]).secs(), 0);
}

/// A worker run's expiry and age as a fake `kc-burst status` reports them, from now.
struct PoolBurst {
    /// (node name, kc-burst run, seconds to expiry, age in seconds)
    workers: Vec<(&'static str, &'static str, u64, u64)>,
    /// How long `status` takes, on tokio's clock.
    delay: Duration,
    extended: Mutex<Vec<String>>,
}

impl Burst for PoolBurst {
    fn up(&self, _: &str, _: u64) -> BurstFuture<'_, String> {
        Box::pin(async { Err("no".into()) })
    }
    fn down(&self, _: &str) -> BurstFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn extend(&self, run: &str, _: Duration) -> BurstFuture<'_, ()> {
        self.extended.lock().unwrap().push(run.to_string());
        Box::pin(async { Ok(()) })
    }
    fn status(&self) -> BurstFuture<'_, Vec<BurstWorker>> {
        Box::pin(async move {
            tokio::time::sleep(self.delay).await;
            let now = crate::system_time_to_ms(std::time::SystemTime::now()) / 1000;
            Ok(self
                .workers
                .iter()
                .map(|(name, run, left, age)| BurstWorker {
                    name: name.to_string(),
                    run: run.to_string(),
                    expires: Some(now + left),
                    age_seconds: Some(*age),
                    cost_so_far_eur: 0.0,
                })
                .collect())
        })
    }
}

/// A list of the kind `kind`, as the API serves it.
fn kube_list(kind: &str, items: Vec<Value>) -> String {
    json!({ "apiVersion": "v1", "kind": kind, "metadata": {}, "items": items }).to_string()
}

/// A ready dev job worker node.
fn pool_node(name: &str, run: &str) -> Value {
    json!({
        "metadata": { "name": name, "labels": { POOL_LABEL: POOL_VALUE, RUN_LABEL: run } },
        "status": { "conditions": [{ "type": "Ready", "status": "True" }] },
    })
}

fn now_ms() -> u64 {
    crate::system_time_to_ms(std::time::SystemTime::now())
}

/// A queued 705 minute Job, `b`, made a minute ago.
fn queued_b() -> Value {
    let (job, _) = pinned_job("b", None, true, false);
    let mut j = serde_json::to_value(&job).unwrap();
    j["spec"]["activeDeadlineSeconds"] = json!(705 * 60);
    j
}

/// Phase 0: Job `a` running on worker `aaaaaa`, `b` queued. Phase 1: `a` has ended, early.
static EARLY_END_PHASE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn early_end_kube(method: &str, path: &str) -> (u16, String) {
    let phase = EARLY_END_PHASE.load(Ordering::SeqCst);
    let a = running_job("a", "kcb-aaaaaa-1", 705, 60, now_ms());
    match (method, path) {
        ("GET", "/api/v1/nodes") => (
            200,
            kube_list(
                "NodeList",
                vec![
                    pool_node("kcb-aaaaaa-1", "aaaaaa"),
                    pool_node("kcb-bbbbbb-1", "bbbbbb"),
                ],
            ),
        ),
        ("GET", "/api/v1/namespaces/jesse-dev/pods") => {
            let pods = if phase == 0 {
                vec![
                    serde_json::to_value(pod_of_job("a", Some("kcb-aaaaaa-1"), "Running")).unwrap(),
                ]
            } else {
                Vec::new()
            };
            (200, kube_list("PodList", pods))
        }
        ("GET", "/apis/batch/v1/namespaces/jesse-dev/jobs") => {
            let a = if phase == 0 { a } else { ended_job(a) };
            (
                200,
                kube_list(
                    "JobList",
                    vec![serde_json::to_value(&a.0).unwrap(), queued_b()],
                ),
            )
        }
        ("PATCH", "/apis/batch/v1/namespaces/jesse-dev/jobs/b") => (200, queued_b().to_string()),
        _ => status(404),
    }
}

/// The watcher itself: while Job `a` runs, its reserve keeps queued Job `b` off the idle worker
/// at the cap, and `b` says why; the pass after `a` ends early, the same day, `b` is resumed.
#[tokio::test]
async fn the_watcher_resumes_a_queued_job_the_pass_after_a_running_one_ends_early() {
    let (jobs, seen, base) = steer_rig(early_end_kube);
    let ledger = base.join("ledger.json");
    let burst = Arc::new(PoolBurst {
        // `a`'s worker, old, expires in 165 minutes; `b`'s, 10 minutes old, in 225.
        workers: vec![
            ("kcb-aaaaaa-1", "aaaaaa", 165 * 60, 300 * 60),
            ("kcb-bbbbbb-1", "bbbbbb", 225 * 60, 10 * 60),
        ],
        delay: Duration::ZERO,
        extended: Mutex::new(Vec::new()),
    });
    let rt = CloudRuntime::new(cap_settings(&ledger, 4.0), burst.clone());
    rt.charge(1.0).unwrap();
    let resumed = |seen: &Seen| {
        seen.lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("PATCH /apis/batch/v1/namespaces/jesse-dev/jobs/b"))
    };
    jobs.cloud_pass(&rt).await;
    assert!(!resumed(&seen), "{:?}", seen.lock().unwrap());
    let why = rt.queued_reason();
    assert!(why.contains("1.00 EUR committed today"), "{why}");
    assert!(why.contains("2.28 EUR reserved"), "{why}");
    EARLY_END_PHASE.store(1, Ordering::SeqCst);
    jobs.cloud_pass(&rt).await;
    assert!(resumed(&seen), "{:?}", seen.lock().unwrap());
    let _ = std::fs::remove_dir_all(&base);
}

fn slow_status_kube(method: &str, path: &str) -> (u16, String) {
    let a = running_job("a", "kcb-aaaaaa-1", 705, 10, now_ms());
    match (method, path) {
        ("GET", "/api/v1/nodes") => (
            200,
            kube_list("NodeList", vec![pool_node("kcb-aaaaaa-1", "aaaaaa")]),
        ),
        ("GET", "/api/v1/namespaces/jesse-dev/pods") => (
            200,
            kube_list(
                "PodList",
                vec![
                    serde_json::to_value(pod_of_job("a", Some("kcb-aaaaaa-1"), "Running")).unwrap(),
                ],
            ),
        ),
        ("GET", "/apis/batch/v1/namespaces/jesse-dev/jobs") => (
            200,
            kube_list("JobList", vec![serde_json::to_value(&a.0).unwrap()]),
        ),
        _ => status(404),
    }
}

/// An extension is charged the time it adds, from the expiry the pass worked out after asking
/// kc-burst: a slow `kc-burst status` is not counted against the worker's time left as well.
#[tokio::test(start_paused = true)]
async fn the_watcher_charges_an_extension_the_time_it_adds_however_slow_kc_burst_answers() {
    let (jobs, _, base) = steer_rig(slow_status_kube);
    let ledger = base.join("ledger.json");
    let burst = Arc::new(PoolBurst {
        workers: vec![("kcb-aaaaaa-1", "aaaaaa", 20 * 60, 10 * 60)],
        delay: Duration::from_secs(90),
        extended: Mutex::new(Vec::new()),
    });
    let rt = CloudRuntime::new(cap_settings(&ledger, 10.0), burst.clone());
    jobs.cloud_pass(&rt).await;
    assert_eq!(*burst.extended.lock().unwrap(), ["aaaaaa"]);
    // 20 minutes left, so 40 added (a second either way for the clock between the two reads).
    let added = Ledger::load(&ledger).committed_eur / 0.25 * 3600.0;
    assert!((added - 2400.0).abs() <= 2.0, "{added} s charged");
    let _ = std::fs::remove_dir_all(&base);
}

/// A short queued run is priced at its own deadline, not the longest a cloud run can have: a
/// 90 minute Job needs no extension on a fresh worker, so a start fits a cap a 705 minute Job's
/// does not.
#[test]
fn an_up_for_a_short_queued_run_is_priced_at_its_own_deadline() {
    let base = std::env::temp_dir().join(format!("jesse-cloud-short-{}", random_hex()));
    let ledger = base.join("ledger.json");
    let rt = CloudRuntime::new(cap_settings(&ledger, 2.0), Arc::new(Extends::default()));
    rt.charge(1.0).unwrap();
    let short = JobView {
        active_deadline_secs: Some(90 * 60),
        ..view("short", 1, true, None)
    };
    let long = JobView {
        active_deadline_secs: Some(705 * 60),
        ..view("long", 2, true, None)
    };
    assert_eq!(rt.queued_worker_secs(std::slice::from_ref(&short)), 0);
    assert_eq!(
        rt.queued_worker_secs(&[short.clone(), long.clone()]),
        547 * 60
    );
    assert_eq!(rt.queued_worker_secs(&[]), 0);
    let up = rt.settings.up_cost();
    let none = Reserve::default();
    assert!(rt
        .admit(
            up,
            &none,
            rt.queued_worker_secs(std::slice::from_ref(&short))
        )
        .unwrap());
    assert!(!rt
        .admit(
            up,
            &none,
            rt.queued_worker_secs(std::slice::from_ref(&long))
        )
        .unwrap());
    let _ = std::fs::remove_dir_all(&base);
}

/// An extension whose cost the ledger file could not take is still spent: every admission
/// counts it, and the next charge that can be written records it.
#[test]
fn an_extension_the_ledger_could_not_record_is_counted_and_recorded_with_the_next() {
    let base = std::env::temp_dir().join(format!("jesse-cloud-unrecorded-{}", random_hex()));
    std::fs::create_dir_all(&base).unwrap();
    // The ledger's directory is a file: no write can succeed.
    let blocker = base.join("ledger");
    std::fs::write(&blocker, b"").unwrap();
    let ledger = blocker.join("ledger.json");
    let rt = CloudRuntime::new(cap_settings(&ledger, 2.0), Arc::new(Extends::default()));
    assert!(rt.charge(1.5).is_err());
    assert!((rt.committed_today() - 1.5).abs() < 1e-9);
    // Admission sees it: 1.5 spent leaves no room for a 1 EUR start.
    let none = Reserve::default();
    assert!(!rt.admit(0.0, &none, 3 * 3600).unwrap_or(false));
    // Writable again: the next charge records both.
    std::fs::remove_file(&blocker).unwrap();
    rt.charge(0.25).unwrap();
    assert!((Ledger::load(&ledger).committed_eur - 1.75).abs() < 1e-9);
    assert!((rt.committed_today() - 1.75).abs() < 1e-9);
    let _ = std::fs::remove_dir_all(&base);
}

// ---- the cloud account's usage limit (DJ42) -------------------------------------------------

/// Epoch milliseconds of a UTC wall clock time.
fn utc_ms(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> u64 {
    use chrono::TimeZone;
    chrono::Utc
        .with_ymd_and_hms(y, mo, d, h, mi, 0)
        .unwrap()
        .timestamp_millis() as u64
}

/// The two refusals seen on 2026-11-27 and 2026-11-30.
const SPEND_LIMIT: &str = "You've hit your individual spend limit · ask your admin to raise it at \
     claude.ai/admin-settings/usage · your weekly limit resets Dec 3, 9am (UTC)";
const SESSION_LIMIT: &str = "You've hit your session limit · your session limit resets 8pm (UTC)";

/// A cloud run's pod log whose agent exited 1 with `message` as its last word.
fn refused_log(message: &str) -> String {
    format!(
        "==> input\nrepo=o/n agent=claude branch=jesse/x\n==> agent\n{message}\n\
         JESSE-DEV-REPORT\nstatus: failed\nfailure: agent exited 1\nrepo: o/n\nagent: claude\n\
         branch: jesse/x\npull_request: none\nagent_exit: 1\nwall_seconds: 3\n\
         agent_final_message: |\n  {message}\nJESSE-DEV-REPORT-END\n"
    )
}

#[test]
fn the_two_real_limit_messages_parse_to_their_reset_times() {
    let now = utc_ms(2026, 11, 30, 12, 0);
    assert_eq!(
        crate::hostrun::stream::reset_in_text(SPEND_LIMIT, now),
        Some(utc_ms(2026, 12, 3, 9, 0))
    );
    assert_eq!(
        crate::hostrun::stream::reset_in_text(SESSION_LIMIT, now),
        Some(utc_ms(2026, 11, 30, 20, 0))
    );
    // Past today's 8pm, the next one.
    let late = utc_ms(2026, 11, 30, 21, 0);
    assert_eq!(
        crate::hostrun::stream::reset_in_text(SESSION_LIMIT, late),
        Some(utc_ms(2026, 12, 1, 20, 0))
    );
    // No zone: the bridge's own, as the Studio's reading assumes.
    let local = {
        use chrono::TimeZone;
        let today = chrono::Local
            .timestamp_millis_opt(now as i64)
            .unwrap()
            .date_naive();
        let at = |d: chrono::NaiveDate| {
            chrono::Local
                .from_local_datetime(&d.and_hms_opt(18, 0, 0).unwrap())
                .earliest()
                .unwrap()
                .timestamp_millis() as u64
        };
        let t = at(today);
        if t > now {
            t
        } else {
            at(today.succ_opt().unwrap())
        }
    };
    assert_eq!(
        crate::hostrun::stream::reset_in_text("your limit resets 6pm", now),
        Some(local)
    );
    assert_eq!(
        crate::hostrun::stream::reset_in_text("tests failed", now),
        None
    );

    // The same, read from the report a refused pod writes.
    for (msg, at) in [
        (SPEND_LIMIT, utc_ms(2026, 12, 3, 9, 0)),
        (SESSION_LIMIT, utc_ms(2026, 11, 30, 20, 0)),
    ] {
        let report = crate::devjob::parse_report(&refused_log(msg)).unwrap();
        assert_eq!(
            limit_refusal(
                &report,
                Some("BackoffLimitExceeded: Job has reached the specified backoff limit"),
                now
            ),
            Some(crate::hostrun::stream::UsageLimit {
                resets_at_ms: Some(at)
            }),
            "{msg}"
        );
    }
}

/// The tail of run B90ab's pod log, 2026-11-30 23:04 UTC, as the pod wrote it: the agent's own
/// part opens with the entrypoint's `github: hidden from the agent` line, and the report's
/// `agent_final_message` carries that line before the CLI's refusal.
const B90AB_LOG: &str = "=== [23:03:59] agent claude ===
version: 2.1.273 (Claude Code)
steer: messages from /jesse/steer, after each tool call, through /usr/local/bin/jesse-hook steer --harness claude-code
checkpoint: the work tree goes to jesse/b90ab-run-failed-2026-11-30-18-08-on-the-weekl-wip on origin every 600s and on SIGTERM
agent turn limit: 33000s (the agent bound)
github: hidden from the agent
You've hit your individual spend limit \u{b7} ask your admin to raise it at claude.ai/admin-settings/usage \u{b7} your weekly limit resets Dec 3, 9am (UTC)
agent exit: 1
agent time: 3s of 33300s spent

JESSE-DEV-REPORT
status: failed
failure: agent exited 1
repo: jeremyandrews/trovato
agent: claude
agent_version: 2.1.273 (Claude Code)
model: (agent default)
branch: jesse/b90ab-run-failed-2026-11-30-18-08-on-the-weekl
pull_request: none
review: hold
run_id: B90ab
test_command: (none)
test_command_exit: skipped
agent_exit: 1
fix_rounds: 0
early_exit: none
wall_seconds: 18
agent_final_message: |
  github: hidden from the agent
  You've hit your individual spend limit \u{b7} ask your admin to raise it at claude.ai/admin-settings/usage \u{b7} your weekly limit resets Dec 3, 9am (UTC)
JESSE-DEV-REPORT-END
";

/// DJ43, the missed resume: the three cloud runs the spend limit refused overnight on
/// 2026-11-30 (BG4cc, BG4cd, B90ab) were reported failed, not held, because the refusal was
/// the second line of `agent_final_message`, after the entrypoint's own `github:` line.
#[test]
fn a_refusal_after_the_entrypoints_own_lines_is_still_the_limit() {
    let now = utc_ms(2026, 11, 30, 23, 4);
    let report = crate::devjob::parse_report(B90AB_LOG).unwrap();
    assert_eq!(
        report
            .agent_final_message
            .as_deref()
            .map(|m| m.lines().count()),
        Some(2),
        "the report carries the entrypoint's line and the refusal"
    );
    assert_eq!(
        limit_refusal(
            &report,
            Some("BackoffLimitExceeded: Job has reached the specified backoff limit"),
            now
        ),
        Some(crate::hostrun::stream::UsageLimit {
            resets_at_ms: Some(utc_ms(2026, 12, 3, 9, 0))
        })
    );
    // Only the entrypoint's own lines are passed over: an agent's words before the refusal
    // still mean it was quoting, not refused.
    let mut quoted = report.clone();
    quoted.agent_final_message = Some(format!(
        "github: hidden from the agent\nTests failed.\n{SPEND_LIMIT}"
    ));
    assert_eq!(limit_refusal(&quoted, None, now), None);
    // An agent's own heading that only looks like an entrypoint label is the agent's words.
    for heading in [
        "Version: regression test output",
        "GitHub: notes",
        "version: next",
    ] {
        let mut h = report.clone();
        h.agent_final_message = Some(format!("{heading}\n{SPEND_LIMIT}"));
        assert_eq!(limit_refusal(&h, None, now), None, "{heading}");
    }
    // The entrypoint's own version line is passed over like its others.
    let mut v = report.clone();
    v.agent_final_message = Some(format!("version: 2.1.273 (Claude Code)\n{SPEND_LIMIT}"));
    assert!(limit_refusal(&v, None, now).is_some());
}

#[test]
fn only_a_refusal_by_the_accounts_limit_matches() {
    let now = utc_ms(2026, 11, 30, 12, 0);
    let refused = crate::devjob::parse_report(&refused_log(SPEND_LIMIT)).unwrap();
    assert!(limit_refusal(&refused, None, now).is_some());
    // A refusal that names no reset is still one; the hold then waits an hour.
    let bare = crate::devjob::parse_report(&refused_log("You've hit your usage limit")).unwrap();
    assert_eq!(
        limit_refusal(&bare, None, now),
        Some(crate::hostrun::stream::UsageLimit { resets_at_ms: None })
    );
    // An ordinary failure is not.
    let ordinary =
        crate::devjob::parse_report(&refused_log("error: 3 tests failed in bridge/src/x.rs"))
            .unwrap();
    assert_eq!(limit_refusal(&ordinary, None, now), None);
    // Nor a run that hit its own time limit, nor one that opened its pull request, nor one that
    // finished.
    assert_eq!(
        limit_refusal(
            &refused,
            Some("DeadlineExceeded: Job was active longer"),
            now
        ),
        None
    );
    // A further round on a run whose pull request is open is refused like any other.
    let mut opened = refused.clone();
    opened.pull_request = Some("https://github.com/o/n/pull/7".into());
    assert!(limit_refusal(&opened, None, now).is_some());
    // Only Claude's own refusal: another agent's words, and a failure that quotes them, are not.
    let mut codex = refused.clone();
    codex.agent = Some("codex".into());
    assert_eq!(limit_refusal(&codex, None, now), None);
    let quoting = crate::devjob::parse_report(&refused_log(
        "3 tests failed: the test expected hit your rate limit · resets Dec 31, 9am (UTC)",
    ))
    .unwrap();
    assert_eq!(limit_refusal(&quoting, None, now), None);
    let later_line = crate::devjob::parse_report(&refused_log("Tests failed.")).unwrap();
    let mut later_line = later_line;
    later_line.agent_final_message = Some(format!("Tests failed.\n{SPEND_LIMIT}"));
    assert_eq!(limit_refusal(&later_line, None, now), None);
    // The CLI's typographic apostrophe reads the same.
    let mut curly = refused.clone();
    curly.agent_final_message = Some(SPEND_LIMIT.replace('\'', "\u{2019}"));
    assert!(limit_refusal(&curly, None, now).is_some());
    let mut ok = refused.clone();
    ok.status = "ok".into();
    ok.failure = None;
    assert_eq!(limit_refusal(&ok, None, now), None);
    // An agent that never ran (no exit) was not refused by the limit.
    let mut not_run = refused.clone();
    not_run.agent_exit = Some("not run".into());
    not_run.failure = Some("OPENAI_API_KEY is not set".into());
    assert_eq!(limit_refusal(&not_run, None, now), None);
}

#[test]
fn while_the_hold_is_on_only_the_probes_suspended_job_counts_or_is_released() {
    let mut early = view("agent-early-aaaaa", 1, true, None);
    early.run_id = Some("E1".into());
    let mut probe = view("agent-probe-bbbbb", 2, true, None);
    probe.run_id = Some("P1".into());
    let running = view("agent-run-ccccc", 0, false, None);
    let all = vec![early.clone(), probe.clone(), running.clone()];
    // Off: every Job.
    assert_eq!(held_back(all.clone(), None), all);
    // On, no probe out yet: the suspended Job made before the refusal neither starts nor holds
    // a slot.
    let none = std::collections::HashSet::new();
    let kept = held_back(all.clone(), Some(&none));
    assert_eq!(kept, vec![running.clone()]);
    assert!(cloud_slot_free(&kept, 2));
    assert!(crate::devjob::to_resume(&kept, 2).is_empty());
    // On, the probe's Job made: it alone is released.
    let probes = std::collections::HashSet::from([probe.name.clone()]);
    let kept = held_back(all, Some(&probes));
    assert_eq!(kept, vec![probe.clone(), running]);
    assert_eq!(crate::devjob::to_resume(&kept, 2), vec![probe.name]);
}

#[test]
fn an_unnamed_probe_never_adopts_the_job_the_limit_refused() {
    let taken_ms = 1_796_040_000_000;
    let rec = crate::hostrun::RunRecord {
        run_id: "H1".into(),
        cloud: Some(crate::hostrun::CloudPart {
            taken_at: Some(crate::hostrun::rfc(taken_ms)),
            limit_refused: vec!["agent-h1-aaaaa".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    // The refused Job: same link id, made seconds before, already marked reported.
    let mut refused = view("agent-h1-aaaaa", taken_ms - 10_000, false, Some(false));
    refused.run_id = Some("H1".into());
    refused.reported = true;
    assert!(adopted_job(std::slice::from_ref(&refused), &rec).is_none());
    // Not yet marked reported, it is still set aside by name.
    refused.reported = false;
    assert!(adopted_job(std::slice::from_ref(&refused), &rec).is_none());
    // The probe's own Job is adopted.
    let mut own = view("agent-h1-bbbbb", taken_ms + 1_000, true, None);
    own.run_id = Some("H1".into());
    let views = vec![refused, own];
    assert_eq!(adopted_job(&views, &rec).unwrap().name, "agent-h1-bbbbb");
}

// ---- POOLS (DJ55) ------------------------------------------------------------------------------

/// Two pools on the fake API, no worker yet: nothing is listed in either namespace, and a Job
/// and its ConfigMap may be made in either.
fn two_pool_kube(method: &str, path: &str) -> (u16, String) {
    let created = |ns: &str| {
        (
            200,
            json!({ "apiVersion": "batch/v1", "kind": "Job",
                    "metadata": { "name": "made", "namespace": ns, "uid": "u-1" } })
            .to_string(),
        )
    };
    match (method, path) {
        ("GET", "/api/v1/nodes") => (200, kube_list("NodeList", Vec::new())),
        ("GET", p) if p.ends_with("/pods") => (200, kube_list("PodList", Vec::new())),
        ("GET", p) if p.ends_with("/jobs") => (200, kube_list("JobList", Vec::new())),
        ("POST", "/api/v1/namespaces/jesse-dev/configmaps")
        | ("POST", "/api/v1/namespaces/jesse-dev-b/configmaps") => ok_config_map("x"),
        ("POST", "/apis/batch/v1/namespaces/jesse-dev/jobs") => created("jesse-dev"),
        ("POST", "/apis/batch/v1/namespaces/jesse-dev-b/jobs") => created("jesse-dev-b"),
        ("PATCH", p) if p.contains("/configmaps/") => ok_config_map("x"),
        _ => status(404),
    }
}

/// A cloud server of `pool` on `client`, with `slots` and its own ledger under `base`.
fn pool_server(
    client: kube::Client,
    pool: &str,
    namespace: &str,
    secret: &str,
    slots: usize,
    base: &Path,
    main: Option<&CloudRuntime>,
) -> DevJobs {
    pool_server_on(
        client,
        (pool, namespace, secret),
        slots,
        base,
        main,
        Arc::new(NoBurst),
    )
}

/// [`pool_server`] with the burst workers `burst`.
fn pool_server_on(
    client: kube::Client,
    (pool, namespace, secret): (&str, &str, &str),
    slots: usize,
    base: &Path,
    main: Option<&CloudRuntime>,
    burst: Arc<dyn Burst>,
) -> DevJobs {
    let mut s = cap_settings(&base.join(format!("ledger-{pool}.json")), 10.0);
    s.pool = pool.into();
    s.namespace = namespace.into();
    s.secret = secret.into();
    s.max_concurrent = slots;
    s.image_pin = Some(format!("ghcr.io/x/agent@sha256:{}", "c".repeat(64)));
    let rt = match main {
        Some(m) => CloudRuntime::sharing(s.clone(), burst, m),
        None => CloudRuntime::new(s.clone(), burst),
    };
    DevJobs {
        settings: DevJobSettings {
            namespace: namespace.into(),
            image: s.image_pin.clone().unwrap_or_default(),
            max_concurrent: slots,
            ..DevJobSettings::default()
        },
        default_agent: Agent::Claude,
        client,
        sink: std::sync::OnceLock::new(),
        tails: Mutex::new(HashMap::new()),
        full_logs: Mutex::new(HashMap::new()),
        unowned_logs: Mutex::new(std::collections::HashSet::new()),
        wake: Arc::new(tokio::sync::Notify::new()),
        gate: tokio::sync::Mutex::new(()),
        studio: std::sync::OnceLock::new(),
        cloud: std::sync::OnceLock::new(),
        rt: Some(rt),
        peers: std::sync::OnceLock::new(),
    }
}

struct PoolRig {
    main: DevJobs,
    studio: Arc<crate::hostrun::HostRuns>,
    seen: Seen,
    base: PathBuf,
}

/// Pool `main` with `main_slots` and pool `b` (namespace `jesse-dev-b`, Secret `keys-b`)
/// with `b_slots`, on one fake API, a Studio queue and a vault attached.
fn pool_rig(main_slots: usize, b_slots: usize) -> PoolRig {
    pool_rig_on(main_slots, b_slots, two_pool_kube, Arc::new(NoBurst))
}

/// [`pool_rig`] on the fake API `answer`, with the burst workers `burst`.
fn pool_rig_on(
    main_slots: usize,
    b_slots: usize,
    answer: fn(&str, &str) -> (u16, String),
    burst: Arc<dyn Burst>,
) -> PoolRig {
    pool_rig_with(main_slots, b_slots, answer, burst, false)
}

/// [`pool_rig_on`], with pool `b` set `land_rounds_only` when `b_reserved` (DJ74).
fn pool_rig_with(
    main_slots: usize,
    b_slots: usize,
    answer: fn(&str, &str) -> (u16, String),
    burst: Arc<dyn Burst>,
    b_reserved: bool,
) -> PoolRig {
    use crate::hostrun::{HostRunSettings, HostRunToml, HostRuns};
    let base = std::env::temp_dir().join(format!("jesse-pools-{}", random_hex()));
    std::fs::create_dir_all(base.join("notes")).unwrap();
    let st = HostRunSettings::from_toml(
        Some(HostRunToml {
            enabled: true,
            root: Some(base.join("root")),
            ..HostRunToml::default()
        }),
        &base.to_string_lossy(),
        "/bin/echo",
    );
    let studio = Arc::new(HostRuns::production(st, base.join("notes")));
    let (client, seen) = fake_kube(answer);
    let main = pool_server_on(
        client.clone(),
        (MAIN_POOL, "jesse-dev", DEFAULT_SECRET),
        main_slots,
        &base,
        None,
        burst.clone(),
    );
    let mut b = pool_server_on(
        client,
        ("b", "jesse-dev-b", "keys-b"),
        b_slots,
        &base,
        main.rt.as_ref(),
        burst,
    );
    if let Some(rt) = b.rt.as_mut() {
        rt.settings.land_rounds_only = b_reserved;
    }
    b.wake = main.wake.clone();
    let _ = main.peers.set(vec![Arc::new(b)]);
    main.attach_studio(studio.clone());
    main.attach(crate::devjob::ReportSink {
        notes_root: base.join("notes"),
        broker: Arc::new(crate::writelock::LockBroker::new()),
        notifier: None,
    });
    PoolRig {
        main,
        studio,
        seen,
        base,
    }
}

impl PoolRig {
    fn queue(&self, slug: &str, part: crate::hostrun::CloudPart) -> String {
        let req = crate::hostrun::StartRequest {
            kind: crate::hostrun::StartKind::Free {
                repo: "o/n".into(),
                prompt: "Write a file.".into(),
                slug: slug.into(),
                model: None,
                item: None,
            },
            origin: "turn".into(),
            again: false,
            reviewer: None,
            review_focus: None,
            priority: None,
            merge: None,
        };
        self.studio.create_on(&req, Some(part)).unwrap().run_id
    }

    fn made_in(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with("POST /apis/batch/v1/namespaces/"))
            .cloned()
            .collect()
    }

    async fn pass(&self) {
        let rt = self.main.rt.as_ref().unwrap();
        self.main.cloud_pass(rt).await;
    }
}

impl PoolRig {
    fn b(&self) -> &DevJobs {
        &self.main.peers.get().unwrap()[0]
    }

    /// Pool `pool`'s day spent past its cap.
    fn spend_cap_of(&self, pool: &str) {
        let srv = if pool == MAIN_POOL {
            &self.main
        } else {
            self.b()
        };
        let rt = srv.rt.as_ref().unwrap();
        rt.charge(rt.settings.daily_cost_cap_eur + 1.0).unwrap();
    }
}

impl Drop for PoolRig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[tokio::test]
async fn a_queued_cloud_run_goes_to_the_pool_with_the_most_free_slots() {
    let r = pool_rig(1, 2);
    assert_eq!(
        r.studio
            .cloud_pools()
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["main", "b"]
    );
    let id = r.queue("a", crate::hostrun::CloudPart::default());
    r.pass().await;
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev-b/jobs"]
    );
    let rec = r.studio.get(&id).unwrap();
    assert_eq!(rec.cloud_pool(), Some("b"));
    assert_eq!(rec.status, crate::hostrun::RunStatus::Running);
}

#[tokio::test]
async fn with_free_slots_tied_the_first_pool_in_config_order_takes_the_run() {
    let r = pool_rig(2, 2);
    let id = r.queue("a", crate::hostrun::CloudPart::default());
    r.pass().await;
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev/jobs"]
    );
    assert_eq!(r.studio.get(&id).unwrap().cloud_pool(), Some("main"));
}

#[tokio::test]
async fn a_run_pinned_to_a_pool_waits_for_that_pool_alone() {
    let r = pool_rig(1, 3);
    let id = r.queue(
        "a",
        crate::hostrun::CloudPart {
            pinned_pool: Some("main".into()),
            ..Default::default()
        },
    );
    r.pass().await;
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev/jobs"]
    );
    assert_eq!(r.studio.get(&id).unwrap().cloud_pool(), Some("main"));
}

#[tokio::test]
async fn while_main_is_held_a_queued_run_is_placed_on_b() {
    let r = pool_rig(3, 1);
    // A run main's account refused.
    let a = r.queue("a", crate::hostrun::CloudPart::default());
    let took = r
        .studio
        .take_for_cloud_in(
            r.base.join("notes").as_path(),
            crate::hostrun::now_ms(),
            "main",
        )
        .unwrap();
    assert_eq!(took.run_id, a);
    r.studio.note_job(&a, "job-a", "jesse/s-a").unwrap();
    let reset = crate::hostrun::now_ms() + 3 * 3600 * 1000;
    r.studio
        .cloud_held("job-a", Some(reset), crate::hostrun::now_ms())
        .unwrap()
        .unwrap();
    assert!(r.studio.cloud_pool_held("main", crate::hostrun::now_ms()));
    r.pass().await;
    // b takes it, though main has more free slots.
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev-b/jobs"]
    );
    let rec = r.studio.get(&a).unwrap();
    assert_eq!(rec.cloud_pool(), Some("b"));
    assert_eq!(rec.cloud_limit(), None);
    // And main stays held until its own reset.
    assert!(r.studio.cloud_pool_held("main", crate::hostrun::now_ms()));
    assert!(!r.studio.cloud_pool_held("main", reset + 1));
    // devjob_list's pool lines say so.
    let lines = r.main.pool_lines().await;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["pool"], "cloud:main");
    assert_eq!(lines[0]["held"], true);
    assert_eq!(lines[0]["resume_at"], crate::hostrun::rfc(reset));
    assert_eq!(lines[0]["slots"], 3);
    assert_eq!(lines[1]["pool"], "cloud:b");
    assert_eq!(lines[1]["held"], false);
    assert_eq!(lines[1]["namespace"], "jesse-dev-b");
}

/// [`two_pool_kube`], with a running Job in each pool's namespace.
fn full_kube(method: &str, path: &str) -> (u16, String) {
    let job = |name: &str| {
        let (j, _) = running_job(name, "kcb-aaaaaa-1", 705, 10, now_ms());
        serde_json::to_value(&j).unwrap()
    };
    match (method, path) {
        ("GET", "/apis/batch/v1/namespaces/jesse-dev/jobs") => {
            (200, kube_list("JobList", vec![job("m")]))
        }
        ("GET", "/apis/batch/v1/namespaces/jesse-dev-b/jobs") => {
            (200, kube_list("JobList", vec![job("n")]))
        }
        _ => two_pool_kube(method, path),
    }
}

#[tokio::test]
async fn with_every_pool_full_the_run_stays_queued() {
    let mut r = pool_rig(1, 1);
    let (client, seen) = fake_kube(full_kube);
    r.main.client = client.clone();
    let mut b = pool_server(
        client,
        "b",
        "jesse-dev-b",
        "keys-b",
        1,
        &r.base,
        r.main.rt.as_ref(),
    );
    b.wake = r.main.wake.clone();
    let _ = b.studio.set(r.studio.clone());
    r.main.peers = std::sync::OnceLock::new();
    let _ = r.main.peers.set(vec![Arc::new(b)]);
    r.seen = seen;
    let id = r.queue("a", crate::hostrun::CloudPart::default());
    r.pass().await;
    assert!(r.made_in().is_empty(), "{:?}", r.made_in());
    assert_eq!(
        r.studio.get(&id).unwrap().status,
        crate::hostrun::RunStatus::Queued
    );
}

#[test]
fn host_cloud_colon_pool_pins_a_start_and_plain_cloud_does_not() {
    let free = json!({ "host": "cloud", "repo": "o/n", "prompt": "x", "branch_slug": "a" });
    assert_eq!(cloud_start(free.clone()).pool, None);
    let mut pinned = free.clone();
    pinned["host"] = json!("cloud:b");
    assert_eq!(cloud_start(pinned).pool.as_deref(), Some("b"));
    let mut empty = free;
    empty["host"] = json!("cloud:");
    assert!(plan(empty).unwrap_err().contains("names no pool"));
}

#[tokio::test]
async fn a_start_pinned_to_a_pool_the_bridge_lacks_is_refused_with_its_pools() {
    let r = pool_rig(1, 1);
    let req =
        cloud_start(json!({ "host": "cloud:c", "repo": "o/n", "prompt": "x", "branch_slug": "a" }));
    let e = r
        .main
        .start_cloud(&r.studio, req, "turn")
        .await
        .unwrap_err();
    assert!(e.contains("no cloud pool \"c\""), "{e}");
    assert!(e.contains("its pools are main, b"), "{e}");
    // A pool it has: queued, pinned, and the reply names it.
    let req =
        cloud_start(json!({ "host": "cloud:b", "repo": "o/n", "prompt": "x", "branch_slug": "a" }));
    let out = r.main.start_cloud(&r.studio, req, "turn").await.unwrap();
    assert_eq!(out["pool"], "cloud:b");
    let id = out["run_id"].as_str().unwrap();
    let rec = r.studio.get(id).unwrap();
    assert_eq!(
        rec.cloud.as_ref().unwrap().pinned_pool.as_deref(),
        Some("b")
    );
}

#[test]
fn the_tools_name_the_pools_only_when_there_are_several() {
    let one = with_cloud(tool_descriptors_with_studio(), 555);
    assert_eq!(
        crate::devjob::with_cloud_pools(tool_descriptors_with_studio(), 555, &["main".into()]),
        one,
        "one pool: exactly today's tools"
    );
    let two = crate::devjob::with_cloud_pools(
        tool_descriptors_with_studio(),
        555,
        &["main".into(), "b".into()],
    );
    let start = two.iter().find(|t| t["name"] == TOOL_START).unwrap();
    assert_eq!(
        start["inputSchema"]["properties"]["host"]["enum"],
        json!(["cluster", "studio", "cloud", "cloud:main", "cloud:b"])
    );
    let d = start["description"].as_str().unwrap();
    assert!(d.contains("The cloud has 2 pools (main, b)"), "{d}");
    assert!(d.contains("host \"cloud:<pool>\""), "{d}");
}

/// The burst workers of [`PoolBurst`]: one idle worker, ready, ten minutes old, with 225
/// minutes to its expiry, enough for a 705 minute Job once extended.
fn one_idle_worker() -> Arc<dyn Burst> {
    Arc::new(PoolBurst {
        workers: vec![("kcb-bbbbbb-1", "bbbbbb", 225 * 60, 10 * 60)],
        delay: Duration::ZERO,
        extended: Mutex::new(Vec::new()),
    })
}

/// [`two_pool_kube`] with the one idle worker of [`one_idle_worker`] as a node.
fn idle_worker_kube(method: &str, path: &str) -> (u16, String) {
    match (method, path) {
        ("GET", "/api/v1/nodes") => (
            200,
            kube_list("NodeList", vec![pool_node("kcb-bbbbbb-1", "bbbbbb")]),
        ),
        _ => two_pool_kube(method, path),
    }
}

/// A queued 705 minute Job `name`.
fn queued_705(name: &str) -> Value {
    let (job, _) = pinned_job(name, None, true, false);
    let mut j = serde_json::to_value(&job).unwrap();
    j["spec"]["activeDeadlineSeconds"] = json!(705 * 60);
    j
}

/// [`idle_worker_kube`] with a queued Job in each pool: `m` in `jesse-dev`, `n` in
/// `jesse-dev-b`.
fn queued_in_both_kube(method: &str, path: &str) -> (u16, String) {
    match (method, path) {
        ("GET", "/apis/batch/v1/namespaces/jesse-dev/jobs") => {
            (200, kube_list("JobList", vec![queued_705("m")]))
        }
        ("GET", "/apis/batch/v1/namespaces/jesse-dev-b/jobs") => {
            (200, kube_list("JobList", vec![queued_705("n")]))
        }
        ("GET", "/apis/batch/v1/namespaces/jesse-dev-b/jobs/n") => {
            (200, queued_705("n").to_string())
        }
        ("PATCH", "/apis/batch/v1/namespaces/jesse-dev/jobs/m") => {
            (200, queued_705("m").to_string())
        }
        ("PATCH", "/apis/batch/v1/namespaces/jesse-dev-b/jobs/n") => {
            (200, queued_705("n").to_string())
        }
        _ => idle_worker_kube(method, path),
    }
}

/// No worker yet, and two queued Jobs in pool `b`, none in `main`.
fn two_queued_in_b_kube(method: &str, path: &str) -> (u16, String) {
    match (method, path) {
        ("GET", "/apis/batch/v1/namespaces/jesse-dev-b/jobs") => (
            200,
            kube_list("JobList", vec![queued_705("n1"), queued_705("n2")]),
        ),
        _ => two_pool_kube(method, path),
    }
}

fn patched(seen: &Seen) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|r| r.starts_with("PATCH /apis/batch/v1/"))
        .cloned()
        .collect()
}

#[tokio::test]
async fn an_idle_worker_does_not_send_a_run_to_a_pool_past_its_cap() {
    // b has the most free slots, but its day is spent: the run goes to main, which may still
    // resume a Job onto the idle worker.
    let r = pool_rig_on(1, 2, idle_worker_kube, one_idle_worker());
    r.spend_cap_of("b");
    let id = r.queue("a", crate::hostrun::CloudPart::default());
    r.pass().await;
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev/jobs"]
    );
    assert_eq!(r.studio.get(&id).unwrap().cloud_pool(), Some("main"));
}

#[tokio::test]
async fn with_one_pool_an_idle_worker_still_takes_a_run_past_the_cap_as_before() {
    // One pool has nowhere else to send it: its Job is made and waits for the cap, as today.
    let mut r = pool_rig_on(2, 1, idle_worker_kube, one_idle_worker());
    r.main.peers = std::sync::OnceLock::new();
    let _ = r.main.peers.set(Vec::new());
    r.studio
        .set_cloud_pools(vec![crate::hostrun::CloudPoolInfo::default()]);
    r.spend_cap_of(MAIN_POOL);
    r.queue("a", crate::hostrun::CloudPart::default());
    r.pass().await;
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev/jobs"]
    );
}

#[tokio::test]
async fn a_pool_past_its_cap_leaves_the_idle_worker_to_a_pool_that_may_use_it() {
    let r = pool_rig_on(1, 1, queued_in_both_kube, one_idle_worker());
    r.spend_cap_of(MAIN_POOL);
    r.pass().await;
    assert_eq!(
        patched(&r.seen),
        ["PATCH /apis/batch/v1/namespaces/jesse-dev-b/jobs/n"]
    );
    let main_rt = r.main.rt.as_ref().unwrap();
    assert!(
        main_rt.queued_reason().contains("daily cost cap"),
        "{}",
        main_rt.queued_reason()
    );
    // And with main's budget back, main is first again: its Job takes the worker.
    let r = pool_rig_on(1, 1, queued_in_both_kube, one_idle_worker());
    r.pass().await;
    assert_eq!(
        patched(&r.seen),
        ["PATCH /apis/batch/v1/namespaces/jesse-dev/jobs/m"]
    );
}

#[tokio::test]
async fn a_worker_a_capped_pool_needs_is_never_bought_on_another_pool_s_ledger() {
    let r = pool_rig_on(1, 2, two_queued_in_b_kube, Arc::new(NoBurst));
    r.spend_cap_of("b");
    let main_rt = r.main.rt.as_ref().unwrap();
    let before = Ledger::load(&main_rt.settings.ledger).committed_eur;
    r.pass().await;
    assert_eq!(
        main_rt.starting.load(Ordering::SeqCst),
        0,
        "no worker started"
    );
    assert!(
        (Ledger::load(&main_rt.settings.ledger).committed_eur - before).abs() < 1e-9,
        "main paid nothing"
    );
    let b_rt = r.b().rt.as_ref().unwrap();
    assert!(
        b_rt.queued_reason().contains("daily cost cap"),
        "{}",
        b_rt.queued_reason()
    );
}

#[tokio::test]
async fn steering_a_run_on_a_pool_the_bridge_no_longer_has_is_refused_and_writes_nothing() {
    let r = pool_rig(1, 1);
    let id = r.queue("a", crate::hostrun::CloudPart::default());
    let dir = r.studio.settings.run_dir(&id);
    crate::hostrun::update_run(&dir, |x| {
        x.cloud.get_or_insert_with(Default::default).pool = Some("gone".into());
    })
    .unwrap();
    let e = crate::hostrun::CloudJobs::steer(&r.main, &id, "m-1", "hello")
        .await
        .unwrap_err();
    assert!(e.contains("cloud pool \"gone\""), "{e}");
    assert!(e.contains("its pools are main, b"), "{e}");
    assert!(
        !r.seen
            .lock()
            .unwrap()
            .iter()
            .any(|q| q.contains("configmaps")),
        "{:?}",
        r.seen.lock().unwrap()
    );
    // A pool it has: the mailbox is written in that pool's namespace.
    crate::hostrun::update_run(&dir, |x| {
        x.cloud.as_mut().unwrap().pool = Some("b".into());
    })
    .unwrap();
    crate::hostrun::CloudJobs::steer(&r.main, &id, "m-1", "hello")
        .await
        .unwrap();
    assert!(
        r.seen
            .lock()
            .unwrap()
            .iter()
            .any(|q| q.starts_with("PATCH /api/v1/namespaces/jesse-dev-b/configmaps/")),
        "{:?}",
        r.seen.lock().unwrap()
    );
}

#[tokio::test]
async fn devjob_status_by_job_name_names_the_pool_of_the_namespace_it_is_in() {
    let r = pool_rig_on(1, 1, queued_in_both_kube, Arc::new(NoBurst));
    let out = r.main.cloud_job_status("n").await.unwrap().expect("found");
    assert_eq!(out["host"], "cloud");
    assert_eq!(out["pool"], "cloud:b");
    assert!(r.main.cloud_job_status("zz").await.unwrap().is_none());
}

// ---- the start turn, from the watcher's pass (DJ58) ------------------------------------------

/// Every turn the Studio sent.
#[derive(Default)]
struct Turns(Mutex<Vec<String>>);

impl crate::hostrun::TurnSender for Turns {
    fn send(
        &self,
        text: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>> {
        self.0.lock().unwrap().push(text);
        Box::pin(async { Ok(()) })
    }
}

/// The Job `job-a` of the run `GD5` (strand item GD5 of `Gd`), as the API lists it: released,
/// and `Complete` when `finished`.
fn start_job_list(finished: bool) -> String {
    let status = if finished {
        json!({ "succeeded": 1, "conditions": [
            { "type": "Complete", "status": "True",
              "lastTransitionTime": "2026-12-05T10:00:00Z" } ] })
    } else {
        json!({ "active": 1 })
    };
    json!({
        "apiVersion": "batch/v1", "kind": "JobList", "metadata": {},
        "items": [{
            "apiVersion": "batch/v1", "kind": "Job",
            "metadata": {
                "name": "job-a",
                "labels": { crate::devjob::LABEL_DEVJOB: "true", LABEL_RUN_ID: "GD5" }
            },
            "spec": { "suspend": false, "template": { "spec": { "containers": [] } } },
            "status": status
        }]
    })
    .to_string()
}

/// The Job's one pod, in `phase`, with its `agent` container in `state`.
fn start_pod_list(phase: &str, state: Value) -> String {
    json!({
        "apiVersion": "v1", "kind": "PodList", "metadata": {},
        "items": [{
            "apiVersion": "v1", "kind": "Pod",
            "metadata": { "name": "job-a-x1y2z", "labels": { "job-name": "job-a" } },
            "status": { "phase": phase,
                        "containerStatuses": [{ "name": "agent", "ready": false,
                            "restartCount": 0, "image": "i", "imageID": "",
                            "state": state }] }
        }]
    })
    .to_string()
}

fn answer_pod(method: &str, path: &str, jobs: String, pods: String) -> (u16, String) {
    match (method, path) {
        ("GET", "/apis/batch/v1/namespaces/jesse-dev/jobs") => (200, jobs),
        ("GET", "/api/v1/namespaces/jesse-dev/pods") => (200, pods),
        ("GET", p) if p.ends_with("/log") => (200, "working\n".into()),
        _ => status(404),
    }
}

/// A cloud server on the fake API, with a Studio holding the strand run `GD5` running on the Job
/// `job-a`, its start turn still due.
fn start_rig(answer: fn(&str, &str) -> (u16, String)) -> (DevJobs, Arc<Turns>, PathBuf) {
    use crate::hostrun::{HostRunSettings, HostRunToml, HostRuns, RunRecord, RunSink, StartTurn};
    let base = std::env::temp_dir().join(format!("jesse-start-kube-{}", random_hex()));
    let st = HostRunSettings::from_toml(
        Some(HostRunToml {
            enabled: true,
            root: Some(base.join("root")),
            ..HostRunToml::default()
        }),
        &base.to_string_lossy(),
        "/bin/echo",
    );
    let dir = st.run_dir("GD5");
    std::fs::create_dir_all(&dir).unwrap();
    let rec = RunRecord {
        run_id: "GD5".into(),
        strand: Some("Gd".into()),
        item_id: Some("GD5".into()),
        repo: "o/n".into(),
        status: crate::hostrun::RunStatus::Running,
        start_turn: Some(StartTurn::Due),
        cloud: Some(crate::hostrun::CloudPart {
            job_name: Some("job-a".into()),
            jobs: vec!["job-a".into()],
            ..Default::default()
        }),
        ..RunRecord::default()
    };
    std::fs::write(dir.join("run.json"), serde_json::to_vec(&rec).unwrap()).unwrap();
    let studio = Arc::new(HostRuns::production(st, base.join("notes")));
    let turns = Arc::new(Turns::default());
    studio.attach(RunSink {
        broker: Arc::new(crate::LockBroker::new()),
        notifier: None,
        turns: Some(turns.clone()),
    });
    let (client, _) = fake_kube(answer);
    let jobs = DevJobs {
        settings: DevJobSettings {
            namespace: "jesse-dev".into(),
            ..DevJobSettings::default()
        },
        default_agent: Agent::Claude,
        client,
        sink: std::sync::OnceLock::new(),
        tails: Mutex::new(HashMap::new()),
        full_logs: Mutex::new(HashMap::new()),
        unowned_logs: Mutex::new(std::collections::HashSet::new()),
        wake: Arc::new(tokio::sync::Notify::new()),
        gate: tokio::sync::Mutex::new(()),
        studio: std::sync::OnceLock::new(),
        cloud: std::sync::OnceLock::new(),
        rt: Some(CloudRuntime::new(
            CloudSettings::default(),
            Arc::new(NoBurst),
        )),
        peers: std::sync::OnceLock::new(),
    };
    let _ = jobs.studio.set(studio);
    (jobs, turns, base)
}

const GD5_STARTED: &str = "Run GD5 started for GD5 in Strands/Gd.";

#[tokio::test]
async fn the_watcher_sends_a_cloud_runs_start_turn_once_its_pod_runs() {
    let (jobs, turns, base) = start_rig(|m, p| {
        answer_pod(
            m,
            p,
            start_job_list(false),
            start_pod_list(
                "Running",
                json!({ "running": { "startedAt": "2026-12-05T10:00:00Z" } }),
            ),
        )
    });
    assert!(jobs.follow_and_report().await);
    assert_eq!(*turns.0.lock().unwrap(), vec![GD5_STARTED.to_string()]);
    // The next pass sees the same pod: nothing more.
    assert!(jobs.follow_and_report().await);
    assert_eq!(*turns.0.lock().unwrap(), vec![GD5_STARTED.to_string()]);
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn the_watcher_sends_nothing_while_the_pod_waits_for_a_worker() {
    let (jobs, turns, base) = start_rig(|m, p| {
        answer_pod(
            m,
            p,
            start_job_list(false),
            start_pod_list(
                "Pending",
                json!({ "waiting": { "reason": "ContainerCreating" } }),
            ),
        )
    });
    assert!(jobs.follow_and_report().await);
    assert!(turns.0.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn a_job_that_ran_and_ended_between_two_passes_still_sends_its_start_turn() {
    let (jobs, turns, base) = start_rig(|m, p| {
        answer_pod(
            m,
            p,
            start_job_list(true),
            start_pod_list(
                "Succeeded",
                json!({ "terminated": { "exitCode": 0,
                    "startedAt": "2026-12-05T10:00:00Z",
                    "finishedAt": "2026-12-05T10:00:05Z" } }),
            ),
        )
    });
    assert!(jobs.follow_and_report().await);
    assert_eq!(*turns.0.lock().unwrap(), vec![GD5_STARTED.to_string()]);
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn a_job_whose_agent_never_started_sends_no_start_turn() {
    let (jobs, turns, base) = start_rig(|m, p| {
        answer_pod(
            m,
            p,
            start_job_list(true),
            start_pod_list(
                "Failed",
                json!({ "waiting": { "reason": "ImagePullBackOff" } }),
            ),
        )
    });
    assert!(jobs.follow_and_report().await);
    assert!(turns.0.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(base);
}

// ---- A POOL RESERVED FOR LAND ROUNDS (DJ74) ----------------------------------------------------

/// [`pool_rig`] with pool `b` set `land_rounds_only`.
fn reserved_rig(main_slots: usize, b_slots: usize) -> PoolRig {
    pool_rig_with(main_slots, b_slots, two_pool_kube, Arc::new(NoBurst), true)
}

const LAND_PR: &str = "https://github.com/o/n/pull/7";

impl PoolRig {
    /// A queued land round: run `slug`'s first Job ran on main and reported its pull request,
    /// which the land sweep watches, and its second round is the sweep's.
    fn queue_land_round(&self, slug: &str) -> String {
        let id = self.queue(slug, crate::hostrun::CloudPart::default());
        let first = format!("{id}-1");
        crate::hostrun::update_run(&self.studio.settings.run_dir(&id), |x| {
            let at = crate::hostrun::rfc(crate::hostrun::now_ms() - 3_600_000);
            let c = x.cloud.as_mut().unwrap();
            c.jobs = vec![first.clone()];
            c.pool = Some(MAIN_POOL.into());
            c.pull_request = Some(LAND_PR.into());
            x.rounds[0].started_at = Some(at.clone());
            x.rounds[0].finished_at = Some(at.clone());
            x.rounds[0].outcome = Some(crate::hostrun::RunStatus::Reported);
            x.rounds[0].pool = Some(MAIN_POOL.into());
            x.rounds.push(crate::hostrun::Round {
                n: 2,
                text: Some("Merge origin/main and land the pull request.".into()),
                queued_at: crate::hostrun::rfc(crate::hostrun::now_ms()),
                auto: Some(crate::hostrun::AUTO_LAND.into()),
                ..crate::hostrun::Round::default()
            });
            x.queued_at = Some(crate::hostrun::rfc(crate::hostrun::now_ms()));
            x.landing = Some(crate::hostrun::Landing {
                url: LAND_PR.into(),
                ..crate::hostrun::Landing::default()
            });
        })
        .unwrap();
        id
    }
}

#[tokio::test]
async fn a_new_run_never_lands_on_a_reserved_pool_even_when_it_is_the_only_free_one() {
    // Main is full (no slot), b is reserved with one free slot.
    let r = reserved_rig(0, 1);
    let id = r.queue("a", crate::hostrun::CloudPart::default());
    r.pass().await;
    assert!(r.made_in().is_empty(), "{:?}", r.made_in());
    let rec = r.studio.get(&id).unwrap();
    assert_eq!(rec.status, crate::hostrun::RunStatus::Queued);
    assert_eq!(rec.cloud_pool(), None);
}

#[tokio::test]
async fn a_land_round_takes_the_reserved_slot_ahead_of_an_older_higher_priority_new_run() {
    // Main is full; b is reserved, with two free slots.
    let r = reserved_rig(0, 2);
    let old = r.queue("old", crate::hostrun::CloudPart::default());
    crate::hostrun::update_run(&r.studio.settings.run_dir(&old), |x| {
        x.priority = crate::hostrun::Priority::Urgent;
        x.queued_at = Some(crate::hostrun::rfc(crate::hostrun::now_ms() - 7_200_000));
    })
    .unwrap();
    let land = r.queue_land_round("land");
    r.pass().await;
    assert_eq!(
        r.made_in(),
        ["POST /apis/batch/v1/namespaces/jesse-dev-b/jobs"],
        "the land round alone, on b"
    );
    let rec = r.studio.get(&land).unwrap();
    assert_eq!(rec.status, crate::hostrun::RunStatus::Running);
    assert_eq!(rec.cloud_pool(), Some("b"));
    assert_eq!(
        rec.round().unwrap().kind,
        Some(crate::hostrun::CloudJobKind::Round)
    );
    assert_eq!(
        r.studio.get(&old).unwrap().status,
        crate::hostrun::RunStatus::Queued,
        "the older new run waits for main"
    );
}

#[tokio::test]
async fn a_start_pinned_to_a_reserved_pool_is_refused_naming_why() {
    let r = reserved_rig(1, 1);
    let req =
        cloud_start(json!({ "host": "cloud:b", "repo": "o/n", "prompt": "x", "branch_slug": "a" }));
    let e = r
        .main
        .start_cloud(&r.studio, req, "turn")
        .await
        .unwrap_err();
    assert!(e.contains("land_rounds_only"), "{e}");
    assert!(e.contains("open pull request"), "{e}");
    assert!(r.studio.run_ids().is_empty(), "nothing was queued");
    // Plain cloud, or main, still starts.
    let req = cloud_start(
        json!({ "host": "cloud:main", "repo": "o/n", "prompt": "x", "branch_slug": "a" }),
    );
    r.main.start_cloud(&r.studio, req, "turn").await.unwrap();
}

#[tokio::test]
async fn devjob_list_shows_the_trial_per_pool_only_while_a_pool_is_reserved() {
    // Without the key: the pool lines are what they were, and no trial is started.
    let plain = pool_rig(1, 1);
    plain.pass().await;
    for line in plain.main.pool_lines().await {
        assert!(line.get("trial").is_none(), "{line}");
    }
    let ledger = Ledger::load(&plain.base.join("ledger-b.json"));
    assert_eq!(ledger.land_rounds_since, None);
    // With it: every pool's line counts, b's with its idle minutes, from when it was turned on.
    let r = reserved_rig(0, 1);
    let land = r.queue_land_round("land");
    r.pass().await;
    assert_eq!(r.studio.get(&land).unwrap().cloud_pool(), Some("b"));
    let since = Ledger::load(&r.base.join("ledger-b.json"))
        .land_rounds_since
        .expect("the trial's start is kept in b's ledger");
    let lines = r.main.pool_lines().await;
    let b = &lines[1]["trial"];
    assert_eq!(b["land_rounds_only"], true, "{b}");
    assert_eq!(b["since"], since, "{b}");
    for window in ["last_24h", "since_on"] {
        assert_eq!(b[window]["jobs_started"], 1, "{b}");
        assert_eq!(b[window]["rounds_started"], 1, "{b}");
        assert!(b[window]["median_round_wait_secs"].is_u64(), "{b}");
        assert!(b[window]["longest_round_wait_secs"].is_u64(), "{b}");
        assert_eq!(b[window]["idle_minutes"], 0, "{b}");
    }
    let main = &lines[0]["trial"];
    assert_eq!(main["land_rounds_only"], false, "{main}");
    assert_eq!(main["last_24h"]["jobs_started"], 0, "{main}");
    assert!(main["last_24h"].get("idle_minutes").is_none(), "{main}");
}

#[tokio::test]
async fn a_pool_reads_its_trial_start_from_the_ledger_once() {
    let r = reserved_rig(1, 1);
    let rt = r.b().rt.as_ref().unwrap();
    let path = r.base.join("ledger-b.json");
    let since = rt.land_rounds_since(1_000).expect("on");
    assert_eq!(since, 1_000);
    assert_eq!(
        Ledger::load(&path).land_rounds_since,
        Some(crate::hostrun::rfc(1_000))
    );
    // Later passes and listings do not go back to the file.
    std::fs::remove_file(&path).unwrap();
    assert_eq!(rt.land_rounds_since(2_000), Some(1_000));
    assert!(!path.exists(), "nothing was written again");
    // Pool main, without the key, has no trial.
    assert_eq!(r.main.rt.as_ref().unwrap().land_rounds_since(2_000), None);
}

/// DJ76: the Job a pool makes for a land round (through `record_run`, as its pass does) carries
/// the budget stamped on the round as its agent time limit; a land round queued before the
/// budget, and any other round, keeps the run's own limit.
#[tokio::test]
async fn a_land_round_s_job_from_record_run_carries_its_stamped_agent_budget() {
    let r = reserved_rig(0, 1);
    let land = r.queue_land_round("land");
    let b = r.b();
    let rt = b.rt.as_ref().unwrap();
    let notes = r.base.join("notes");
    let job = |id: &str| {
        let rec = r.studio.get(id).unwrap();
        b.record_run(rt, &notes, &rec, "Write a file.", None)
            .unwrap()
    };
    let full = rt.settings.effective_max_timeout_minutes();
    assert!(full > 60);
    // Queued by an older bridge: no budget on the round.
    assert_eq!(job(&land).spec.timeout_minutes, full);
    crate::hostrun::update_run(&r.studio.settings.run_dir(&land), |x| {
        x.round_mut().unwrap().agent_budget_minutes = Some(60);
    })
    .unwrap();
    let run = job(&land);
    assert_eq!(run.spec.timeout_minutes, 60);
    assert_eq!(run.spec.agent_timeout_secs(), 3600);
    // The normal round it hands off to has the run's full limit.
    crate::hostrun::update_run(&r.studio.settings.run_dir(&land), |x| {
        x.round_mut().unwrap().auto = Some(crate::hostrun::land::AUTO_HANDOFF.into());
    })
    .unwrap();
    assert_eq!(job(&land).spec.timeout_minutes, full);
}
