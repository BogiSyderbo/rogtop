//! Boot forensics: how did each previous boot end?
//!
//! Evidence comes from the systemd journal (kernel messages + the shutdown sequence),
//! the AMD FCH reset reason printed by the *next* boot, pstore, and the rogtop logger file
//! for that boot (did the logger receive SIGTERM, i.e. an orderly shutdown, or just stop?).

use crate::json;
use crate::logger::find_log_for_boot;
use crate::util::{Ctx, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Kernel messages worth surfacing (PCRE2; case-sensitive because it contains capitals).
const KERNEL_PATTERN: &str = "SW CTF|over temperature|critical temperature|Kernel panic|Oops|BUG: |\
Hardware Error|Machine check|soft lockup|hard LOCKUP|blocked for more than|GPU reset|ring [a-z0-9_.]+ timeout|\
gfxhub|mmhub|reset reason";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Thermal,
    KernelError,
    CleanPoweroff,
    CleanReboot,
    Clean,
    Suspend,
    Unclean,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Running => "RUNNING",
            Outcome::Thermal => "THERMAL SHUTDOWN",
            Outcome::KernelError => "KERNEL CRASH",
            Outcome::CleanPoweroff => "POWEROFF",
            Outcome::CleanReboot => "REBOOT",
            Outcome::Clean => "SHUTDOWN",
            Outcome::Suspend => "DIED IN SUSPEND",
            Outcome::Unclean => "HARD RESET / POWER LOSS",
        }
    }
    /// 0 = fine, 1 = warn, 2 = bad
    pub fn severity(self) -> u8 {
        match self {
            Outcome::Running | Outcome::CleanPoweroff | Outcome::CleanReboot | Outcome::Clean => 0,
            Outcome::Suspend => 1,
            Outcome::Thermal | Outcome::KernelError | Outcome::Unclean => 2,
        }
    }
    pub fn glyph(self) -> &'static str {
        match self.severity() {
            0 => "●",
            1 => "◆",
            _ => "▲",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BootRecord {
    pub index: i64,
    pub boot_id: String,
    pub first_s: f64,
    pub last_s: f64,
    pub outcome: Outcome,
    pub summary: String,
    pub initiator: Option<String>,
    pub evidence: Vec<(f64, String)>,
    pub reset_reason_own: Option<String>,
    pub reset_reason_next: Option<String>,
    pub next_first_s: Option<f64>,
    pub tail: Vec<(f64, String)>,
    pub log_file: Option<PathBuf>,
}

fn journal(args: &[&str]) -> Result<String> {
    let out = Command::new("journalctl")
        .args(args)
        .arg("--no-pager")
        .arg("-q")
        .output()
        .ctx("running journalctl")?;
    // exit code 1 with empty output just means "no matches" for --grep
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// "1796843818.543624 host ident[pid]: message" -> (ts, "ident[pid]: message")
fn parse_short_unix(text: &str) -> Vec<(f64, String)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, ' ');
            let ts: f64 = it.next()?.parse().ok()?;
            let _host = it.next()?;
            Some((ts, it.next()?.to_string()))
        })
        .collect()
}

pub fn list_boots() -> Result<Vec<(i64, String, f64, f64)>> {
    let txt = journal(&["--list-boots", "-o", "json"])?;
    if txt.trim().is_empty() {
        return Err(
            "journalctl --list-boots returned nothing (no persistent journal, or no permission)"
                .into(),
        );
    }
    let mut v = json::parse_boot_list(&txt)?;
    crate::util::small_sort_by(&mut v, |a, b| b.0.cmp(&a.0));
    Ok(v)
}

/// Analyse the newest `max` boots (index 0 = the running one).
pub fn scan(max: usize, log_dir: &Path) -> Result<Vec<BootRecord>> {
    let boots = list_boots()?;
    let slice: &[_] = &boots[..boots.len().min(max)];
    if slice.is_empty() {
        return Ok(Vec::new());
    }

    // Single cross-boot kernel grep (much faster than spawning N per-boot greps).
    let oldest = slice.iter().map(|b| b.2).fold(f64::MAX, f64::min).floor() as i64;
    let since_arg = format!("@{}", oldest.saturating_sub(1));
    let mut hits_by_boot: HashMap<String, Vec<(f64, String)>> = HashMap::new();
    let ktxt = journal(&[
        "_TRANSPORT=kernel",
        "--since",
        &since_arg,
        "--grep",
        KERNEL_PATTERN,
        "-o",
        "json",
        "--output-fields=_BOOT_ID,MESSAGE",
    ])?;
    for line in ktxt.lines() {
        if let Some((bid, ts, msg)) = json::parse_journal_entry(line) {
            hits_by_boot.entry(bid).or_default().push((ts, msg));
        }
    }

    let mut recs: Vec<BootRecord> = Vec::with_capacity(slice.len());
    for (i, (index, id, first, last)) in slice.iter().enumerate() {
        let hits = hits_by_boot.remove(id).unwrap_or_default();
        let reset_reason_own = hits
            .iter()
            .find(|(_, m)| m.contains("reset reason"))
            .map(|(_, m)| m.trim_start_matches("x86/amd: ").to_string());
        let mut evidence: Vec<(f64, String)> = Vec::new();
        for (t, m) in hits
            .into_iter()
            .filter(|(_, m)| !m.contains("reset reason"))
        {
            if !evidence
                .iter()
                .any(|(pt, pm)| *pm == m && (t - pt).abs() < 5.0)
            {
                evidence.push((t, m));
            }
        }
        let next_first_s = (i > 0).then(|| slice[i - 1].2);
        let log_file = find_log_for_boot(log_dir, id);
        let mut rec = BootRecord {
            index: *index,
            boot_id: id.clone(),
            first_s: *first,
            last_s: *last,
            outcome: Outcome::Running,
            summary: "current boot".into(),
            initiator: None,
            evidence,
            reset_reason_own,
            reset_reason_next: None,
            next_first_s,
            tail: Vec::new(),
            log_file,
        };
        if *index != 0 {
            let tail = parse_short_unix(&journal(&["-b", id, "-n", "150", "-o", "short-unix"])?);
            classify(&mut rec, &tail);
            rec.tail = tail.into_iter().rev().take(14).rev().collect();
        }
        recs.push(rec);
    }
    // the reset reason printed at boot N+1 describes how boot N ended
    for i in 1..recs.len() {
        let r = recs[i - 1].reset_reason_own.clone();
        recs[i].reset_reason_next = r;
    }
    Ok(recs)
}

fn classify(rec: &mut BootRecord, tail: &[(f64, String)]) {
    let any = |pats: &[&str]| tail.iter().any(|(_, m)| pats.iter().any(|p| m.contains(p)));
    let clean = any(&[
        "systemd-shutdown",
        "Journal stopped",
        "Reached target shutdown.target",
        "Shutting down.",
    ]);
    let poweroff = any(&[
        "poweroff.target",
        "System Power Off",
        "will power off",
        "Powering off",
    ]);
    let reboot = any(&[
        "reboot.target",
        "System Reboot",
        "will reboot",
        "Rebooting.",
    ]);
    let thermal = rec
        .evidence
        .iter()
        .find(|(_, m)| {
            m.contains("SW CTF")
                || m.contains("over temperature")
                || m.contains("critical temperature")
        })
        .cloned();
    let kernel = rec
        .evidence
        .iter()
        .find(|(_, m)| {
            [
                "Kernel panic",
                "Oops",
                "BUG: ",
                "soft lockup",
                "hard LOCKUP",
            ]
            .iter()
            .any(|p| m.contains(p))
        })
        .cloned();
    let last_suspend = tail.iter().rposition(|(_, m)| {
        m.contains("PM: suspend entry")
            || m.contains("Performing sleep operation")
            || m.contains("The system will suspend now")
    });
    let last_resume = tail.iter().rposition(|(_, m)| {
        m.contains("PM: suspend exit") || m.contains("System returned from sleep")
    });
    rec.initiator = if thermal.as_ref().is_some_and(|(_, m)| m.contains("SW CTF")) {
        Some("amdgpu SW CTF -> orderly_poweroff()".into())
    } else if any(&["Power key pressed"]) {
        Some("power button".into())
    } else if any(&["The system will power off now!", "System is powering down"]) {
        Some("logind power-off request (user/session)".into())
    } else if any(&["The system will reboot now!", "System is rebooting"]) {
        Some("logind reboot request (user/session)".into())
    } else {
        None
    };

    (rec.outcome, rec.summary) = if let Some((_, m)) = thermal {
        let what = if m.contains("SW CTF") {
            "dGPU junction reached its emergency limit (amdgpu SW CTF) - driver forced a poweroff"
        } else {
            "a thermal zone reached its critical trip point - kernel forced a shutdown"
        };
        (Outcome::Thermal, what.to_string())
    } else if let (Some((_, m)), false) = (&kernel, clean) {
        (
            Outcome::KernelError,
            format!("kernel error logged, no shutdown followed: {m}"),
        )
    } else if clean {
        let note = if kernel.is_some() {
            " (kernel errors were logged earlier)"
        } else {
            ""
        };
        match (poweroff, reboot) {
            (true, _) => (Outcome::CleanPoweroff, format!("orderly poweroff{note}")),
            (_, true) => (Outcome::CleanReboot, format!("orderly reboot{note}")),
            _ => (Outcome::Clean, format!("orderly shutdown{note}")),
        }
    } else if last_suspend.is_some_and(|s| last_resume.is_none_or(|r| r < s)) {
        (
            Outcome::Suspend,
            "system suspended and never resumed (battery drain, firmware or resume hang)".into(),
        )
    } else {
        (
            Outcome::Unclean,
            "journal just stops: no shutdown sequence, no panic logged. Instant reset, power loss, \
             hardware protection trip or a hard hang"
                .into(),
        )
    };
}

/// Crash records left by the kernel in pstore (EFI vars / ramoops).
pub fn pstore_entries() -> Vec<String> {
    let mut v = Vec::new();
    for dir in ["/sys/fs/pstore", "/var/lib/systemd/pstore"] {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                v.push(e.path().display().to_string());
            }
        }
    }
    v
}
