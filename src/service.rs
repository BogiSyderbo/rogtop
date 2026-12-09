//! systemd *user* service for the logger (no root needed).

use crate::logger::find_log_for_boot;
use crate::util::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub const UNIT: &str = "rogtop-logger.service";

fn unit_path() -> PathBuf {
    config_home().join("systemd/user").join(UNIT)
}

fn systemctl(args: &[&str]) -> Result<bool> {
    let st = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .ctx("running systemctl --user")?;
    Ok(st.success())
}

pub fn is_active() -> Option<bool> {
    let out = Command::new("systemctl")
        .args(["--user", "is-active", UNIT])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim() == "active")
}

pub fn install(interval_ms: u64) -> Result<()> {
    let exe = std::env::current_exe()
        .ctx("current_exe")?
        .canonicalize()
        .ctx("canonicalize exe")?;
    let exe_s = exe.to_string_lossy();
    if exe_s.contains("/target/") {
        eprintln!(
            "warning: installing the service from a build directory ({exe_s}).\n         \
             Copy the binary somewhere stable first, e.g. `install -Dm755 {exe_s} ~/.local/bin/rogtop`,\n         \
             then run `~/.local/bin/rogtop service install`."
        );
    }
    if exe_s.contains(' ') {
        return Err("binary path contains spaces; move it (e.g. to ~/.local/bin) first".into());
    }
    let unit = format!(
        "[Unit]\n\
         Description=rogtop thermal/power telemetry logger (crash forensics)\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exe_s} log --interval-ms {interval_ms}\n\
         Restart=always\n\
         RestartSec=3\n\
         Nice=5\n\
         IOSchedulingClass=best-effort\n\
         IOSchedulingPriority=6\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    );
    let path = unit_path();
    fs::create_dir_all(path.parent().unwrap()).ctx("mkdir systemd user dir")?;
    fs::write(&path, unit).ctx(&format!("writing {}", path.display()))?;
    println!("wrote {}", path.display());
    systemctl(&["daemon-reload"])?;
    if !systemctl(&["enable", "--now", UNIT])? {
        return Err(format!("systemctl --user enable --now {UNIT} failed"));
    }
    systemctl(&["restart", UNIT])?;
    println!("enabled and started {UNIT}");
    println!("logs go to {}", default_log_dir().display());
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let _ = systemctl(&["disable", "--now", UNIT]);
    let path = unit_path();
    if path.exists() {
        fs::remove_file(&path).ctx("removing unit file")?;
        println!("removed {}", path.display());
    }
    systemctl(&["daemon-reload"])?;
    println!(
        "logger service removed (existing logs kept in {})",
        default_log_dir().display()
    );
    Ok(())
}

pub fn status(dir: &std::path::Path) -> Result<()> {
    let active = is_active();
    println!(
        "service   {UNIT}: {}",
        match active {
            Some(true) => "active",
            Some(false) => "inactive",
            None => "unknown",
        }
    );
    println!(
        "unit      {}{}",
        unit_path().display(),
        if unit_path().exists() {
            ""
        } else {
            " (not installed)"
        }
    );
    println!("log dir   {}", dir.display());
    let mut files: Vec<(PathBuf, u64)> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("csv"))
                .map(|e| (e.path(), e.metadata().map(|m| m.len()).unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default();
    small_sort_by(&mut files, |a, b| a.cmp(b));
    let total: u64 = files.iter().map(|f| f.1).sum();
    println!("files     {} ({})", files.len(), human_bytes(total));
    if let Some(cur) = find_log_for_boot(dir, &boot_id()) {
        let age = fs::metadata(&cur)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| d.as_secs_f64());
        println!(
            "current   {} (last write {} ago)",
            cur.display(),
            age.map(fmt_dur).unwrap_or_else(|| "?".into())
        );
    } else {
        println!("current   no log for this boot yet");
    }
    Ok(())
}
