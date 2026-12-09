//! Settings changes, made through asusd via the `asusctl` CLI.
//!
//! asusd is the root daemon that owns these settings: it saves them and re-applies them on
//! boot, resume, profile switches and AC plug events. rogtop therefore never writes sysfs
//! itself: anything written behind asusd's back would be overwritten by it.
//!
//! `asusctl` exits 0 even when the change fails (it prints "Error: ..."), and asusd silently
//! stores-but-skips PPT writes when tuning is off for the live profile. So every change is
//! read back afterwards, and only a matching read-back counts as applied.

use crate::sample::{Sample, Statics};
use crate::util::*;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What only asusd knows (not visible in sysfs).
#[derive(Clone, Debug, Default)]
pub struct AsusInfo {
    /// asusctl ran and answered.
    pub available: bool,
    pub error: Option<String>,
    /// Profile names as asusctl spells them (Quiet, Balanced, Performance).
    pub profiles: Vec<String>,
    pub ac_profile: Option<String>,
    pub bat_profile: Option<String>,
    /// PPT tuning for the live profile on the current power source.
    pub tuning: Option<bool>,
}

/// Run asusctl; Err carries the message asusctl printed.
fn asusctl(args: &[&str]) -> std::result::Result<String, String> {
    let out = Command::new("asusctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "asusctl not found - install asusctl (asusd) to change settings".to_string()
            } else {
                format!("running asusctl: {e}")
            }
        })?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    // exit status is 0 even when the D-Bus call failed: look for the printed error
    if let Some(l) = lines().find(|l| l.starts_with("Error") || l.contains("[ERROR")) {
        return Err(l.to_string());
    }
    if !out.status.success() {
        let l = lines().find(|l| !l.contains("WARN")).unwrap_or("failed");
        return Err(format!("asusctl: {l}"));
    }
    Ok(text)
}

fn after_prefix(text: &str, prefix: &str) -> Option<String> {
    text.lines().find_map(|l| {
        l.trim()
            .strip_prefix(prefix)
            .map(|v| v.trim().trim_start_matches(':').trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// Ask asusd for the profile list, the AC/battery profiles and the tuning state.
pub fn query_info() -> AsusInfo {
    let mut info = AsusInfo::default();
    match asusctl(&["profile", "list"]) {
        Ok(t) => {
            info.available = true;
            info.profiles = t
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.contains(' ') && !l.contains('['))
                .map(String::from)
                .collect();
        }
        Err(e) => {
            info.error = Some(e);
            return info;
        }
    }
    if let Ok(t) = asusctl(&["profile", "get"]) {
        info.ac_profile = after_prefix(&t, "AC profile");
        info.bat_profile = after_prefix(&t, "Battery profile");
    }
    if let Ok(t) = asusctl(&["profile", "tuning"]) {
        info.tuning = after_prefix(&t, "Profile tuning").and_then(|v| match v.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        });
    }
    info
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Profile,
    ProfileAc,
    ProfileBat,
    Tuning,
    Armoury(String),
    ChargeLimit,
    /// asusctl --mod-profile name (lowercase platform profile)
    FanCurves(String),
}

pub enum Kind {
    /// (asusctl argument, label shown)
    Choice(Vec<(String, String)>),
    Range {
        min: i64,
        max: i64,
        default: Option<i64>,
    },
    /// Shown, never changed here; the reason is displayed.
    Locked(String),
}

pub struct Control {
    pub target: Target,
    pub label: String,
    /// Current value in the argument vocabulary (choice arg or integer as text).
    pub current: Option<String>,
    pub unit: &'static str,
    pub kind: Kind,
    pub note: String,
}

impl Control {
    pub fn editable(&self) -> bool {
        !matches!(self.kind, Kind::Locked(_))
    }

    /// Label for a value in this control's vocabulary.
    pub fn value_label(&self, v: &str) -> String {
        match &self.kind {
            Kind::Choice(opts) => opts
                .iter()
                .find(|(a, _)| a.eq_ignore_ascii_case(v))
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| v.to_string()),
            _ => format!("{v}{}", self.unit),
        }
    }

    /// Step a pending value: `delta` steps (±1, ±5), or jump to an end with i64::MIN/MAX.
    pub fn step(&self, v: &str, delta: i64) -> String {
        match &self.kind {
            Kind::Choice(opts) if !opts.is_empty() => {
                let n = opts.len() as i64;
                let i = opts
                    .iter()
                    .position(|(a, _)| a.eq_ignore_ascii_case(v))
                    .unwrap_or(0) as i64;
                let j = match delta {
                    i64::MIN => 0,
                    i64::MAX => n - 1,
                    d => (i + d.signum()).clamp(0, n - 1),
                };
                opts[j as usize].0.clone()
            }
            Kind::Range { min, max, .. } => {
                let cur = v.parse::<i64>().unwrap_or(*min);
                let nv = match delta {
                    i64::MIN => *min,
                    i64::MAX => *max,
                    d => cur.saturating_add(d).clamp(*min, *max),
                };
                nv.to_string()
            }
            _ => v.to_string(),
        }
    }

    pub fn default_value(&self) -> Option<String> {
        match &self.kind {
            Kind::Range {
                default: Some(d), ..
            } => Some(d.to_string()),
            _ => None,
        }
    }

    /// Where an edit starts: the current value, or a sane fallback if it is unknown.
    pub fn start_value(&self) -> String {
        if let Some(c) = &self.current {
            return self.step(c, 0);
        }
        match &self.kind {
            Kind::Choice(o) => o.first().map(|x| x.0.clone()).unwrap_or_default(),
            Kind::Range { min, default, .. } => default.unwrap_or(*min).to_string(),
            Kind::Locked(_) => String::new(),
        }
    }
}

/// Changing these needs a reboot, and a wrong combination can leave a black screen.
const REBOOT_ATTRS: &[&str] = &["gpu_mux_mode", "dgpu_disable", "egpu_enable"];

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn on_off(v: &str) -> &'static str {
    match v {
        "1" => "on",
        "0" => "off",
        _ => "?",
    }
}

/// The settings shown on the SYSTEM tab, current values filled in.
pub fn build(st: &Statics, info: Option<&AsusInfo>, sample: Option<&Sample>) -> Vec<Control> {
    let live = sample.and_then(|s| s.profile.as_deref());
    let on_ac = sample.and_then(|s| s.power.ac_online);
    let src = match on_ac {
        Some(true) => "on AC",
        Some(false) => "on battery",
        None => "",
    };
    let live_cap = live.map(capitalize).unwrap_or_else(|| "?".into());

    let profile_opts: Vec<(String, String)> = match info {
        Some(i) if !i.profiles.is_empty() => {
            i.profiles.iter().map(|p| (p.clone(), p.clone())).collect()
        }
        _ => st
            .profile_choices
            .as_deref()
            .unwrap_or("")
            .split_whitespace()
            .map(|p| (capitalize(p), capitalize(p)))
            .collect(),
    };
    let unknown = || info.is_none_or(|i| !i.available);

    let mut v = vec![
        Control {
            target: Target::Profile,
            label: "profile".into(),
            current: live.map(String::from),
            unit: "",
            kind: Kind::Choice(profile_opts.clone()),
            note: "live platform profile".into(),
        },
        Control {
            target: Target::ProfileAc,
            label: "  on AC".into(),
            current: info.and_then(|i| i.ac_profile.clone()),
            unit: "",
            kind: Kind::Choice(profile_opts.clone()),
            note: "asusd switches to it on AC plug-in and at boot".into(),
        },
        Control {
            target: Target::ProfileBat,
            label: "  on battery".into(),
            current: info.and_then(|i| i.bat_profile.clone()),
            unit: "",
            kind: Kind::Choice(profile_opts),
            note: "asusd switches to it on unplug".into(),
        },
    ];

    let tuning = info.and_then(|i| i.tuning);
    v.push(Control {
        target: Target::Tuning,
        label: "ppt tuning".into(),
        current: tuning.map(|t| t.to_string()),
        unit: "",
        kind: Kind::Choice(vec![
            ("true".into(), "on".into()),
            ("false".into(), "off".into()),
        ]),
        note: match tuning {
            Some(true) => format!("{live_cap} {src}: asusd applies the limits below"),
            Some(false) => format!("{live_cap} {src}: limit changes are saved, NOT applied"),
            None if unknown() => "asusd state unknown".into(),
            None => String::new(),
        },
    });

    // numeric firmware attributes (power limits) first
    for a in &st.armoury {
        let (Some(min), Some(max)) = (
            a.min.as_deref().and_then(|x| x.parse::<i64>().ok()),
            a.max.as_deref().and_then(|x| x.parse::<i64>().ok()),
        ) else {
            continue;
        };
        let default = a.default.as_deref().and_then(|x| x.parse::<i64>().ok());
        let ppt = a.name.starts_with("ppt_");
        let unit = if ppt || a.name.starts_with("nv_dynamic") {
            " W"
        } else if a.name.contains("temp") {
            " °C"
        } else {
            ""
        };
        let what = match a.name.as_str() {
            "ppt_apu_sppt" => "APU (CPU+iGPU) package limit".to_string(),
            "ppt_platform_sppt" => "whole-platform package limit".to_string(),
            _ => a.display.trim_start_matches("Set the ").to_string(),
        };
        let range = format!(
            "{min}-{max}{}",
            default
                .map(|d| format!(" · default {d}"))
                .unwrap_or_default()
        );
        let kind = if a.writable {
            Kind::Range { min, max, default }
        } else {
            Kind::Locked("read-only".into())
        };
        let note = if ppt && tuning == Some(false) {
            format!("{range} · not applied: ppt tuning is off")
        } else {
            format!("{range} · {what}")
        };
        v.push(Control {
            target: Target::Armoury(a.name.clone()),
            label: a.name.clone(),
            current: Some(a.current.clone()),
            unit,
            kind,
            note,
        });
    }

    if let Some(cap) = st.dgpu_cap {
        let fixed = (cap[3] - cap[2]).abs() < 0.5;
        v.push(Control {
            target: Target::Armoury("power1_cap".into()),
            label: "dgpu power cap".into(),
            current: Some(format!("{:.0}", cap[0])),
            unit: " W",
            kind: Kind::Locked(if fixed {
                format!("fixed at {:.0} W by firmware in this profile", cap[0])
            } else {
                format!(
                    "{:.0}-{:.0} W, set by amdgpu/firmware (not asusd)",
                    cap[2], cap[3]
                )
            }),
            note: String::new(),
        });
    }

    v.push(Control {
        target: Target::ChargeLimit,
        label: "charge limit".into(),
        current: st.bat_limit.map(|l| l.to_string()),
        unit: " %",
        kind: Kind::Range {
            min: 20,
            max: 100,
            default: Some(100),
        },
        note: "battery stops charging at this level".into(),
    });

    if !st.fan_curves.is_empty()
        && let Some(p) = live
    {
        let custom = st.fan_curves.iter().any(|f| f.mode == Some(1));
        v.push(Control {
            target: Target::FanCurves(p.to_string()),
            label: "fan curves".into(),
            current: Some(custom.to_string()),
            unit: "",
            kind: Kind::Choice(vec![
                ("true".into(), "custom".into()),
                ("false".into(), "firmware".into()),
            ]),
            note: format!("{live_cap}: custom = asusd curve (right) · firmware = EC auto"),
        });
    }

    // enumerated firmware attributes: safe toggles editable, the rest shown locked (last)
    let mut locked: Vec<Control> = Vec::new();
    for a in &st.armoury {
        if a.min.is_some() && a.max.is_some() {
            continue;
        }
        let opts: Vec<(String, String)> = a
            .possible
            .as_deref()
            .unwrap_or("")
            .split(';')
            .filter(|x| !x.is_empty())
            .map(|x| {
                let lbl = if a.possible.as_deref() == Some("0;1") {
                    on_off(x).to_string()
                } else {
                    x.to_string()
                };
                (x.to_string(), lbl)
            })
            .collect();
        let explain = match (a.name.as_str(), a.current.as_str()) {
            ("gpu_mux_mode", "0") => "dGPU drives the panel directly",
            ("gpu_mux_mode", "1") => "hybrid: iGPU drives the panel",
            ("dgpu_disable", "0") => "dGPU enabled",
            ("dgpu_disable", "1") => "dGPU powered off",
            ("pending_reboot", "1") => "a change waits for a reboot",
            _ => "",
        };
        let kind = if REBOOT_ATTRS.contains(&a.name.as_str()) {
            Kind::Locked("locked: needs a reboot, can black-screen".into())
        } else if !a.writable || opts.is_empty() {
            Kind::Locked("read-only".into())
        } else {
            Kind::Choice(opts)
        };
        let ctl = Control {
            target: Target::Armoury(a.name.clone()),
            label: a.name.clone(),
            current: Some(a.current.clone()),
            unit: "",
            kind,
            note: if explain.is_empty() {
                a.display.trim_start_matches("Set the ").to_string()
            } else {
                explain.to_string()
            },
        };
        if ctl.editable() {
            v.push(ctl);
        } else {
            locked.push(ctl);
        }
    }
    v.extend(locked);
    v
}

/// sysfs paths used to read a change back (moved into the worker thread).
#[derive(Clone)]
pub struct Paths {
    pub platform_profile: Option<PathBuf>,
    pub battery: Option<PathBuf>,
    pub fan_curves: Option<PathBuf>,
    pub armoury: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Err,
}

pub struct Outcome {
    pub level: Level,
    pub msg: String,
    /// Fresh asusd state after the change.
    pub info: AsusInfo,
}

fn read_back(t: &Target, p: &Paths) -> Option<String> {
    match t {
        Target::Profile => p.platform_profile.as_ref().and_then(read_str),
        Target::ProfileAc => asusctl(&["profile", "get"])
            .ok()
            .and_then(|t| after_prefix(&t, "AC profile")),
        Target::ProfileBat => asusctl(&["profile", "get"])
            .ok()
            .and_then(|t| after_prefix(&t, "Battery profile")),
        Target::Tuning => asusctl(&["profile", "tuning"])
            .ok()
            .and_then(|t| after_prefix(&t, "Profile tuning")),
        Target::Armoury(n) => p
            .armoury
            .as_ref()
            .and_then(|a| read_str(a.join(n).join("current_value"))),
        Target::ChargeLimit => p
            .battery
            .as_ref()
            .and_then(|b| read_str(b.join("charge_control_end_threshold"))),
        Target::FanCurves(_) => p.fan_curves.as_ref().map(|fc| {
            // pwmN_enable: 1 = custom curve, 2 = firmware auto
            let custom = (1..=3)
                .filter_map(|i| read_i64(fc.join(format!("pwm{i}_enable"))))
                .any(|m| m == 1);
            custom.to_string()
        }),
    }
}

/// Apply one change through asusctl and read it back. Blocking: run it off the UI thread.
pub fn apply(t: &Target, label: &str, value: &str, shown: &str, p: &Paths) -> Outcome {
    let args: Vec<&str> = match t {
        Target::Profile => vec!["profile", "set", value],
        Target::ProfileAc => vec!["profile", "set", "-a", value],
        Target::ProfileBat => vec!["profile", "set", "-b", value],
        Target::Tuning => vec!["profile", "tuning", value],
        Target::Armoury(n) => vec!["armoury", "set", n, value],
        Target::ChargeLimit => vec!["battery", "limit", value],
        Target::FanCurves(prof) => {
            vec![
                "fan-curve",
                "--mod-profile",
                prof,
                "--enable-fan-curves",
                value,
            ]
        }
    };
    let label = label.trim();
    if let Err(e) = asusctl(&args) {
        return Outcome {
            level: Level::Err,
            msg: format!("{label}: {e}"),
            info: query_info(),
        };
    }
    // asusd may apply asynchronously: poll the read-back for up to ~1.5 s
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut got = read_back(t, p);
    while !got
        .as_deref()
        .is_some_and(|g| g.eq_ignore_ascii_case(value))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(250));
        got = read_back(t, p);
    }
    let info = query_info();
    if got
        .as_deref()
        .is_some_and(|g| g.eq_ignore_ascii_case(value))
    {
        let extra = match t {
            Target::Armoury(n) if n.starts_with("ppt_") => {
                " · asusd saved it for this profile and power source"
            }
            Target::ProfileAc | Target::ProfileBat => " · saved by asusd",
            _ => "",
        };
        return Outcome {
            level: Level::Ok,
            msg: format!("{label} = {shown} (read back){extra}"),
            info,
        };
    }
    let now = got.unwrap_or_else(|| "?".into());
    let msg = match t {
        Target::Armoury(n) if n.starts_with("ppt_") && info.tuning == Some(false) => format!(
            "{label}: asusd saved {shown} but did not apply it - ppt tuning is off for this \
             profile (still {now})"
        ),
        _ => format!("{label}: asusctl accepted {shown}, but it still reads {now}"),
    };
    Outcome {
        level: Level::Warn,
        msg,
        info,
    }
}
