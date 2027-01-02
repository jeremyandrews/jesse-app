//! Ending a child AND everything it started.
//!
//! `kill_on_drop` ends one process. An agent CLI that runs its shell in a session of its own
//! leaves that shell, and whatever the shell started, running when the CLI is killed: a stopped
//! turn then goes on working on the vault with nobody watching. [`TreeGuard`] is held for the
//! life of a turn and ends the whole tree when it is dropped before the turn finished.

use std::collections::{HashMap, HashSet};

/// One process, named so that a reused pid is never mistaken for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Proc {
    pub pid: i32,
    /// `ps`'s start time. A pid that comes back belongs to a process with another one.
    started: String,
}

/// Every process on the host as `(process, parent pid)`. `ps` because it is the one reader that
/// is the same on macOS and Linux; empty when it cannot run.
fn all() -> Vec<(Proc, i32)> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid=,lstart="])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let pid = f.next()?.parse().ok()?;
            let ppid = f.next()?.parse().ok()?;
            let started = f.collect::<Vec<_>>().join(" ");
            Some((Proc { pid, started }, ppid))
        })
        .collect()
}

/// Every process started, directly or not, by `root`, which is not itself included.
pub fn descendants(root: i32) -> Vec<Proc> {
    let mut children: HashMap<i32, Vec<Proc>> = HashMap::new();
    for (p, parent) in all() {
        children.entry(parent).or_default().push(p);
    }
    let mut out = Vec::new();
    let mut queue = vec![root];
    while let Some(pid) = queue.pop() {
        for p in children.remove(&pid).unwrap_or_default() {
            queue.push(p.pid);
            out.push(p);
        }
    }
    out
}

fn signal(pid: i32, sig: i32) {
    if pid > 1 {
        // SAFETY: `kill` takes a pid and a signal number and touches no memory. A failure (the
        // process already ended) is the expected race.
        unsafe {
            libc::kill(pid, sig);
        }
    }
}

/// Kill those of `procs` that are still the same processes.
pub fn kill_survivors(procs: &[Proc]) {
    if procs.is_empty() {
        return;
    }
    let alive: HashSet<Proc> = all().into_iter().map(|(p, _)| p).collect();
    for p in procs.iter().filter(|p| alive.contains(p)) {
        signal(p.pid, libc::SIGKILL);
    }
}

/// Ends the tree under `pid` on drop, unless [`TreeGuard::disarm`] was called.
pub struct TreeGuard {
    pid: Option<i32>,
}

impl TreeGuard {
    /// `None` (a child that has already been reaped) guards nothing.
    pub fn new(pid: Option<u32>) -> Self {
        TreeGuard {
            pid: pid.and_then(|p| i32::try_from(p).ok()),
        }
    }

    pub fn descendants(&self) -> Vec<Proc> {
        self.pid.map(descendants).unwrap_or_default()
    }

    /// The child ended the ordinary way.
    pub fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for TreeGuard {
    fn drop(&mut self) {
        let Some(pid) = self.pid else { return };
        // Stopped first, so it cannot start anything between the listing and the kill.
        signal(pid, libc::SIGSTOP);
        let under = descendants(pid);
        signal(pid, libc::SIGKILL);
        for p in under {
            signal(p.pid, libc::SIGKILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child that is killed leaves a grandchild in another session running; the guard does
    /// not.
    #[test]
    fn dropping_the_guard_ends_a_grandchild_in_its_own_session() {
        let mut child = std::process::Command::new("perl")
            .args([
                "-e",
                "use POSIX; if (!fork) { POSIX::setsid(); exec 'sleep', '600' } sleep 600",
            ])
            .spawn()
            .unwrap();
        let guard = TreeGuard::new(Some(child.id()));
        let mut under = Vec::new();
        for _ in 0..200 {
            under = guard.descendants();
            if !under.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(under.len(), 1, "the grandchild was never seen");
        drop(guard);
        let _ = child.wait();
        for _ in 0..200 {
            if !all().iter().any(|(p, _)| *p == under[0]) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        kill_survivors(&under);
        panic!("the grandchild outlived the turn");
    }
}
