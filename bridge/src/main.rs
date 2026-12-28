//! Jesse Bridge binary — wiring only. All logic lives in the `jesse_bridge`
//! library crate (see `lib.rs` and its modules); `main` just reads the config,
//! enforces the startup invariants, prints the pairing QR, and serves the router.

use std::path::Path;

use jesse_bridge::{
    app, binary_exists, bind_broker, build_apns, detect_binary_drift,
    detect_unresolved_mcp_servers, diet_logs_dir, diet_today_path, env_string, env_truthy,
    export_mcp_server_env, harness_bin_env, harness_default_bin, harnesses_in_use, is_bind_allowed,
    load_local_models, manual_pairing_lines, open_inbound_staging, pairing_payload, probe_house,
    prune_direct_state, qr_env_tristate, search_scale, sentinel_advert, serve_broker,
    settings_permission_drift, shadowing_direct_mcp_grants, show_qr_opt_in, show_token_opt_in,
    spawn_diet_mirror, spawn_eviction_task, spawn_healthdb_migrations, spawn_scheduler,
    spawn_session_gc_task, start_health_prober, validate_healthdb, validate_house,
    validate_housedb, validate_model_config, validate_today_brief_mcp, validate_vaultqa_mcp,
    AppState, Config, ConfigError, HealthDb, QrArt, Runner, TokenVisibility, BINARY_DRIFT,
    CONTAINMENT_RECORDS, DIRECT_ID, INBOUND_DIR_NAME, SEARCH_SCALE, SETTINGS_DRIFT,
    SHADOWING_GRANTS, UNRESOLVED_MCP,
};

#[tokio::main]
async fn main() {
    // THE OPEN FILES LIMIT, raised FIRST: before any listener is bound, any child spawned or any
    // turn admitted, every one of which costs descriptors, and a gateway-on turn costs over a
    // hundred. launchd's default soft limit of 256 is two turns. ADVISORY, never fatal: a bridge
    // that cannot raise it serves at the limit it was given, and says so. See `nofile`.
    raise_open_files_limit();

    // BEFORE any child spawns: republish the plist's `JESSE_*` credentials under the names
    // the MCP servers read, and supply their non-secret settings. Both harnesses depend on
    // this having already run — Claude Code because its subprocesses inherit this
    // environment, Codex because `env_vars` can only forward a variable that exists here.
    export_mcp_server_env();

    let mut cfg = Config::from_env();

    if cfg.token.is_empty() {
        eprintln!("JESSE_TOKEN is not set — refusing to start.");
        std::process::exit(1);
    }
    if !Path::new(&cfg.vault).is_dir() {
        eprintln!("Vault not found: {} — set JESSE_VAULT.", cfg.vault);
        std::process::exit(1);
    }
    if !binary_exists(&cfg.claude_bin) {
        eprintln!(
            "claude binary not found: {} — set JESSE_CLAUDE_BIN.",
            cfg.claude_bin
        );
        std::process::exit(1);
    }
    // THE STARTUP GATE: config cannot grant what containment has not proven.
    //
    // Every rejection here is fatal and names the model it belongs to. It runs BEFORE the
    // socket opens and before any child can be spawned, because the failure it prevents is
    // a bridge that serves turns at a posture the committed containment record never
    // probed. A silently-ignored key would be a silent security downgrade, so nothing here
    // warns and continues. See `levelgate`.
    let declared = load_local_models(&cfg.home);
    let mut errors = validate_model_config(&cfg, &declared, CONTAINMENT_RECORDS);
    // The brief child's MCP set joins the same gate. Unlike the main turn's override it is
    // refused rather than honoured, because that child runs unattended and can close the
    // owner's items — see `validate_today_brief_mcp`.
    errors.extend(validate_today_brief_mcp(&cfg, CONTAINMENT_RECORDS));
    // …and so does the vault-QA child's, which was a free-form PATH until 0.145.0 and is now a
    // set name for the reason a path can never be gated: the gate cannot read the file, and
    // the child can. It is NOT held to a passing row — see `validate_vaultqa_mcp` for why the
    // two children are treated differently on purpose.
    errors.extend(validate_vaultqa_mcp(&cfg));
    // …and the `[house]` table: present means it must be usable. A token file with the wrong
    // mode or owner is refused here rather than read anyway. Absent is the default and fine.
    errors.extend(validate_house(&cfg));
    // …and the `[healthdb]` table, the same way: a URL file open to group or other, or a
    // missing CA, refuses the boot by name. Absent is the default and fine.
    errors.extend(validate_healthdb(&cfg));
    // …and `[housedb]`: a URL file open to group or other, or a missing CA, stops the bridge.
    errors.extend(validate_housedb(&cfg));
    // …and the tool gateway: when `[gateway] enabled`, its stub must exist and every
    // `[mcp.<name>]` override must resolve. Off is the default and checks nothing.
    errors.extend(jesse_bridge::gateway::validate_gateway(&cfg));
    // …and `[devjob]`: on, it needs the gateway (the kubeconfig must stay in this process), a
    // kubeconfig it can read and an image pinned by digest. Off is the default and checks nothing.
    errors.extend(jesse_bridge::devjob::validate_devjob(&cfg));
    errors.extend(jesse_bridge::hostrun::validate_hostrun(&cfg));
    // …and `[alerts]`: enabled, its token file must be the bridge's own at 0600, and its runs
    // need `[hostrun]` unless it is a dry run. Off is the default and checks nothing.
    errors.extend(jesse_bridge::alerts::validate_alerts(&cfg));
    // The `[concurrency]` table joins the SAME gate. A misspelled model id there is refused by
    // name rather than silently ignored — a config surface that quietly does nothing is the
    // failure mode this project keeps designing against.
    if let Err(slot_errors) = cfg.slot_plan() {
        errors.extend(slot_errors.into_iter().map(|message| ConfigError {
            model: None,
            message,
        }));
    }
    // The `[[schedule]]` table joins the same gate for the TWO problems that make an
    // operator's intent unknowable rather than merely wrong: two entries sharing an `id`
    // (which one is "nightly"?) and a cycle in the `after` graph (which link runs first?).
    // Every OTHER scheduler misconfiguration is deliberately not here — it disables that
    // one entry, logs it by name, and leaves the rest of the schedule running (see
    // `spawn_scheduler`), because a bad job must never take the service down.
    errors.extend(cfg.schedule.fatal.iter().map(|message| ConfigError {
        model: None,
        message: message.clone(),
    }));
    if !errors.is_empty() {
        eprintln!(
            "jesse-bridge: refusing to start — {} configuration problem(s):",
            errors.len()
        );
        for e in &errors {
            eprintln!("  - {e}");
        }
        std::process::exit(1);
    }
    // ADVISORY, never fatal: is each harness's live agent binary the one its record was taken
    // with? A self-updating CLI must not be able to block boot (see `detect_binary_drift`),
    // but a record silently describing a binary nobody is running is exactly the quiet
    // staleness this project cannot afford. So: warn loudly, serve anyway, and report it on
    // `/health` so it is visible without reading logs.
    let drift = detect_binary_drift(&cfg, CONTAINMENT_RECORDS);
    for d in &drift {
        eprintln!(
            "jesse-bridge: WARNING — containment record for harness '{}' was taken against \
             {}, but the installed binary is {}. The record still gates startup, but it now \
             describes a binary that is not running. Re-run the containment battery and \
             commit the record: cargo run --features=containment-probe --bin \
             containment-probe -- --write --harness {}",
            d.harness, d.recorded, d.live, d.harness
        );
    }
    let _ = BINARY_DRIFT.set(drift);

    // The one settings scope the child still loads. `local` is excluded by
    // `--setting-sources user,project`; `project` is kept for the vault's hooks, so a
    // permission entry appearing THERE is the remaining way to grant a tool the record
    // cannot see. Advisory and loud — never silent. See `settings_permission_drift`.
    let settings_grants = settings_permission_drift(&cfg);
    if !settings_grants.is_empty() {
        eprintln!(
            "jesse-bridge: WARNING — {} permission entr(ies) in {}/.claude/settings.json are \
             granted to every turn but are NOT in the containment record and NOT checked by \
             the startup gate. Move them to DEFAULT_ALLOWED_TOOLS (and re-run the battery), \
             or delete them:",
            settings_grants.len(),
            cfg.vault
        );
        for g in &settings_grants {
            eprintln!("    {g}");
        }
    }
    let _ = SETTINGS_DRIFT.set(settings_grants);

    // ADVISORY, never fatal: the house model, from the bridge's OWN HTTP client, in the
    // background. A server that is down, or a CA or token that is wrong, is said once here
    // rather than discovered by the first turn that needs it. See `probe_house`.
    if let Some(house) = cfg.house.ready().cloned() {
        tokio::spawn(async move {
            match probe_house(&house).await {
                Ok(server) => eprintln!(
                    "jesse-bridge: house model reachable at {} ({server})",
                    house.url
                ),
                Err(e) => eprintln!(
                    "jesse-bridge: WARNING — the house model at {} did not answer an MCP \
                     initialize from the bridge: {e}. Turns still register the server; check \
                     the server, the token in {}, and `ca_file` (the bridge's own client \
                     verifies the internal CA only through it).",
                    house.url,
                    house.token_file.display()
                ),
            }
        });
    }
    // Whether `direct` turns get the house grant, said once. A refused table never gets here
    // (the startup gate stops on it), so the two cases are a ready table and no table.
    if cfg
        .model_registry
        .models
        .iter()
        .any(|m| m.harness == DIRECT_ID && m.configured)
    {
        match cfg.house.ready() {
            Some(h) => eprintln!(
                "jesse-bridge: direct turns connect the house model at {} over HTTP (reads at \
                 read, writes at write)",
                h.url
            ),
            None => eprintln!(
                "jesse-bridge: direct turns get no house grant: this deployment has no [house] \
                 table"
            ),
        }
    }

    // ADVISORY, never fatal: does every stdio server in the config a child is actually
    // spawned with have a binary the child can execute?
    //
    // The commands are BARE NAMES resolved from the child's `PATH`, and a name that does not
    // resolve fails in the quietest way this service has: the bridge starts, `/health` is
    // green, every other server works, and the child registers ZERO TOOLS for that one on
    // every turn with no error written anywhere. That is not hypothetical — `jesse-places-mcp`
    // shipped in the config and not on the host in 0.100.0 and cost a capability for a day.
    //
    // NOT fatal, deliberately: a bridge that will not start is worse than a bridge missing one
    // server, and the refuse-to-boot decision belongs to the startup gate above, which owns
    // the security posture. This one owns visibility — a line per server here, the same set on
    // `/health`, and a sentinel deploy that rolls back rather than reporting success.
    //
    // The child inherits this process's environment unchanged, so this process's `PATH` IS
    // the child's; it is passed explicitly rather than read inside the check so that the
    // check keeps naming whose `PATH` it means.
    let child_path = std::env::var("PATH").unwrap_or_default();
    let unresolved = detect_unresolved_mcp_servers(&cfg, &child_path);
    for m in &unresolved {
        eprintln!(
            "jesse-bridge: ERROR — MCP server '{}' in the '{}' child config runs the command \
             '{}', which does not resolve to an executable on the child's PATH ({child_path}). \
             Every turn on that harness will register NO TOOLS for '{}'. Install the binary \
             (for this repository's own servers, that is what a sentinel deploy does — see \
             bridge/deploy-bins.toml).",
            m.server, m.harness, m.command, m.server
        );
    }
    let _ = UNRESOLVED_MCP.set(unresolved);

    // THE INBOUND STAGING DIRECTORY, opened and SWEPT at boot.
    //
    // Opening it here rather than lazily on first use is what makes the retention promise
    // real. `.jesse-inbound/` holds documents fetched out of a mailbox or a chat thread —
    // tax records, medical results, contracts — and unlike the composer's per-request
    // scratch dir it has NO `Drop` guard, deliberately: a staged file must outlive its turn
    // so a follow-up question about the same invoice does not refetch it. The sweep is
    // therefore the only thing bounding it, and a sweep that ran only when something was
    // fetched would leave a bridge that has answered no document question in a week holding
    // a week-old bank statement.
    //
    // Two sweeps, not one: here at every boot, and inside `InboundStaging::stage` before
    // every write. Never on a timer, which stops bounding the directory the moment its task
    // dies.
    //
    // ADVISORY, never fatal. A staging directory that cannot be opened costs the inbound
    // capability for this run — the MCP server will say so, loudly, on the first fetch — and
    // must not cost the bridge its boot.
    match open_inbound_staging(&cfg) {
        Ok(staging) => {
            let removed = staging.sweep();
            if removed > 0 {
                // COUNT ONLY. Never a filename and never a byte of content: the whole point
                // of the directory's posture is that what passes through it is not recorded
                // anywhere else.
                eprintln!(
                    "jesse-bridge: swept {removed} expired staged document(s) from \
                     {INBOUND_DIR_NAME}"
                );
            }
        }
        Err(e) => eprintln!(
            "jesse-bridge: WARNING — could not open the inbound staging directory under the \
             vault ({e}). Fetching a document from a mailbox or a chat thread will fail on \
             this run, and it will fail loudly rather than answering without the document."
        ),
    }

    // ADVISORY, never fatal: has a `[[direct.mcp]]` grant opened a SECOND DOOR onto the vault?
    //
    // ONE BOUNDARY: the store. `[direct] qmd = true` puts qmd BEHIND it — every hit is opened
    // through the store, so an excluded or cold document is dropped before the model sees it.
    // A grant of the same server puts it BESIDE the store instead: `mcp__qmd__query` answers
    // from qmd's own index with no store filter, and where the collection covers this vault
    // that is a way to read what `exclude` and `cold_prefixes` exist to hide. It warns rather
    // than refuses because a same-named server over a genuinely different corpus is a
    // legitimate grant and nothing here can tell the two apart.
    let shadowing = shadowing_direct_mcp_grants(&cfg);
    for name in &shadowing {
        eprintln!(
            "jesse-bridge: WARNING — [[direct.mcp]] grants the server '{name}', whose tools \
             answer from their own index with NO STORE FILTER. If that index covers this \
             vault, they are a second way to read documents `exclude` and `cold_prefixes` \
             refuse, and the looser of the two boundaries is the real one. For fast search \
             over THIS vault use [direct] qmd = true, which puts the same index behind the \
             store. Keep the grant only if '{name}' serves a different corpus."
        );
    }
    let _ = SHADOWING_GRANTS.set(shadowing);

    // ADVISORY, never fatal: is the index this deployment searches its vault with the right
    // one for the size of that vault?
    //
    // D9's F4 is the reason this line exists. `GrepIndex` walks the store and stops after
    // `GREP_SCAN_LIMIT` documents, so on a vault past that count every direct search answers
    // from an arbitrary prefix of it — a document the owner knows is there is simply not
    // found — and the only sign is a sentence at the end of a result list. The fix is
    // `[direct] qmd = true` with a collection name, which needs a binary and a name only the
    // owner can supply, so this WARNS and serves rather than refusing to start.
    //
    // Measured once here, at startup, stat-only: `/jesse/models` reports the flag from this
    // value rather than walking the vault inside a request.
    if cfg
        .model_registry
        .models
        .iter()
        .any(|m| m.harness == DIRECT_ID)
    {
        let scale = search_scale(&cfg);
        if scale.degraded {
            eprintln!(
                "jesse-bridge: WARNING — direct turns will search this vault with the \
                 built-in grep index, and the vault is too large for it: {} documents, {} \
                 bytes. Grep stops after {} documents, so searches will answer from a \
                 prefix of the vault and quietly miss the rest. Set [direct] qmd = true and \
                 [direct] qmd_collection = \"<collection>\" to search with qmd instead.",
                scale.documents,
                scale.bytes,
                jesse_bridge::GREP_SCALE_DOCUMENTS,
            );
        }
        let _ = SEARCH_SCALE.set(scale);
    }

    // The DEPRECATED single-limit key, announced rather than silently applied. An operator who
    // set it to 1 on purpose gets a global ceiling of 1, which is exactly the pre-0.60.0
    // behavior — but they are told, because the key they set no longer means what it did.
    if let Some(n) = cfg.concurrency.legacy_max_concurrency {
        eprintln!(
            "jesse-bridge: NOTE — JESSE_MAX_CONCURRENCY is deprecated. Its value ({n}) is being \
             used as the GLOBAL CEILING on turns in flight across all models. Per-model slots \
             now come from the [concurrency] table (or JESSE_MODEL_<ID>_CONCURRENCY); set \
             [concurrency].total or JESSE_MAX_TURNS to name the ceiling directly."
        );
    }

    // One binary check per harness some configured model actually references. A config full
    // of Codex models must not demand a Claude binary for the models it does not have — and
    // the ambient default keeps `claude-code` in the list regardless.
    //
    // A HARNESS THAT SPAWNS NOTHING IS SKIPPED, and the skip is asked of `runner()` rather
    // than inferred from a missing binary name. Those are two different facts and only one of
    // them is safe to act on: "this harness names no binary" was, until the third harness,
    // only ever true of an id nobody could construct, so exiting was right. It is now also
    // true of `direct`, which answers turns in this process and has nothing on `PATH` whose
    // absence could matter. Refusing to boot over it would take the bridge down for a
    // correctly configured deployment.
    //
    // The check is kept STRICT for a spawned harness with no binary name: that is still a
    // build that registered a harness it cannot run, and starting would mean failing every
    // turn on it instead.
    for id in harnesses_in_use(&cfg) {
        if cfg
            .harnesses
            .get(&id)
            .is_some_and(|h| matches!(h.runner(), Runner::InProcess(_)))
        {
            continue;
        }
        let bin = harness_bin_env(&id)
            .and_then(env_string)
            .or_else(|| harness_default_bin(&id).map(str::to_string));
        match bin {
            Some(bin) if binary_exists(&bin) => {}
            Some(bin) => {
                eprintln!(
                    "jesse-bridge: harness '{id}' binary not found: {bin} — set {}.",
                    harness_bin_env(&id).unwrap_or("its binary path variable")
                );
                std::process::exit(1);
            }
            None => {
                eprintln!(
                    "jesse-bridge: harness '{id}' spawns a child but names no binary — this \
                     build registered a harness it cannot run."
                );
                std::process::exit(1);
            }
        }
    }

    // If a custom attachment scratch base is set, it must already exist — fail
    // fast rather than surfacing a write error on the first attachment turn.
    if let Some(dir) = &cfg.scratch_dir {
        if !Path::new(dir).is_dir() {
            eprintln!("JESSE_SCRATCH_DIR is not a directory: {dir}");
            std::process::exit(1);
        }
    }

    // Refuse an unsafe bind (C2) before opening a socket. Only loopback or
    // CGNAT/tailnet space is allowed unless JESSE_ALLOW_PUBLIC_BIND is set.
    let allow_public = env_truthy("JESSE_ALLOW_PUBLIC_BIND");
    if !is_bind_allowed(&cfg.bind, allow_public) {
        eprintln!(
            "Refusing to bind {}: not a loopback or tailnet/CGNAT (100.64.0.0/10) \
             address. This would expose the bridge on an untrusted network. Set \
             JESSE_BIND to a safe address, or JESSE_ALLOW_PUBLIC_BIND=1 to override.",
            cfg.bind
        );
        std::process::exit(1);
    }

    // CODING AGENTS ON THE CLUSTER. The client is built from the kubeconfig here, in this process,
    // and registered as the gateway's `devjob` in-process server BEFORE the gateway is first built
    // (it copies the registry then). Building the client connects to nothing, so a cluster that is
    // down costs the runs, never the boot; a kubeconfig that configures no client refuses it.
    // NO AI ATTRIBUTION: the git hooks and the Claude Code settings every child is pointed at,
    // rewritten from this binary at every start, before anything can spawn. A bridge that
    // cannot write them does not start: a child pointed at a missing hooks directory would run
    // no hook at all, its repository's own included.
    if let Some(dir) = cfg.state_dir.as_deref() {
        match jesse_bridge::attribution::install(Path::new(dir)) {
            Ok(hooks) => {
                eprintln!("jesse-bridge: attribution hooks at {}", hooks.display());
                jesse_bridge::attribution::set_global(hooks);
            }
            Err(e) => {
                eprintln!(
                    "jesse-bridge: refusing to start — could not write the attribution hooks \
                     under {dir}: {e}"
                );
                std::process::exit(1);
            }
        }
    }

    let devjobs = if cfg.devjob.enabled {
        match jesse_bridge::devjob::DevJobs::connect(cfg.devjob.clone()).await {
            Ok(d) => {
                let d = std::sync::Arc::new(d);
                cfg.gateway
                    .in_process
                    .0
                    .insert(jesse_bridge::devjob::DEVJOB_SERVER.to_string(), d.clone());
                let _ = cfg.devjob.service.0.set(d.clone());
                eprintln!(
                    "jesse-bridge: devjob ON (namespace {}, image {}, at most {} at once)",
                    cfg.devjob.namespace, cfg.devjob.image, cfg.devjob.max_concurrent
                );
                // THE CLOUD HOST: dev jobs on kc1's burst workers, `host: "cloud"`. Its own
                // client, namespace and watcher, started with the home cluster's.
                if cfg.devjob.cloud.enabled {
                    match jesse_bridge::devjob::DevJobs::connect_cloud(&cfg.devjob).await {
                        Ok(c) => {
                            d.attach_cloud(std::sync::Arc::new(c));
                            // DJ61: a config that still names `image` boots, says once
                            // that it is ignored, and runs what the image channel chooses.
                            for w in cfg.devjob.cloud_pools.warnings() {
                                eprintln!("jesse-bridge: WARNING devjob cloud: {w}");
                            }
                            let image_of = |s: &jesse_bridge::devjob::cloud::CloudSettings| match &s
                                .image_pin
                            {
                                Some(p) => format!("pinned {p}"),
                                None if s.image_auto => format!(
                                    "the newest smoke tested {} build, polled every {} min",
                                    s.image_repository, s.image_poll_minutes
                                ),
                                None => format!(
                                    "the image channel's current {} build, not polled",
                                    s.image_repository
                                ),
                            };
                            eprintln!(
                                "jesse-bridge: devjob cloud ON (namespace {}, image {}, at most {} at once, cap {:.2} EUR a day)",
                                cfg.devjob.cloud.namespace,
                                image_of(&cfg.devjob.cloud),
                                cfg.devjob.cloud.max_concurrent,
                                cfg.devjob.cloud.daily_cost_cap_eur
                            );
                            for p in cfg.devjob.cloud_pools.pools.iter().skip(1) {
                                eprintln!(
                                    "jesse-bridge: devjob cloud pool {} ON (namespace {}, Secret {}, image {}, at most {} at once, cap {:.2} EUR a day)",
                                    p.name,
                                    p.settings.namespace,
                                    p.settings.secret,
                                    image_of(&p.settings),
                                    p.settings.max_concurrent,
                                    p.settings.daily_cost_cap_eur
                                );
                            }
                        }
                        Err(e) => {
                            eprintln!("jesse-bridge: refusing to start — [devjob.cloud]: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                Some(d)
            }
            Err(e) => {
                eprintln!("jesse-bridge: refusing to start — [devjob]: {e}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    // CODING AGENTS ON THE STUDIO. All their state is on disk under `[hostrun] root`; the
    // service is built here and registered beside the devjob server, so `devjob_start` can take
    // `host: "studio"`. Runs are launchd jobs of their own and outlive this process.
    let hostruns = if cfg.hostrun.enabled {
        let h = std::sync::Arc::new(jesse_bridge::hostrun::HostRuns::production(
            cfg.hostrun.clone(),
            jesse_bridge::notes_root(&cfg),
        ));
        let _ = cfg.hostrun.service.0.set(h.clone());
        if let Some(d) = &devjobs {
            d.attach_studio(h.clone());
        }
        eprintln!(
            "jesse-bridge: hostrun ON (root {}, at most {} at once, {} per repository, no clock)",
            cfg.hostrun.root.display(),
            cfg.hostrun.max_concurrent,
            cfg.hostrun.max_per_repo
        );
        Some(h)
    } else {
        None
    };

    let addr = format!("{}:{}", cfg.bind, cfg.port);
    let mut state = AppState::new(cfg);
    // Install the APNs client if push is configured (JESSE_APNS_* set and the key
    // loads). `None` leaves every push path a no-op — the bridge behaves exactly
    // as it did before. `build_apns` logs whether push is enabled or why it isn't.
    state.apns = build_apns();
    // The dev-job watcher: a background task owned by no turn. It reports every run that finished
    // while the bridge was down, recomputes the queue from the cluster, and then follows each run.
    if let Some(d) = &devjobs {
        d.attach(jesse_bridge::devjob::ReportSink {
            notes_root: jesse_bridge::notes_root(&state.cfg),
            broker: state.broker.clone(),
            notifier: Some(std::sync::Arc::new(jesse_bridge::devjob::AppNotifier::of(
                &state,
            ))),
        });
        d.spawn_watcher();
    }
    // The Studio run watcher: reconciles at once, reports every round that finished while the
    // bridge was down, then follows each run.
    if let Some(h) = &hostruns {
        h.attach(jesse_bridge::hostrun::RunSink {
            broker: state.broker.clone(),
            notifier: Some(std::sync::Arc::new(jesse_bridge::devjob::AppNotifier::of(
                &state,
            ))),
            turns: Some(std::sync::Arc::new(jesse_bridge::hostrun::AppTurns {
                st: state.clone(),
            })),
        });
        // Who reviews a reviewed run, or a run `devjob_review` names: any registry model,
        // through the harness its entry names, read only.
        h.attach_reviewer(std::sync::Arc::new(jesse_bridge::hostrun::AppReviewer {
            st: state.clone(),
        }));
        // Pacing: the Studio's own Claude login is read through the usage store. The cloud
        // agent's token lives in a cluster Secret this bridge never reads, so the cloud's
        // account has no reader and is not paced.
        h.set_pace_settings(state.cfg.devjob.pace);
        // Who authors a Studio run besides Claude ([`jesse_bridge::hostrun::author`]): Codex on
        // the bridge's Codex login, Kimi on Fireworks with its own key, and while Claude is
        // held, the overflow agents in order.
        h.set_overflow_agents(state.cfg.devjob.overflow());
        // Whose runs get the standing review and merge paragraph, on both hosts.
        h.set_workflow_repos(state.cfg.devjob.workflow_repos.clone());
        // A land round's agent time limit, on both hosts (DJ76).
        h.set_land_round_agent_minutes(state.cfg.devjob.land_round_agent_minutes);
        // Whether a red `main` holds runs at CI rather than burning their rounds (DJ77).
        h.set_main_red_hold(state.cfg.devjob.main_red_hold);
        // Where a broken main is spotted early, merged past, and its fix goes first (DJ87).
        h.set_main_red_repos(state.cfg.devjob.main_red_repos.clone());
        h.set_main_red_merge(state.cfg.devjob.main_red_merge);
        h.set_main_red_ci_pause(state.cfg.devjob.main_red_ci_pause);
        // How often a running round is told to merge its moved base (DJ81).
        h.set_merge_base_every_hours(state.cfg.devjob.merge_base_every_hours);
        // And which never merge, whatever a run asked: the same deny list as the cloud's.
        h.set_merge_deny(state.cfg.devjob.cloud.merge_deny.clone());
        // And while Claude is held in the cloud, the cloud's own overflow agents (default the
        // Studio's), on the cluster's credentials, passed over for a while after one fails.
        h.set_cloud_overflow(
            state
                .cfg
                .devjob
                .cloud
                .overflow(&state.cfg.devjob.overflow_agents),
            state.cfg.devjob.cloud.credential_retry_minutes,
        );
        h.attach_authors(std::sync::Arc::new(
            jesse_bridge::hostrun::author::AppAuthors {
                cfg: state.cfg.clone(),
                claude: h
                    .settings
                    .claude_path()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| h.settings.claude.clone()),
            },
        ));
        h.attach_usage(
            jesse_bridge::hostrun::pace::PaceAccount::Studio,
            std::sync::Arc::new(jesse_bridge::hostrun::pace::StudioUsage {
                quota: state.quota.clone(),
                cfg: state.cfg.clone(),
            }),
        );
        // A run recorded before the bridge stored its merge decision gets one now, by the same
        // rules as a start, before the watcher or the server reads it.
        h.decide_old_merges();
        h.spawn_watcher();
    }
    // ALERTMANAGER'S WEBHOOK: each new firing alert starts one Studio run through the launcher
    // above, or with `dry_run` writes its prompt to the state directory instead.
    if let Some(a) = state.cfg.alerts.ready() {
        let notifier: std::sync::Arc<dyn jesse_bridge::devjob::Notifier> =
            std::sync::Arc::new(jesse_bridge::devjob::AppNotifier::of(&state));
        match jesse_bridge::alerts::AlertService::for_settings(a, hostruns.clone(), Some(notifier))
        {
            Some(svc) => {
                let _ = a.service.0.set(std::sync::Arc::new(svc));
                eprintln!(
                    "jesse-bridge: alerts ON ({}{}, repo {}, cooldown {} min, at most {} runs a day, \
                     min severity {})",
                    jesse_bridge::alerts::ROUTE,
                    if a.dry_run { ", DRY RUN" } else { "" },
                    a.policy.repo,
                    a.policy.cooldown_ms / 60_000,
                    a.policy.max_runs_per_day,
                    a.policy.min_severity.label()
                );
            }
            None => eprintln!("jesse-bridge: alerts OFF: no Studio runs to start"),
        }
    }
    // THE HEALTH ARCHIVE, only where `[healthdb]` is ready. The pool is LAZY, so a Postgres
    // that is down now costs nothing: the schema task retries in the background and the
    // ingest route answers `503 unavailable` until it connects. With no table, nothing here
    // runs: no pool, no task, no connection. The URL is never printed.
    if let Some(settings) = state.cfg.healthdb.ready().cloned() {
        let db = std::sync::Arc::new(HealthDb::connect_lazy(&settings));
        spawn_healthdb_migrations(db.clone());
        if settings.mirror_diet {
            spawn_diet_mirror(
                db.clone(),
                diet_logs_dir(&state.cfg),
                diet_today_path(&state.cfg),
            );
        }
        eprintln!(
            "jesse-bridge: health archive ON (URL from {}, diet mirror {})",
            settings.url_file.display(),
            if settings.mirror_diet { "on" } else { "off" }
        );
        state.healthdb = Some(db);
    }

    // RECORDED AUDIO: delete whatever a killed process left in custody, then say whether this
    // bridge transcribes. Runs live in memory, so anything under the intake root at boot is
    // abandoned by definition — the Studio-side half of "the bridge keeps the transcript,
    // never the audio". COUNT ONLY, never a name.
    let purged = state.speech.purge_abandoned();
    if purged > 0 {
        eprintln!("jesse-bridge: deleted {purged} abandoned recording(s) from the speech intake");
    }
    match state.speech.availability() {
        Ok(()) => eprintln!(
            "jesse-bridge: speech transcription ON — {} tier{}, models under {} (fetched on \
             first need)",
            state.speech.config.tier.label(),
            if state.speech.config.second_reading {
                " with a second reading"
            } else {
                ""
            },
            state
                .speech
                .config
                .models_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        ),
        Err(why) => eprintln!("jesse-bridge: speech transcription OFF — {why}"),
    }
    // Which engine reads a recording by default, and every hosted engine a run may choose.
    // A default that names an engine this bridge cannot use is said here, loudly, rather
    // than discovered on the first upload.
    if state.speech.availability().is_ok() {
        let hosted: Vec<String> = jesse_bridge::speech::http::hosted_targets(&state.cfg)
            .iter()
            .map(|t| t.engine_id())
            .collect();
        match jesse_bridge::speech::http::resolve_plan(&state.cfg, None, None) {
            Ok(plan) => eprintln!(
                "jesse-bridge: speech engine {} (audio leaves the Studio: {}); hosted engines \
                 armed: {}",
                plan.choice.label(),
                if plan.leaves_the_studio() {
                    "yes"
                } else {
                    "no"
                },
                if hosted.is_empty() {
                    "none".to_string()
                } else {
                    hosted.join(", ")
                },
            ),
            Err(e) => eprintln!(
                "jesse-bridge: WARNING — the configured speech engine cannot be used ({e}); \
                 every upload that does not name an engine is refused until it is fixed"
            ),
        }
    }

    // Pairing QR — scan it from the app's Settings to fill in host/port/token.
    // The advertised host defaults to the bound IP (reliably reachable on the
    // tailnet; the ts.net name can have DNS quirks). Override with
    // JESSE_ADVERTISE_HOST to force the MagicDNS name into the QR instead.
    //
    // The QR encodes the FULL bearer token, so it is TTY-gated: printed only when
    // stdout is a terminal (someone is there to scan it). When stdout is a pipe —
    // a container, launchd — stdout is the log stream, and every restart would
    // republish the token into whatever aggregation is attached. Force it back
    // with `--show-qr` or JESSE_SHOW_QR=1; pin it OFF with JESSE_SHOW_QR=0 (for a
    // PTY that is still log-collected — `docker run -t`, a pod's `tty: true`).
    let advertise_host =
        std::env::var("JESSE_ADVERTISE_HOST").unwrap_or_else(|_| state.cfg.bind.clone());
    // The SENTINEL's coordinates, when this deployment runs one (see `crate::sentinel`).
    // Read once, here, so the QR and the manual lines cannot disagree about whether there is
    // a second service to pair.
    let sentinel = sentinel_advert(&advertise_host);
    let args: Vec<String> = std::env::args().collect();
    let qr_env = qr_env_tristate(env_string("JESSE_SHOW_QR").as_deref());
    let show_qr = show_qr_opt_in(&args, qr_env, {
        use std::io::IsTerminal;
        std::io::stdout().is_terminal()
    });
    let mut qr = QrArt::Suppressed;
    if show_qr {
        let payload = pairing_payload(
            &advertise_host,
            state.cfg.port,
            &state.cfg.token,
            sentinel.as_ref(),
        );
        // Log-and-degrade like every other startup fallibility in this file
        // (build_apns, the broker bind): the QR is a convenience with its fallback
        // printed right below, and DataTooLong is reachable — JESSE_ADVERTISE_HOST
        // is operator-controlled and unbounded.
        match qrcode::QrCode::new(payload.as_bytes()) {
            Ok(code) => {
                let art = code
                    .render::<qrcode::render::unicode::Dense1x2>()
                    .quiet_zone(true)
                    .build();
                println!("{art}");
                qr = QrArt::Shown;
            }
            Err(e) => eprintln!(
                "jesse-bridge: WARNING — could not render the pairing QR ({e}); pair \
                 manually with the lines below. If JESSE_ADVERTISE_HOST is unusually \
                 long, shortening it may help."
            ),
        }
    } else if qr_env != Some(false) {
        // The gate's decision is auditable, and the recovery hint lives on STDERR —
        // never in the stdout pairing lines, which are exactly the log stream the
        // hint must not push the token into. Silent when the operator pinned the QR
        // off themselves: they already know.
        eprintln!(
            "jesse-bridge: pairing QR suppressed — stdout is not a terminal, so the QR \
             (which encodes the bearer token) would land in the log stream. Pass \
             --show-qr or set JESSE_SHOW_QR=1 to print it anyway; set JESSE_SHOW_QR=0 \
             to silence this note."
        );
    }
    // Print the manual-pairing fallback under the QR (or alone when the QR is
    // suppressed or failed to render). The plaintext token line is omitted by
    // default so the raw token stays out of scrollback / launchd logs; a shown QR
    // still encodes it. Opt in with `--show-token` or JESSE_SHOW_TOKEN=1.
    let show_token = show_token_opt_in(&args, env_truthy("JESSE_SHOW_TOKEN"));
    for line in manual_pairing_lines(
        &advertise_host,
        state.cfg.port,
        &state.cfg.token,
        if show_token {
            TokenVisibility::Shown
        } else {
            TokenVisibility::Hidden
        },
        qr,
        sentinel.as_ref(),
    ) {
        println!("{line}");
    }

    println!(
        "Jesse Bridge v{} → http://{addr}  (vault: {})",
        env!("CARGO_PKG_VERSION"),
        state.cfg.vault
    );
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("bind failed");
    // THE ARTIFACT STORE'S STARTUP PASS: one eviction before serving, then the usage
    // line. The line is here rather than only after an eviction because the number worth
    // watching is the one at boot — a store that has been growing for a month is visible
    // in the log the morning it matters, not the day it fills the disk.
    state.artifacts.evict();
    if state.artifacts.is_available() {
        let usage = state.artifacts.usage();
        eprintln!(
            "jesse-bridge: artifact store: {} file(s), {} MB (ttl {}d, high-water {} MB)",
            usage.files,
            usage.bytes / (1024 * 1024),
            state.cfg.artifact_ttl_days,
            state.cfg.artifact_store_max_bytes / (1024 * 1024),
        );
    }
    // Evict expired jobs on a periodic background task rather than on the request
    // hot path (H3), so a sweep's file unlinks never delay a turn.
    spawn_eviction_task(state.jobs.clone(), state.artifacts.clone());
    // THE DIRECT HARNESS'S TWO ON-DISK LEDGERS, pruned once at startup, beside the turn-timing
    // prune that already runs there. Both are no-ops on a deployment with no direct model —
    // the files do not exist — and both are best-effort: a prune that fails logs and the
    // bridge starts, because a bridge that will not boot over housekeeping is worse than one
    // holding a month of extra records.
    prune_direct_state(&state.cfg, &state.conversations);
    // THE ACTIVITY LEDGER'S 90-DAY RETENTION, at startup and then daily, and THE GATEWAY'S
    // leftover turn directories from a previous process, swept before any turn is admitted.
    if let Some(ledger) = jesse_bridge::activity::global(&state.cfg) {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
            loop {
                tick.tick().await;
                let n = ledger.prune(chrono::Local::now().date_naive());
                if n > 0 {
                    eprintln!("jesse-bridge: activity ledger: pruned {n} day file(s)");
                }
            }
        });
    }
    if let Some(dir) = state.cfg.state_dir.as_deref() {
        let n = jesse_bridge::gateway::Gateway::sweep(&jesse_bridge::gateway::gw_root(
            &state.cfg.gateway,
            Path::new(dir),
        ));
        if n > 0 {
            eprintln!("jesse-bridge: gateway: swept {n} leftover turn director(ies)");
        }
    }
    // THE GATEWAY: on or off, said once at boot. The TCP listener only when configured, which
    // the Studio never is in this step.
    match jesse_bridge::gateway::global(&state.cfg) {
        None => eprintln!("jesse-bridge: gateway: off"),
        Some(gw) => {
            eprintln!(
                "jesse-bridge: gateway: on (stub {})",
                jesse_bridge::gateway::stub_path(gw.settings())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            );
            if let Some(addr) = gw.settings().listen.clone() {
                match jesse_bridge::gateway::listen::serve_tcp(gw.clone(), &addr).await {
                    Ok((bound, _task)) => {
                        eprintln!("jesse-bridge: gateway: TCP listener on {bound}")
                    }
                    Err(e) => {
                        eprintln!("jesse-bridge: gateway: cannot bind {addr}: {e}");
                        std::process::exit(1);
                    }
                }
            }
        }
    }
    // Reclaim orphaned vault-project Claude Code sessions older than
    // JESSE_SESSION_TTL_DAYS on a background sweep (one run at startup, then
    // periodic). Scoped to the vault project only; an actively-resumed session
    // touches its mtime and is never reclaimed.
    spawn_session_gc_task(
        state.cfg.clone(),
        state.conversations.clone(),
        state.titles.clone(),
        state.flags.clone(),
    );
    // Health-probe each CONFIGURED non-ambient model on its interval so the apps only offer
    // models that are reachable right now. A no-op for an opus-only deploy (no targets), so
    // the health path is entirely absent there. Never blocks a turn (detached tasks); a
    // probe failure only demotes that model to unhealthy, never disturbs the bridge.
    start_health_prober(state.health.clone(), &state.cfg);
    // THE VAULT WRITE LOCK'S BROKER. Children's `PreToolUse` / `PostToolUse` hooks connect to
    // this socket to take and release per-file locks; the bridge holds them, and releases
    // every lock a turn holds when that turn's task ends (see `TurnLockRelease`).
    //
    // Bound in the STATE DIR, which is reachable by BOTH harnesses' hooks — a Codex child's
    // own sandbox cannot write there, but its hook subprocess is not sandboxed and can. That
    // measurement is what let this ship without widening `sandbox_workspace_write`.
    //
    // A bind failure DISARMS the lock rather than blocking boot, and that degradation is safe
    // because the slot plan is resolved independently: a write-level model whose harness
    // cannot lock is already capped at one slot, and with no helper or no socket no turn is
    // handed a `WriteLockChild` at all. The result is a bridge that behaves like 0.59.0.
    match (state.cfg.writelock_socket(), state.hook_helper.clone()) {
        (Some(path), Some(helper)) => match bind_broker(&path) {
            Ok(listener) => {
                println!(
                    "jesse-bridge: vault write lock armed — broker {} , helper {}",
                    path.display(),
                    helper.display()
                );
                tokio::spawn(serve_broker(listener, state.broker.clone()));
            }
            Err(e) => eprintln!(
                "jesse-bridge: WARNING — could not bind the write-lock broker at {} ({e}). \
                 Concurrent write-level turns are DISARMED; the bridge will serve them one at \
                 a time.",
                path.display()
            ),
        },
        (_, None) => eprintln!(
            "jesse-bridge: WARNING — the `jesse-hook` helper was not found beside this binary. \
             The vault write lock is DISARMED; write-level turns will not run concurrently."
        ),
        (None, _) => eprintln!(
            "jesse-bridge: WARNING — no state dir, so there is nowhere to put the write-lock \
             broker socket. The vault write lock is DISARMED."
        ),
    }
    // THE SCHEDULER'S TICK. Started last, once every other subsystem the turn path needs
    // is up, because a scheduled turn runs through exactly the same path a phone request
    // takes. A deploy with no `[[schedule]]` entries starts no task at all; entries that
    // failed validation are logged here, by name, and their neighbours still run.
    // THE BOOT LINE in the schedule ledger: which build started, and when. Written here,
    // past every gate that can still refuse to start, so a `started` line means it served.
    // Best effort: a failed write is logged and never stops the bridge.
    if let Err(e) = state
        .scheduler
        .state
        .bridge_started(jesse_bridge::activity::now_ms())
    {
        eprintln!("jesse-bridge: could not write the boot line to the schedule ledger: {e}");
    }
    spawn_scheduler(state.clone());
    // THE REMINDER TICKER, beside the scheduler: every 30 s it fires due reminders as pushes.
    // A notification, never a turn. See `remindersvc`.
    jesse_bridge::remindersvc::spawn_reminder_ticker(state.clone());
    // THE NIGHTLY STRANDS AUDIT, beside the scheduler and on its clock: once a day at 03:20
    // in the scheduler's zone (an away profile moves it), and at startup when today's file
    // is missing and the hour has passed. It writes one Inbox file and nothing else.
    jesse_bridge::strands::spawn_strands_audit(state.clone());
    jesse_bridge::strandticks::spawn_strand_ticks(state.clone());
    axum::serve(listener, app(state))
        .await
        .expect("server error");
}

/// Raise the soft open files limit and say what the bridge runs with, in one line; then warn
/// when that leaves room for fewer than `MIN_CONCURRENT_TURNS` gateway turns.
fn raise_open_files_limit() {
    use jesse_bridge::nofile::{self, label, MIN_CONCURRENT_TURNS, TURN_PEAK_FDS};
    let soft = match nofile::raise() {
        Ok((before, after)) => {
            eprintln!(
                "jesse-bridge: open files limit: soft {} → {} (hard {})",
                label(before.soft),
                label(after.soft),
                label(after.hard)
            );
            after.soft
        }
        Err(e) => {
            let now = nofile::current();
            eprintln!(
                "jesse-bridge: WARNING — could not raise the open files limit ({e}); serving at \
                 soft {} (hard {})",
                now.map_or("unknown".into(), |l| label(l.soft)),
                now.map_or("unknown".into(), |l| label(l.hard))
            );
            match now {
                Some(l) => l.soft,
                None => return,
            }
        }
    };
    let turns = nofile::turn_headroom(soft);
    if turns < MIN_CONCURRENT_TURNS {
        eprintln!(
            "jesse-bridge: WARNING — the open files limit ({}) has room for {turns} gateway \
             turn(s) of {TURN_PEAK_FDS} descriptors, fewer than {MIN_CONCURRENT_TURNS}. A turn \
             past it fails to bind its sockets or start its servers with EMFILE. Raise \
             SoftResourceLimits NumberOfFiles in the bridge's launchd plist.",
            label(soft)
        );
    }
}
