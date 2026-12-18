//! Cloud pools (DJ55): the config, the Job each pool builds, and where a queued run goes.

use super::*;
use crate::devjob::{build_cloud_job, Agent, DevJobArgs, DevJobSpec, DevJobToml};
use serde_json::{json, Value};

const HOME: &str = "/home/x";

fn parse(text: &str) -> CloudPools {
    let t: DevJobToml = toml::from_str(text).expect("the TOML parses");
    CloudPools::from_toml(t.cloud, HOME)
}

/// Today's whole `[devjob.cloud]`, as the live bridge sets it.
const BASE: &str = r#"
[cloud]
enabled = true
max_concurrent = 3
daily_cost_cap_eur = 6.5
image = "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"#;

fn pool_b(extra: &str) -> String {
    format!(
        "{BASE}\n[cloud.pools.b]\nnamespace = \"jesse-dev-b\"\nsecret = \"jesse-dev-agent-keys\"\n\
         max_concurrent = 2\ndaily_cost_cap_eur = 4.0\n{extra}"
    )
}

fn names(p: &CloudPools) -> Vec<&str> {
    p.pools.iter().map(|p| p.name.as_str()).collect()
}

#[test]
fn only_devjob_cloud_is_one_pool_named_main_with_todays_settings() {
    let p = parse(BASE);
    let t: DevJobToml = toml::from_str(BASE).unwrap();
    let today = CloudSettings::from_toml(t.cloud, HOME);
    assert_eq!(names(&p), ["main"]);
    let main = &p.pools[0].settings;
    assert_eq!(
        *main, today,
        "pool main is [devjob.cloud] as it resolves today"
    );
    assert_eq!(main.namespace, "jesse-dev");
    assert_eq!(main.secret, "jesse-dev-agent-keys");
    assert_eq!(main.max_concurrent, 3);
    assert_eq!(main.daily_cost_cap_eur, 6.5);
    assert_eq!(
        main.ledger,
        std::path::Path::new(HOME).join(".jesse-bridge/devjob-cloud-ledger.json"),
        "pool main keeps today's ledger, so its history carries over"
    );
    assert_eq!(p.total_slots(), 3);
    assert!(
        p.structure_problems().is_empty(),
        "{:?}",
        p.structure_problems()
    );
    // No table at all: still one pool, off.
    let none = CloudPools::from_toml(None, HOME);
    assert_eq!(names(&none), ["main"]);
    assert_eq!(none.pools[0].settings, CloudSettings::from_toml(None, HOME));
}

#[test]
fn a_pool_table_inherits_every_key_it_does_not_set_and_sets_its_own() {
    let p = parse(&pool_b(""));
    assert_eq!(names(&p), ["main", "b"]);
    let (main, b) = (&p.pools[0].settings, &p.pools[1].settings);
    assert_eq!(b.namespace, "jesse-dev-b");
    assert_eq!(b.secret, "jesse-dev-agent-keys");
    assert_eq!(b.max_concurrent, 2);
    assert_eq!(b.daily_cost_cap_eur, 4.0);
    assert_eq!(b.pool, "b");
    assert_eq!(main.pool, "main");
    // Its own ledger, so its cap counts its own spend.
    assert_eq!(
        b.ledger,
        std::path::Path::new(HOME).join(".jesse-bridge/devjob-cloud-ledger-b.json")
    );
    // Every other key is main's.
    let inherited = CloudSettings {
        namespace: main.namespace.clone(),
        secret: main.secret.clone(),
        max_concurrent: main.max_concurrent,
        daily_cost_cap_eur: main.daily_cost_cap_eur,
        ledger: main.ledger.clone(),
        pool: main.pool.clone(),
        ..b.clone()
    };
    assert_eq!(&inherited, main);
    assert_eq!(p.total_slots(), 5, "the sum of the pools' slots");
    assert!(
        p.structure_problems().is_empty(),
        "{:?}",
        p.structure_problems()
    );
    // A pool may name its own Secret and kubeconfig; omitting kubeconfig uses main's.
    assert_eq!(b.kubeconfig, main.kubeconfig);
    let own = parse(
        &pool_b("kubeconfig = \"~/.kube/other.yaml\"\n")
            .replace("secret = \"jesse-dev-agent-keys\"", "secret = \"keys-b\""),
    );
    assert_eq!(own.pools[1].settings.secret, "keys-b");
    assert_eq!(
        own.pools[1].settings.kubeconfig,
        std::path::Path::new(HOME).join(".kube/other.yaml")
    );
}

/// `n` pools: main and `p1` .. `p<n-1>`, each in its own namespace.
fn n_pools(n: usize) -> String {
    let mut s = BASE.to_string();
    for i in 1..n {
        s.push_str(&format!(
            "\n[cloud.pools.p{i}]\nnamespace = \"jesse-dev-p{i}\"\nmax_concurrent = {i}\n"
        ));
    }
    s
}

#[test]
fn three_and_five_pools_parse_and_validate_the_same_way_in_config_order() {
    for n in [3, 5] {
        let p = parse(&n_pools(n));
        assert_eq!(p.pools.len(), n);
        assert_eq!(p.pools[0].name, "main");
        for (i, pool) in p.pools.iter().enumerate().skip(1) {
            assert_eq!(pool.name, format!("p{i}"));
            assert_eq!(pool.settings.namespace, format!("jesse-dev-p{i}"));
            assert_eq!(pool.settings.max_concurrent, i);
        }
        assert_eq!(p.total_slots(), 3 + (1..n).sum::<usize>());
        assert!(
            p.structure_problems().is_empty(),
            "{:?}",
            p.structure_problems()
        );
    }
    // Config order, not name order.
    let p = parse(&format!(
        "{BASE}\n[cloud.pools.zed]\nnamespace = \"z\"\n[cloud.pools.alpha]\nnamespace = \"a\"\n"
    ));
    assert_eq!(names(&p), ["main", "zed", "alpha"]);
}

fn problems_of(text: &str) -> Vec<String> {
    parse(text).structure_problems()
}

fn has(problems: &[String], needle: &str) -> bool {
    problems.iter().any(|p| p.contains(needle))
}

#[test]
fn validation_refuses_shared_namespaces_and_secrets_empty_pools_and_bad_names() {
    // Two pools in one namespace: a pool table that does not set its own.
    let p = problems_of(&format!("{BASE}\n[cloud.pools.b]\nmax_concurrent = 1\n"));
    assert!(has(&p, "share namespace \"jesse-dev\""), "{p:?}");
    let p = problems_of(&format!(
        "{BASE}\n[cloud.pools.b]\nnamespace = \"x\"\n[cloud.pools.c]\nnamespace = \"x\"\n"
    ));
    assert!(has(&p, "share namespace \"x\""), "{p:?}");
    // Two pools on one Secret in one namespace: the same account twice.
    let p = problems_of(&format!(
        "{BASE}\n[cloud.pools.b]\nnamespace = \"jesse-dev\"\nsecret = \"jesse-dev-agent-keys\"\n"
    ));
    assert!(
        has(
            &p,
            "share Secret \"jesse-dev-agent-keys\" in namespace \"jesse-dev\""
        ),
        "{p:?}"
    );
    // No slots.
    let p = problems_of(&pool_b("").replace("max_concurrent = 2", "max_concurrent = 0"));
    assert!(
        has(
            &p,
            "[devjob.cloud.pools.b] max_concurrent must be at least 1"
        ),
        "{p:?}"
    );
    // Names: a lowercase DNS label, and never main.
    for bad in ["B", "b_2", "-b", "b-", "\"b.c\"", "main"] {
        let p = problems_of(&format!(
            "{BASE}\n[cloud.pools.{bad}]\nnamespace = \"jesse-dev-q\"\n"
        ));
        assert!(has(&p, "is not a pool name"), "{bad}: {p:?}");
    }
    let long = "a".repeat(64);
    let p = problems_of(&format!(
        "{BASE}\n[cloud.pools.{long}]\nnamespace = \"jesse-dev-q\"\n"
    ));
    assert!(has(&p, "is not a pool name"), "{p:?}");
    for good in ["b", "b2", "pool-b", "0"] {
        assert!(valid_pool_name(good), "{good}");
    }
    // A pool table inside a pool table.
    let p = problems_of(&format!(
        "{BASE}\n[cloud.pools.b]\nnamespace = \"jesse-dev-b\"\n[cloud.pools.b.pools.c]\nnamespace = \"c\"\n"
    ));
    assert!(
        has(&p, "[devjob.cloud.pools.b] may not have pools"),
        "{p:?}"
    );
    // The workers are shared: a pool may not size or price them differently.
    let p = problems_of(&pool_b("burst_size = \"s-4vcpu-8gb\"\n"));
    assert!(
        has(
            &p,
            "[devjob.cloud.pools.b] burst_size must be [devjob.cloud]'s"
        ),
        "{p:?}"
    );
    // Two pools on one ledger file.
    let p = problems_of(&pool_b(
        "ledger = \"~/.jesse-bridge/devjob-cloud-ledger.json\"\n",
    ));
    assert!(has(&p, "share ledger"), "{p:?}");
}

#[test]
fn what_a_run_is_told_before_a_pool_takes_it_is_the_same_on_every_pool() {
    // The merge decision and the granted timeout are answered at the start, before placement;
    // the overflow agents and their credential retry are read for the whole cloud.
    for (extra, key) in [
        ("merge_deny = [\"o/secret\"]\n", "merge_deny"),
        ("max_timeout_minutes = 60\n", "max_timeout_minutes"),
        ("overflow_agents = [\"kimi\"]\n", "overflow_agents"),
        ("credential_retry_minutes = 5\n", "credential_retry_minutes"),
    ] {
        let p = problems_of(&pool_b(extra));
        assert!(
            has(
                &p,
                &format!("[devjob.cloud.pools.b] {key} must be [devjob.cloud]'s: it applies to every pool")
            ),
            "{key}: {p:?}"
        );
    }
    // Set to the base's own value, or not set at all, is fine.
    assert!(problems_of(&pool_b("")).is_empty());
    assert!(problems_of(&pool_b("credential_retry_minutes = 60\n")).is_empty());
}

#[test]
fn a_secret_is_any_kubernetes_secret_name_and_is_kept_as_written() {
    let p = parse(&pool_b("").replace(
        "secret = \"jesse-dev-agent-keys\"",
        "secret = \"agent.keys\"",
    ));
    let b = &p.get("b").unwrap().settings;
    assert_eq!(b.secret, "agent.keys");
    assert!(
        p.problems(true).iter().all(|m| !m.contains("Secret name")),
        "{:?}",
        p.problems(true)
    );
    let extras = job_extras(b, "r-1", MergeDecision::No, None, None);
    assert_eq!(extras.secret, "agent.keys");
    for good in ["agent.keys", "a", "keys-b", "x.y-z.0"] {
        assert!(valid_secret_name(good), "{good}");
    }
    let long = "a".repeat(254);
    for bad in [
        "",
        "Keys",
        "keys_b",
        "-keys",
        "keys-",
        ".keys",
        "keys..b",
        "keys.",
        long.as_str(),
    ] {
        assert!(!valid_secret_name(bad), "{bad}");
    }
    let p = parse(&pool_b("").replace("secret = \"jesse-dev-agent-keys\"", "secret = \"Keys\""));
    assert!(
        has(&p.problems(true), "secret \"Keys\" is not a Secret name"),
        "{:?}",
        p.problems(true)
    );
}

#[test]
fn a_pool_s_boot_problems_name_its_own_table() {
    let p = parse(&pool_b("").replace("max_concurrent = 2", "max_concurrent = 0"));
    let all = p.problems(true);
    assert!(
        has(
            &all,
            "[devjob.cloud.pools.b] max_concurrent must be at least 1"
        ),
        "{all:?}"
    );
    // Main's own problems keep today's words.
    assert!(!has(&all, "[devjob.cloud] max_concurrent"), "{all:?}");
}

// ---- THE JOB -------------------------------------------------------------------------------

fn spec() -> DevJobSpec {
    let args: DevJobArgs = serde_json::from_value(json!({
        "repo": "jeremyandrews/jesse-app", "prompt": "do it", "branch_slug": "dj55-x",
        // The two hours the golden was built with, before DJ68 made the cluster's default 12.
        "timeout_minutes": 120
    }))
    .unwrap();
    DevJobSpec::validate(args, Agent::Claude).unwrap()
}

fn image() -> String {
    format!(
        "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:{}",
        "b".repeat(64)
    )
}

fn job_of(s: &CloudSettings) -> Value {
    let extras = job_extras(s, "DJ55", MergeDecision::AtGreen, None, None);
    let job = build_cloud_job(
        &s.namespace,
        "agent-dj55-x-abcde",
        "prompt-dj55-x-abcde",
        &image(),
        &spec(),
        &extras,
        "turn",
    );
    serde_json::to_value(&job).unwrap()
}

/// Every path at which `a` and `b` differ, as `a.b.0.c`.
fn diff(a: &Value, b: &Value, at: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                diff(
                    x.get(k).unwrap_or(&Value::Null),
                    y.get(k).unwrap_or(&Value::Null),
                    &format!("{at}.{k}"),
                    out,
                );
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                diff(p, q, &format!("{at}.{i}"), out);
            }
        }
        _ if a != b => out.push(at.to_string()),
        _ => {}
    }
}

#[test]
fn with_only_devjob_cloud_the_job_is_byte_for_byte_todays() {
    // Built by the bridge before pools existed (origin/main at c1334dd), from the same inputs.
    let golden: Value = serde_json::from_str(include_str!("main_job.json")).unwrap();
    let p = CloudPools::from_toml(None, HOME);
    assert_eq!(job_of(&p.pools[0].settings), golden);
}

#[test]
fn pool_b_s_job_differs_from_main_s_only_in_namespace_and_secret() {
    let p = parse(&pool_b("").replace("secret = \"jesse-dev-agent-keys\"", "secret = \"keys-b\""));
    let (main, b) = (job_of(&p.pools[0].settings), job_of(&p.pools[1].settings));
    assert_eq!(b["metadata"]["namespace"], "jesse-dev-b");
    let envfrom = &b["spec"]["template"]["spec"]["containers"][0]["envFrom"];
    assert_eq!(envfrom, &json!([{ "secretRef": { "name": "keys-b" } }]));
    let mut d = Vec::new();
    diff(&main, &b, "", &mut d);
    assert_eq!(
        d,
        [
            ".metadata.namespace",
            ".spec.template.spec.containers.0.envFrom.0.secretRef.name"
        ]
    );
}

// ---- PLACEMENT -----------------------------------------------------------------------------

fn load(free: usize, held: bool, under_cap: bool) -> PoolLoad {
    PoolLoad {
        free,
        held,
        under_cap,
        reserved: false,
    }
}

#[test]
fn a_queued_run_goes_to_the_eligible_pool_with_the_most_free_slots_ties_in_config_order() {
    // main has 1 free, b 2, c 2: b, then c (config order), then main.
    assert_eq!(
        placement_order(&[
            load(1, false, true),
            load(2, false, true),
            load(2, false, true)
        ]),
        [1, 2, 0]
    );
    // A held pool and one over its cap are not eligible, nor is a full one.
    assert_eq!(
        placement_order(&[
            load(3, true, true),
            load(1, false, true),
            load(5, false, false)
        ]),
        [1]
    );
    assert_eq!(
        placement_order(&[load(0, false, true), load(1, false, true)]),
        [1]
    );
    // None eligible: the run stays queued.
    assert!(placement_order(&[load(0, false, true), load(2, true, true)]).is_empty());
    // One pool: today's rule, a free slot.
    assert_eq!(placement_order(&[load(1, false, true)]), [0]);
}

/// A pool with `free` slots, eligible, `land_rounds_only` (DJ74).
fn reserved(free: usize) -> PoolLoad {
    PoolLoad {
        reserved: true,
        ..load(free, false, true)
    }
}

#[test]
fn a_reserved_pool_with_a_free_slot_is_offered_first_so_a_round_lands_there() {
    // main has 2 free, r (reserved) 1: r first, though main has more free slots. A new run
    // passes r over ([`crate::hostrun::HostRuns::take_for_cloud_in`]) and goes to main.
    assert_eq!(
        placement_order(&[load(2, false, true), reserved(1)]),
        [1, 0]
    );
    // Several reserved pools: in config order, ahead of the rest by free slots.
    assert_eq!(
        placement_order(&[
            load(1, false, true),
            reserved(1),
            load(3, false, true),
            reserved(2)
        ]),
        [1, 3, 2, 0]
    );
    // A full, held or capped reserved pool is offered nothing, as any pool.
    assert_eq!(placement_order(&[load(1, false, true), reserved(0)]), [0]);
    let held = PoolLoad {
        held: true,
        ..reserved(1)
    };
    assert_eq!(placement_order(&[load(1, false, true), held]), [0]);
    assert_eq!(drain_order(&[load(1, false, true), held]), [0, 1]);
}

#[test]
fn land_rounds_only_is_a_pool_s_own_key_and_absent_changes_nothing() {
    // Absent: false everywhere, and every setting is what it was.
    let plain = parse(&pool_b(""));
    assert!(plain.pools.iter().all(|p| !p.settings.land_rounds_only));
    // Set on b: b alone, and a later pool does not inherit it.
    let p = parse(&format!(
        "{}land_rounds_only = true\n\n[cloud.pools.c]\nnamespace = \"jesse-dev-c\"\n",
        pool_b("")
    ));
    assert!(!p.pools[0].settings.land_rounds_only);
    assert!(p.pools[1].settings.land_rounds_only);
    assert!(!p.pools[2].settings.land_rounds_only);
    let mut same = p.pools[1].settings.clone();
    same.land_rounds_only = false;
    assert_eq!(same, plain.pools[1].settings, "nothing else about b moves");
    assert!(
        p.structure_problems().is_empty(),
        "{:?}",
        p.structure_problems()
    );
    // `false` is the same as absent.
    let off = parse(&pool_b("land_rounds_only = false\n"));
    assert_eq!(off, plain);
    // On [devjob.cloud] itself it is refused: pool main takes every new run.
    let base = parse(&format!("{BASE}land_rounds_only = true\n"));
    assert!(
        has(
            &base.structure_problems(),
            "[devjob.cloud] land_rounds_only"
        ),
        "{:?}",
        base.structure_problems()
    );
}

// ---- THE CLAUDE MODEL (DJ72) ---------------------------------------------------------------

fn env_of(job: &Value, name: &str) -> String {
    job["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .and_then(|e| e["value"].as_str())
        .unwrap_or_else(|| panic!("no {name} env"))
        .to_string()
}

#[test]
fn a_claude_job_with_no_model_gets_opus_or_the_base_table_s_model() {
    // No key at all: Opus, never the account's default.
    let none = CloudPools::from_toml(None, HOME);
    assert_eq!(none.main().model, "opus");
    assert_eq!(env_of(&job_of(none.main()), "MODEL"), "opus");
    let p = parse(BASE);
    assert_eq!(env_of(&job_of(p.main()), "MODEL"), "opus");
    // The base table names one: every Claude Job without its own model gets it.
    let set = parse(&format!("{BASE}model = \"claude-opus-5-5\"\n"));
    assert_eq!(set.main().model, "claude-opus-5-5");
    assert_eq!(env_of(&job_of(set.main()), "MODEL"), "claude-opus-5-5");
    // Kept as written, less its surrounding space.
    let spaced = parse(&format!("{BASE}model = \" claude-opus-5-5 \"\n"));
    assert_eq!(spaced.main().model, "claude-opus-5-5");
}

#[test]
fn a_pool_table_s_model_overrides_the_base_for_that_pool_only() {
    let p = parse(&format!(
        "{BASE}model = \"claude-opus-5-5\"\n\n[cloud.pools.b]\nnamespace = \"jesse-dev-b\"\n\
         secret = \"keys-b\"\nmodel = \"claude-sonnet-5-5\"\n\n[cloud.pools.c]\n\
         namespace = \"jesse-dev-c\"\nsecret = \"keys-c\"\n"
    ));
    assert_eq!(names(&p), ["main", "b", "c"]);
    let model = |i: usize| env_of(&job_of(&p.pools[i].settings), "MODEL");
    assert_eq!(model(0), "claude-opus-5-5");
    assert_eq!(model(1), "claude-sonnet-5-5", "pool b's own");
    assert_eq!(model(2), "claude-opus-5-5", "pool c inherits the base's");
    assert!(
        p.structure_problems().is_empty(),
        "a pool may name its own model: {:?}",
        p.structure_problems()
    );
}

#[test]
fn an_empty_model_refuses_to_boot_naming_its_table() {
    for empty in ["\"\"", "\"   \""] {
        let base = parse(&format!("{BASE}model = {empty}\n"));
        let all = base.problems(true);
        assert!(
            has(&all, "[devjob.cloud] model must name a model"),
            "{empty}: {all:?}"
        );
        let pool = parse(&pool_b(&format!("model = {empty}\n")));
        let all = pool.problems(true);
        assert!(
            has(&all, "[devjob.cloud.pools.b] model must name a model"),
            "{empty}: {all:?}"
        );
        assert!(!has(&all, "[devjob.cloud] model"), "{empty}: {all:?}");
    }
    // A named model is no problem.
    let ok = parse(&format!("{BASE}model = \"claude-opus-5-5\"\n"));
    assert!(!has(&ok.problems(true), "model must name"));
}

#[test]
fn devjob_cloud_model_parses_in_the_bridge_toml() {
    let text = "[devjob]\nenabled = true\n\n[devjob.cloud]\nenabled = true\n\
                model = \"claude-opus-5-5\"\n\n[devjob.cloud.pools.b]\nmodel = \"opus\"\n";
    #[derive(serde::Deserialize)]
    struct File {
        devjob: DevJobToml,
    }
    let f: File = toml::from_str(text).expect("[devjob.cloud] model parses");
    let p = CloudPools::from_toml(f.devjob.cloud, HOME);
    assert_eq!(p.main().model, "claude-opus-5-5");
    assert_eq!(p.pools[1].settings.model, "opus");
}

#[test]
fn only_a_claude_job_without_its_own_model_gets_the_pool_s() {
    let s = parse(&format!("{BASE}model = \"claude-opus-5-5\"\n"))
        .main()
        .clone();
    let extras = job_extras(&s, "DJ72", MergeDecision::No, None, None);
    assert_eq!(extras.claude_model, "claude-opus-5-5");
    let mut own = spec();
    own.model = Some("claude-haiku-5-5".into());
    assert_eq!(
        cloud_job_model(&own, &extras.claude_model).as_deref(),
        Some("claude-haiku-5-5"),
        "the run's own model wins"
    );
    assert_eq!(
        cloud_job_model(&spec(), &extras.claude_model).as_deref(),
        Some("claude-opus-5-5")
    );
    for agent in [Agent::Codex, Agent::Kimi, Agent::Gemini] {
        let mut other = spec();
        other.agent = agent;
        assert_eq!(
            cloud_job_model(&other, "claude-opus-5-5"),
            None,
            "{agent:?}"
        );
        other.model = Some("gemini-x".into());
        assert_eq!(
            cloud_job_model(&other, "claude-opus-5-5").as_deref(),
            Some("gemini-x"),
            "{agent:?}: its own, as today"
        );
    }
}

#[test]
fn a_model_is_held_to_the_bounds_a_start_s_own_model_is() {
    let long = "a".repeat(201);
    for bad in ["claude opus", "op\\tus", "opus;rm", long.as_str()] {
        let p = parse(&format!("{BASE}model = \"{bad}\"\n"));
        assert!(
            has(&p.problems(true), "[devjob.cloud] model")
                && has(&p.problems(true), "is not a model id"),
            "{bad}: {:?}",
            p.problems(true)
        );
        let pool = parse(&pool_b(&format!("model = \"{bad}\"\n")));
        assert!(
            has(&pool.problems(true), "[devjob.cloud.pools.b] model"),
            "{bad}: {:?}",
            pool.problems(true)
        );
    }
    for good in [
        "opus",
        "claude-opus-5-5",
        "anthropic/claude-opus-5-5@x:1",
        &"a".repeat(200),
    ] {
        let p = parse(&format!("{BASE}model = \"{good}\"\n"));
        assert!(
            !has(&p.problems(true), "model"),
            "{good}: {:?}",
            p.problems(true)
        );
    }
}
