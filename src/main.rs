//! rogtop — terminal telemetry, background logger and crash forensics for AMD ROG laptops.

mod control;
mod cpu;
mod forensics;
mod hist;
mod hw;
mod json;
mod logger;
mod metrics;
mod report;
mod sample;
mod service;
mod sys;
mod ui;
mod util;

use std::path::PathBuf;
use util::Result;

const HELP: &str = "\
Thermal telemetry, logger and crash forensics for ASUS ROG (AMD) laptops

Usage: rogtop [--dir <PATH>] [COMMAND]

Commands:
  tui       Interactive dashboard (default)
  log       Run the telemetry logger in the foreground (what the service runs)
  report    Print how recent boots ended, plus telemetry for one of them
  now       Print one sample of every sensor
  service   Manage the systemd user service for the logger (install|uninstall|status)
  snapshot  Render one dashboard frame to an SVG file

Options:
      --dir <PATH>  Logger directory (default: $XDG_STATE_HOME/rogtop)
  -h, --help        Print help
  -V, --version     Print version";

fn next_val<'a>(
    args: &'a [String],
    i: &mut usize,
    eq: Option<&'a str>,
    flag: &str,
) -> Result<&'a str> {
    if let Some(v) = eq {
        return Ok(v);
    }
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (arg, None),
    }
}

fn parse_u64(s: &str, flag: &str) -> Result<u64> {
    s.parse()
        .map_err(|_| format!("invalid integer for {flag}: {s}"))
}

fn parse_u16(s: &str, flag: &str) -> Result<u16> {
    s.parse()
        .map_err(|_| format!("invalid integer for {flag}: {s}"))
}

fn parse_usize(s: &str, flag: &str) -> Result<usize> {
    s.parse()
        .map_err(|_| format!("invalid integer for {flag}: {s}"))
}

fn parse_i64(s: &str, flag: &str) -> Result<i64> {
    s.parse()
        .map_err(|_| format!("invalid integer for {flag}: {s}"))
}

fn parse_f64(s: &str, flag: &str) -> Result<f64> {
    s.parse()
        .map_err(|_| format!("invalid number for {flag}: {s}"))
}

fn run_cli() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut dir: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let (flag, eq) = split_flag(&raw[i]);
        if flag == "--dir" {
            dir = Some(PathBuf::from(next_val(&raw, &mut i, eq, "--dir")?));
        } else {
            rest.push(raw[i].clone());
        }
        i += 1;
    }

    let dir = dir.unwrap_or_else(util::default_log_dir);
    let Some(first) = rest.first().map(String::as_str) else {
        return ui::run(dir, 1000);
    };

    match first {
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            Ok(())
        }
        "-V" | "--version" => {
            println!("rogtop {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "tui" => {
            let mut interval_ms = 1000u64;
            let mut j = 1;
            while j < rest.len() {
                let (f, eq) = split_flag(&rest[j]);
                match f {
                    "--interval-ms" => interval_ms = parse_u64(next_val(&rest, &mut j, eq, f)?, f)?,
                    "-h" | "--help" => {
                        println!("Usage: rogtop tui [--interval-ms <MS>]");
                        return Ok(());
                    }
                    _ => return Err(format!("unknown option for tui: {}", rest[j])),
                }
                j += 1;
            }
            ui::run(dir, interval_ms)
        }
        "log" => {
            let mut interval_ms = 1000u64;
            let mut retention_days = 14u64;
            let mut max_mb = 1024u64;
            let mut idle_sync_s = 10u64;
            let mut j = 1;
            while j < rest.len() {
                let (f, eq) = split_flag(&rest[j]);
                match f {
                    "--interval-ms" => interval_ms = parse_u64(next_val(&rest, &mut j, eq, f)?, f)?,
                    "--retention-days" => {
                        retention_days = parse_u64(next_val(&rest, &mut j, eq, f)?, f)?
                    }
                    "--max-mb" => max_mb = parse_u64(next_val(&rest, &mut j, eq, f)?, f)?,
                    "--idle-sync-s" => idle_sync_s = parse_u64(next_val(&rest, &mut j, eq, f)?, f)?,
                    "-h" | "--help" => {
                        println!(
                            "Usage: rogtop log [--interval-ms <MS>] [--retention-days <DAYS>] [--max-mb <MIB>] [--idle-sync-s <SECS>]"
                        );
                        return Ok(());
                    }
                    _ => return Err(format!("unknown option for log: {}", rest[j])),
                }
                j += 1;
            }
            logger::run(logger::LogOpts {
                interval_ms,
                dir,
                retention_days,
                max_mb,
                idle_sync_s,
            })
        }
        "report" => {
            let mut boots = 8usize;
            let mut boot: Option<i64> = None;
            let mut minutes = 5.0f64;
            let mut j = 1;
            while j < rest.len() {
                let (f, eq) = split_flag(&rest[j]);
                match f {
                    "--boots" => boots = parse_usize(next_val(&rest, &mut j, eq, f)?, f)?,
                    "--boot" => boot = Some(parse_i64(next_val(&rest, &mut j, eq, f)?, f)?),
                    "--minutes" => minutes = parse_f64(next_val(&rest, &mut j, eq, f)?, f)?,
                    "-h" | "--help" => {
                        println!(
                            "Usage: rogtop report [--boots <N>] [--boot <IDX>] [--minutes <MIN>]"
                        );
                        return Ok(());
                    }
                    _ => return Err(format!("unknown option for report: {}", rest[j])),
                }
                j += 1;
            }
            report::report(&dir, boots, boot, minutes)
        }
        "now" => {
            let mut json = false;
            for arg in &rest[1..] {
                match arg.as_str() {
                    "--json" => json = true,
                    "-h" | "--help" => {
                        println!("Usage: rogtop now [--json]");
                        return Ok(());
                    }
                    _ => return Err(format!("unknown option for now: {arg}")),
                }
            }
            report::now(json)
        }
        "service" => {
            let Some(sub) = rest.get(1).map(String::as_str) else {
                println!("Usage: rogtop service <install|uninstall|status>");
                return Ok(());
            };
            match sub {
                "install" => {
                    let mut interval_ms = 1000u64;
                    let mut j = 2;
                    while j < rest.len() {
                        let (f, eq) = split_flag(&rest[j]);
                        match f {
                            "--interval-ms" => {
                                interval_ms = parse_u64(next_val(&rest, &mut j, eq, f)?, f)?
                            }
                            "-h" | "--help" => {
                                println!("Usage: rogtop service install [--interval-ms <MS>]");
                                return Ok(());
                            }
                            _ => {
                                return Err(format!(
                                    "unknown option for service install: {}",
                                    rest[j]
                                ));
                            }
                        }
                        j += 1;
                    }
                    service::install(interval_ms)
                }
                "uninstall" => service::uninstall(),
                "status" => service::status(&dir),
                "-h" | "--help" => {
                    println!("Usage: rogtop service <install|uninstall|status>");
                    Ok(())
                }
                _ => Err(format!("unknown service action: {sub}")),
            }
        }
        "snapshot" => {
            let mut tab = 1usize;
            let mut width = 180u16;
            let mut height = 50u16;
            let mut out = PathBuf::from("rogtop.svg");
            let mut j = 1;
            while j < rest.len() {
                let (f, eq) = split_flag(&rest[j]);
                match f {
                    "--tab" => tab = parse_usize(next_val(&rest, &mut j, eq, f)?, f)?,
                    "--width" => width = parse_u16(next_val(&rest, &mut j, eq, f)?, f)?,
                    "--height" => height = parse_u16(next_val(&rest, &mut j, eq, f)?, f)?,
                    "--out" => out = PathBuf::from(next_val(&rest, &mut j, eq, f)?),
                    "-h" | "--help" => {
                        println!(
                            "Usage: rogtop snapshot [--tab 1..4] [--width <W>] [--height <H>] [--out <PATH>]"
                        );
                        return Ok(());
                    }
                    _ => return Err(format!("unknown option for snapshot: {}", rest[j])),
                }
                j += 1;
            }
            ui::snapshot::snapshot(dir, tab, width, height, &out)
        }
        other => Err(format!(
            "unknown command: {other}\nRun `rogtop --help` for usage."
        )),
    }
}

fn main() {
    if let Err(e) = run_cli() {
        eprintln!("rogtop: {e}");
        std::process::exit(1);
    }
}
