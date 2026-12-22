use super::*;
// The PAUSABLE clock, not the prelude's `std` one: every bound in this file is a deadline.
use tokio::time::Instant;

// ---- Loading the bridge ------------------------------------------------------------
//
// `launchctl kickstart` can only restart a label launchd already has. Everything here is for
// the other case: a `bootout` with no `bootstrap` after it, whoever ran it and however it was
// interrupted. Two facts about launchd shape it:
//
//   * `bootout` CAN RETURN BEFORE THE TEARDOWN IS DONE, and a `bootstrap` inside that window
//     fails with `5: Input/output error`. The same command works seconds later, so a failure
//     is retried, and a caller that has just booted the label out waits for it to go first.
//
//   * AN EXIT STATUS IS NOT THE STATE. `launchctl print <target>` is what says whether the
//     label is loaded, and it is the only thing here that decides success.
//
// The plist holds secrets. It is named by path and handed to launchctl; nothing here reads it.

/// The waits and bounds around loading the bridge. Constants in production ([`Default`]);
/// fields so a test can shorten them.
///
/// `reload-env` is the caller they have to add up for. At worst it spends the disabled check
/// (one `print_limit`), `gone_within` plus one last `print`, then `load_within` plus one last
/// `print`: 70 s, which is how long a failure can take. After a load that worked, the health
/// poll gets what is left of `reload_within`, and never more than its usual 60 s.
#[derive(Clone, Debug)]
pub struct LoadTiming {
    /// The ceiling on one read-only `launchctl` call.
    pub print_limit: Duration,
    /// How often to look for a booted-out label to be gone.
    pub gone_poll: Duration,
    /// How long the `bootout` and the wait for the label to go may take together. Above
    /// launchd's own 20 s default between SIGTERM and SIGKILL, so a bridge that is slow to
    /// exit is waited for.
    pub gone_within: Duration,
    /// The pause between two bootstrap attempts.
    pub retry_wait: Duration,
    /// How many bootstraps to try…
    pub max_attempts: u32,
    /// …and how long they may take together, whichever ends first.
    pub load_within: Duration,
    /// How long `reload-env` may take as a whole, health poll included.
    pub reload_within: Duration,
}

impl Default for LoadTiming {
    fn default() -> LoadTiming {
        LoadTiming {
            print_limit: PROBE_TIMEOUT,
            gone_poll: Duration::from_millis(250),
            gone_within: Duration::from_secs(30),
            retry_wait: Duration::from_secs(2),
            max_attempts: 10,
            load_within: Duration::from_secs(25),
            reload_within: RESTART_TIMEOUT,
        }
    }
}

/// What launchd says about the bridge's label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadState {
    Loaded,
    NotLoaded,
    /// `launchctl print` did not answer the question, and why. NEVER read as "not loaded".
    Unknown(String),
}

/// `launchctl`'s exit status for "Could not find service".
const NO_SUCH_SERVICE: i32 = 113;

/// Read one `launchctl print <target>`. Only launchd's own "could not find service" counts as
/// not loaded: a call that would not run, hung, or failed some other way is `Unknown`.
fn load_state_of(out: &CmdOut) -> LoadState {
    if out.ok() {
        LoadState::Loaded
    } else if out.code == Some(NO_SUCH_SERVICE) {
        LoadState::NotLoaded
    } else {
        LoadState::Unknown(out.summary())
    }
}

/// Whether the bridge's label is loaded.
pub async fn bridge_load_state(sen: &Sentinel) -> LoadState {
    let out = run_cmd(
        sen.cfg.bins.launchctl.as_ref(),
        &["print", &sen.cfg.target(ServiceSlot::Bridge)],
        &[],
        sen.cfg.load_timing.print_limit,
    )
    .await;
    load_state_of(&out)
}

/// Whether `launchctl print-disabled` lists `label` as disabled. macOS writes
/// `"label" => disabled`; older releases wrote `=> true`.
fn parse_print_disabled(text: &str, label: &str) -> bool {
    let quoted = format!("\"{label}\"");
    text.lines().any(|line| {
        line.split_once("=>").is_some_and(|(name, value)| {
            name.trim() == quoted && matches!(value.trim(), "disabled" | "true")
        })
    })
}

/// Whether the bridge's label was disabled on purpose, or why that could not be found out.
///
/// What a caller does about an `Err` depends on what it is about to do. LOADING is safe to try:
/// launchd itself refuses a disabled label, so the worst case is a load that fails. UNLOADING
/// is not: a disabled label that is booted out cannot be loaded again.
pub async fn bridge_disabled(sen: &Sentinel) -> Result<bool, String> {
    let out = run_cmd(
        sen.cfg.bins.launchctl.as_ref(),
        &["print-disabled", &format!("gui/{}", sen.cfg.uid)],
        &[],
        sen.cfg.load_timing.print_limit,
    )
    .await;
    if !out.ok() {
        return Err(out.summary());
    }
    Ok(parse_print_disabled(
        &out.stdout,
        sen.cfg.label(ServiceSlot::Bridge),
    ))
}

/// What to tell a person whose bridge is disabled.
pub fn disabled_advice(sen: &Sentinel) -> String {
    format!(
        "its label is disabled in launchd; `launchctl enable {}` allows it again",
        sen.cfg.target(ServiceSlot::Bridge)
    )
}

/// How to bring the bridge up, given what launchd says about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeRepair {
    /// Loaded, or not known to be unloaded.
    Kickstart,
    /// Not loaded, and there is a plist to load it from.
    Load,
    /// Not loaded, and `JESSE_SENTINEL_BRIDGE_PLIST` is not set, so nothing here can load it.
    NoPlist,
    /// Not loaded, and disabled: somebody is keeping it down on purpose.
    Disabled,
}

/// Decide between a kickstart and a load. Reads only.
pub async fn bridge_repair(sen: &Sentinel) -> BridgeRepair {
    if bridge_load_state(sen).await != LoadState::NotLoaded {
        BridgeRepair::Kickstart
    } else if bridge_disabled(sen).await == Ok(true) {
        BridgeRepair::Disabled
    } else if sen.cfg.bridge_plist.is_none() {
        BridgeRepair::NoPlist
    } else {
        BridgeRepair::Load
    }
}

/// What [`BridgeRepair::NoPlist`] means, for an alert or an error.
pub const NO_PLIST: &str = "the bridge is not loaded and JESSE_SENTINEL_BRIDGE_PLIST is not \
                            set, so the sentinel cannot load it";

/// The bridge is loaded: how many bootstraps it took, and whether one of them reported success
/// (as opposed to the label turning up loaded after a failure).
#[derive(Debug)]
pub struct Loaded {
    pub attempts: u32,
    pub bootstrapped: bool,
}

/// The bridge could not be loaded, or could not be shown to be.
#[derive(Debug)]
pub struct LoadFailure {
    pub attempts: u32,
    /// The last error.
    pub error: String,
    /// What `launchctl print` said last: `NotLoaded`, or `Unknown`.
    pub state: LoadState,
}

impl LoadFailure {
    /// "the bridge is NOT loaded" only when launchd said so.
    pub fn headline(&self) -> &'static str {
        match self.state {
            LoadState::Unknown(_) => "could not confirm that the bridge is loaded",
            _ => "the bridge is NOT loaded",
        }
    }

    /// `after 3 attempts: <the last error>`.
    pub fn detail(&self) -> String {
        format!("after {}: {}", attempts_text(self.attempts), self.error)
    }
}

/// `1 attempt`, `3 attempts`.
pub fn attempts_text(n: u32) -> String {
    format!("{n} attempt{}", if n == 1 { "" } else { "s" })
}

/// Bootstrap the bridge from its plist until launchd shows it loaded.
///
/// Bounded twice, by a count and by a deadline. A bootstrap that is still running when the
/// deadline passes is cut off there, and the label is then looked at once more, so the call
/// takes at most `load_within` plus one `print_limit`.
pub async fn load_bridge(sen: &Sentinel) -> Result<Loaded, LoadFailure> {
    let timing = &sen.cfg.load_timing;
    let deadline = Instant::now() + timing.load_within;
    let not_tried = |error: String| LoadFailure {
        attempts: 0,
        error,
        state: LoadState::NotLoaded,
    };
    let Some(plist) = &sen.cfg.bridge_plist else {
        return Err(not_tried(NO_PLIST.to_string()));
    };
    if !plist.is_file() {
        return Err(not_tried(format!(
            "bridge plist not found: {}",
            plist.display()
        )));
    }
    let domain = format!("gui/{}", sen.cfg.uid);
    let plist = plist.to_string_lossy();
    let mut attempts = 0;
    let mut bootstrapped = false;
    loop {
        attempts += 1;
        let out = run_cmd(
            sen.cfg.bins.launchctl.as_ref(),
            &["bootstrap", &domain, &plist],
            &[],
            deadline.saturating_duration_since(Instant::now()),
        )
        .await;
        bootstrapped |= out.ok();
        let state = bridge_load_state(sen).await;
        if state == LoadState::Loaded {
            return Ok(Loaded {
                attempts,
                bootstrapped,
            });
        }
        if attempts >= timing.max_attempts || Instant::now() + timing.retry_wait >= deadline {
            let error = match &state {
                LoadState::Unknown(e) if bootstrapped => {
                    format!("launchd accepted a bootstrap, but launchctl print: {e}")
                }
                LoadState::Unknown(e) => {
                    format!("launchctl bootstrap: {}; print: {e}", out.summary())
                }
                _ if out.ok() => "bootstrap reported success but the label is not loaded".into(),
                _ => out.summary(),
            };
            return Err(LoadFailure {
                attempts,
                error,
                state,
            });
        }
        tokio::time::sleep(timing.retry_wait).await;
    }
}

/// `launchctl bootout` the bridge, then wait for launchd to finish. Returns the bootout's own
/// result and the last state seen: `NotLoaded` when the label is gone.
///
/// The bootout may fail and the label still be gone (it was not loaded to begin with), and it
/// may succeed and the label still be there, so the state is what the caller acts on.
pub async fn unload_bridge(sen: &Sentinel) -> (CmdOut, LoadState) {
    let timing = &sen.cfg.load_timing;
    let deadline = Instant::now() + timing.gone_within;
    let out = run_cmd(
        sen.cfg.bins.launchctl.as_ref(),
        &["bootout", &sen.cfg.target(ServiceSlot::Bridge)],
        &[],
        timing.gone_within,
    )
    .await;
    loop {
        let state = bridge_load_state(sen).await;
        if state == LoadState::NotLoaded || Instant::now() + timing.gone_poll >= deadline {
            return (out, state);
        }
        tokio::time::sleep(timing.gone_poll).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exit(code: i32) -> CmdOut {
        CmdOut {
            code: Some(code),
            ..Default::default()
        }
    }

    #[test]
    fn only_launchds_own_answer_means_not_loaded() {
        assert_eq!(load_state_of(&exit(0)), LoadState::Loaded);
        assert_eq!(load_state_of(&exit(113)), LoadState::NotLoaded);
        for out in [
            exit(1),
            exit(64),
            CmdOut {
                timed_out: true,
                ..Default::default()
            },
            CmdOut {
                spawn_error: Some("No such file".to_string()),
                ..Default::default()
            },
        ] {
            assert!(
                matches!(load_state_of(&out), LoadState::Unknown(_)),
                "{out:?}"
            );
        }
    }

    #[test]
    fn print_disabled_is_read_per_label() {
        let text = "\n\tdisabled services = {\n\
                    \t\t\"com.example.jesse-bridge\" => disabled\n\
                    \t\t\"com.example.old\" => true\n\
                    \t\t\"com.example.on\" => enabled\n\
                    \t\t\"com.example.old-on\" => false\n\t}\n";
        assert!(parse_print_disabled(text, "com.example.jesse-bridge"));
        assert!(parse_print_disabled(text, "com.example.old"));
        assert!(!parse_print_disabled(text, "com.example.on"));
        assert!(!parse_print_disabled(text, "com.example.old-on"));
        // Neither a prefix nor a suffix of a listed label is that label.
        assert!(!parse_print_disabled(text, "com.example.jesse"));
        assert!(!parse_print_disabled(text, "jesse-bridge"));
        assert!(!parse_print_disabled("", "com.example.on"));
    }

    /// The arithmetic in [`LoadTiming`]'s comment, held to the limits it is written against.
    #[test]
    fn a_failed_reload_fits_inside_the_restart_ceiling() {
        let t = LoadTiming::default();
        let disabled_check = t.print_limit;
        let unload = t.gone_within + t.print_limit;
        let load = t.load_within + t.print_limit;
        let worst = disabled_check + unload + load;
        assert_eq!(worst, Duration::from_secs(70));
        assert!(worst < t.reload_within);
        assert_eq!(t.reload_within, RESTART_TIMEOUT);
        assert!(RESTART_TIMEOUT < Duration::from_secs(120));
    }
}
