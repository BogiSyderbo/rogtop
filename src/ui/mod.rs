//! Interactive dashboard: zero-dependency ANSI cell buffer, single-threaded poll() loop,
//! no animations or GUI effects, simple black-and-white ROG pixel art.

pub mod art;
pub mod canvas;
mod dash;
mod forensics_tab;
mod sensors;
pub mod snapshot;
mod system;

use crate::control::{self, AsusInfo, Level, Outcome, Target};
use crate::forensics::{self, BootRecord};
use crate::hist::{self, HistPoint, LogTail};
use crate::logger::find_log_for_boot;
use crate::sample::{GpuState, Sample, Sampler};
use crate::service;
use crate::sys::{self, PollFd, RawTerm, WakePipe, WakeWriter};
use crate::util::*;
use canvas::*;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const TABS: [&str; 4] = ["DASH", "SENSORS", "FORENSICS", "SYSTEM"];
const HIST_MAX_S: f64 = 900.0;
const WINDOWS: [f64; 3] = [60.0, 300.0, 900.0];
const TELE_MINUTES: [f64; 3] = [5.0, 10.0, 30.0];
const RATES: [u64; 5] = [250, 500, 1000, 2000, 5000];

enum BgMsg {
    Boots(Result<Vec<BootRecord>>),
    Service(Option<bool>),
    AsusInfo(AsusInfo),
    Applied(Outcome),
}

type BgQueue = Arc<Mutex<Vec<BgMsg>>>;

fn push_bg(q: &BgQueue, wake: WakeWriter, msg: BgMsg) {
    if let Ok(mut v) = q.lock() {
        v.push(msg);
    }
    wake.wake();
}

#[derive(Default)]
pub struct LoggerStatus {
    pub file: Option<PathBuf>,
    pub age_s: Option<f64>,
    pub size: u64,
}

/// A pending (not yet applied) change on the SYSTEM tab.
pub struct Edit {
    pub target: Target,
    pub value: String,
    pub orig: String,
}

/// SYSTEM tab controls: selection, pending edit, asusd state, last result.
#[derive(Default)]
pub struct ControlsUi {
    pub sel: Option<Target>,
    pub edit: Option<Edit>,
    pub info: Option<AsusInfo>,
    info_loading: bool,
    /// (profile, on AC) when `info` was queried: tuning state depends on both
    info_key: Option<(Option<String>, Option<bool>)>,
    /// "setting = value" while asusctl runs
    pub busy: Option<String>,
    pub status: Option<(Level, String)>,
}

pub struct Telemetry {
    pub boot_id: String,
    pub tail: LogTail,
}

pub struct App {
    pub tab: usize,
    pub sampler: Sampler,
    pub sample: Option<Sample>,
    pub hist: VecDeque<HistPoint>,
    pub window_s: f64,
    pub paused: bool,
    pub interval_ms: u64,
    pub help: bool,
    pub log_dir: PathBuf,
    pub boot_id: String,
    pub logger: LoggerStatus,
    pub service_active: Option<bool>,
    pub boots: Vec<BootRecord>,
    pub boots_loaded: bool,
    pub boots_loading: bool,
    pub boots_err: Option<String>,
    pub boot_sel: usize,
    pub tele: Option<Telemetry>,
    pub tele_min: f64,
    pub sensors_scroll: usize,
    pub minmax: HashMap<String, (f64, f64)>,
    pub peaks: HashMap<&'static str, f64>,
    pub fan_max: f64,
    pub quit: bool,
    pub prefilled: usize,
    pub controls: ControlsUi,
    service_pending: bool,
    last_service_check: Option<Instant>,
}

impl App {
    pub fn new(log_dir: PathBuf, interval_ms: u64) -> App {
        App {
            tab: 0,
            sampler: Sampler::new(),
            sample: None,
            hist: VecDeque::new(),
            window_s: 300.0,
            paused: false,
            interval_ms: interval_ms.clamp(100, 60_000),
            help: false,
            log_dir,
            boot_id: boot_id(),
            logger: LoggerStatus::default(),
            service_active: None,
            boots: Vec::new(),
            boots_loaded: false,
            boots_loading: false,
            boots_err: None,
            boot_sel: 0,
            tele: None,
            tele_min: 10.0,
            sensors_scroll: 0,
            minmax: HashMap::new(),
            peaks: HashMap::new(),
            fan_max: 0.0,
            quit: false,
            prefilled: 0,
            controls: ControlsUi::default(),
            service_pending: false,
            last_service_check: None,
        }
    }

    /// Seed the charts with this boot's recent logger rows, so history is there on launch.
    pub fn prefill_history(&mut self) {
        if let Some(f) = find_log_for_boot(&self.log_dir, &self.boot_id) {
            if let Ok(t) = hist::parse_log_tail(&f, HIST_MAX_S) {
                self.prefilled = t.rows.len();
                self.hist.extend(t.rows);
            }
            self.logger.file = Some(f);
        }
    }

    pub fn peak(&self, k: &str) -> Option<f64> {
        self.peaks.get(k).copied()
    }

    fn bump(&mut self, k: &'static str, v: Option<f64>) {
        if let Some(v) = v {
            let e = self.peaks.entry(k).or_insert(v);
            *e = e.max(v);
        }
    }

    pub fn take_sample(&mut self) {
        self.sampler.want_raw = self.tab == 1;
        let mut s = self.sample.take().unwrap_or_default();
        self.sampler.sample_into(&mut s);

        if self.sampler.want_raw {
            for d in &self.sampler.raw {
                for ch in &d.chans {
                    if let Some(v) = ch.value {
                        let e = self
                            .minmax
                            .entry(format!("{}/{}", d.hwmon, ch.id))
                            .or_insert((v, v));
                        e.0 = e.0.min(v);
                        e.1 = e.1.max(v);
                    }
                }
            }
        }

        let hp = HistPoint::from_sample(&s);
        let f = |v: Option<f32>| v.map(|x| x as f64);
        self.bump("junction", f(hp.junction));
        self.bump("edge", f(hp.edge));
        self.bump("mem", f(hp.mem));
        self.bump("tctl", f(hp.tctl));
        self.bump("core", f(hp.core_tmax));
        self.bump("igpu", f(hp.igpu));
        self.bump("acpi", f(hp.acpi));
        self.bump("nvme", s.nvme_temp);
        self.bump("wifi", s.wifi_temp);
        self.bump("dgpu_w", f(hp.dgpu_w));
        self.bump("apu_w", f(hp.apu_w));
        self.fan_max = self
            .fan_max
            .max(s.fan_cpu.unwrap_or(0) as f64)
            .max(s.fan_gpu.unwrap_or(0) as f64);
        if self.hist.back().is_none_or(|b| hp.t > b.t) {
            self.hist.push_back(hp);
        }
        let newest = self.hist.back().map(|b| b.t).unwrap_or(0.0);
        while self.hist.front().is_some_and(|p| p.t < newest - HIST_MAX_S) || self.hist.len() > 6000
        {
            self.hist.pop_front();
        }
        self.sample = Some(s);
    }

    pub fn on_boots(&mut self, r: Result<Vec<BootRecord>>) {
        self.boots_loading = false;
        self.boots_loaded = true;
        match r {
            Ok(b) => {
                let prev_sel_id = self.boots.get(self.boot_sel).map(|b| b.boot_id.clone());
                self.boots = b;
                self.boots_err = None;
                self.boot_sel = prev_sel_id
                    .and_then(|id| self.boots.iter().position(|b| b.boot_id == id))
                    .unwrap_or(if self.boots.len() > 1 { 1 } else { 0 });
                self.load_tele();
            }
            Err(e) => self.boots_err = Some(e),
        }
    }

    pub fn load_tele(&mut self) {
        self.tele = None;
        let Some(b) = self.boots.get(self.boot_sel) else {
            return;
        };
        let Some(f) = &b.log_file else { return };
        if let Ok(tail) = hist::parse_log_tail(f, self.tele_min * 60.0) {
            self.tele = Some(Telemetry {
                boot_id: b.boot_id.clone(),
                tail,
            });
        }
    }

    /// Cheap stat() of the cached boot log file; only scans directory if unknown/gone.
    pub fn update_logger(&mut self) {
        let mut meta = self
            .logger
            .file
            .as_ref()
            .and_then(|f| std::fs::metadata(f).ok());
        if meta.is_none() {
            self.logger.file = find_log_for_boot(&self.log_dir, &self.boot_id);
            meta = self
                .logger
                .file
                .as_ref()
                .and_then(|f| std::fs::metadata(f).ok());
        }
        self.logger.size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        self.logger.age_s = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .map(|d| d.as_secs_f64());
    }

    pub fn logger_recording(&self) -> bool {
        self.logger.age_s.is_some_and(|a| a < 5.0)
    }

    fn maybe_spawn_bg(&mut self, bg: &BgQueue, wake: WakeWriter) {
        // Lazy forensics scan: only run once the user opens Tab 3 (FORENSICS).
        if self.tab == 2 && !self.boots_loaded && !self.boots_loading {
            self.boots_loading = true;
            spawn_scan(Arc::clone(bg), wake, self.log_dir.clone());
        }
        // asusd state for the controls panel: on opening SYSTEM, and again whenever the live
        // profile or the power source changes (PPT tuning is per profile and AC/battery).
        if self.tab == 3 && !self.controls.info_loading {
            let key = self
                .sample
                .as_ref()
                .map(|s| (s.profile.clone(), s.power.ac_online));
            if self.controls.info.is_none() || self.controls.info_key != key {
                self.controls.info_loading = true;
                self.controls.info_key = key;
                spawn_asus_info(Arc::clone(bg), wake);
            }
        }
        // Only check systemd service status if on SYSTEM tab or logger isn't actively writing.
        let need_svc = self.tab == 3 || !self.logger_recording();
        let due = self
            .last_service_check
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30));
        if need_svc && due && !self.service_pending {
            self.service_pending = true;
            self.last_service_check = Some(Instant::now());
            spawn_service_check(Arc::clone(bg), wake);
        }
    }

    fn handle_key(&mut self, key: Key, bg: &BgQueue, wake: WakeWriter) -> bool {
        let mut rate_changed = false;
        if key == Key::CtrlC {
            self.quit = true;
            return false;
        }
        if self.help {
            if matches!(key, Key::Esc | Key::Enter | Key::Char('?' | 'h' | 'q')) {
                self.help = false;
            }
            return false;
        }
        if self.tab == 3 && self.controls_key(key, bg, wake) {
            self.maybe_spawn_bg(bg, wake);
            return false;
        }
        let prev_tab = self.tab;
        match key {
            Key::Char('q') | Key::Esc => self.quit = true,
            Key::Char('?' | 'h') => self.help = true,
            Key::Char(c @ '1'..='4') => self.tab = c as usize - '1' as usize,
            Key::Tab | Key::Right => self.tab = (self.tab + 1) % TABS.len(),
            Key::BackTab | Key::Left => self.tab = (self.tab + TABS.len() - 1) % TABS.len(),
            Key::Char(' ' | 'p') => self.paused = !self.paused,
            Key::Char('+' | '=') | Key::Char('-' | '_') => {
                let faster = matches!(key, Key::Char('+' | '='));
                let i = RATES
                    .iter()
                    .position(|&r| r >= self.interval_ms)
                    .unwrap_or(2);
                let i = if faster {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(RATES.len() - 1)
                };
                self.interval_ms = RATES[i];
                rate_changed = true;
            }
            Key::Char('w') => {
                if self.tab == 2 {
                    let i = TELE_MINUTES
                        .iter()
                        .position(|&m| m == self.tele_min)
                        .unwrap_or(0);
                    self.tele_min = TELE_MINUTES[(i + 1) % TELE_MINUTES.len()];
                    self.load_tele();
                } else {
                    let i = WINDOWS
                        .iter()
                        .position(|&w| w == self.window_s)
                        .unwrap_or(0);
                    self.window_s = WINDOWS[(i + 1) % WINDOWS.len()];
                }
            }
            Key::Char('r') if self.tab == 2 && !self.boots_loading => {
                self.boots_loading = true;
                spawn_scan(Arc::clone(bg), wake, self.log_dir.clone());
            }
            Key::Up | Key::Char('k') => self.scroll(-1),
            Key::Down | Key::Char('j') => self.scroll(1),
            Key::PageUp => self.scroll(-10),
            Key::PageDown => self.scroll(10),
            Key::Home | Key::Char('g') => self.scroll(-10_000),
            Key::End | Key::Char('G') => self.scroll(10_000),
            _ => {}
        }
        // If switched to SENSORS tab and we don't have raw hwmon data yet, read immediately.
        if self.tab == 1 && prev_tab != 1 && self.sampler.raw.is_empty() && !self.paused {
            self.take_sample();
        }
        self.maybe_spawn_bg(bg, wake);
        rate_changed
    }

    /// SYSTEM tab keys. Returns true when the key was consumed. While a value is being
    /// edited every key is consumed, so nothing else (tab switch, rate, quit) can fire.
    fn controls_key(&mut self, key: Key, bg: &BgQueue, wake: WakeWriter) -> bool {
        let list = control::build(
            &self.sampler.statics,
            self.controls.info.as_ref(),
            self.sample.as_ref(),
        );
        let ui = &mut self.controls;

        if let Some(mut ed) = ui.edit.take() {
            // the control can vanish (e.g. attribute gone): dropping the edit cancels it
            let Some(c) = list.iter().find(|c| c.target == ed.target) else {
                return true;
            };
            match key {
                Key::Esc | Key::Char('q') => return true,
                Key::Left | Key::Char('-' | '_' | 'h') => ed.value = c.step(&ed.value, -1),
                Key::Right | Key::Char('+' | '=' | 'l') => ed.value = c.step(&ed.value, 1),
                Key::PageUp => ed.value = c.step(&ed.value, 5),
                Key::PageDown => ed.value = c.step(&ed.value, -5),
                Key::Home => ed.value = c.step(&ed.value, i64::MIN),
                Key::End => ed.value = c.step(&ed.value, i64::MAX),
                Key::Char('d') => {
                    if let Some(d) = c.default_value() {
                        ed.value = d;
                    }
                }
                Key::Enter => {
                    if ed.value.eq_ignore_ascii_case(&ed.orig) {
                        ui.status = Some((Level::Ok, format!("{}: unchanged", c.label.trim())));
                        return true;
                    }
                    let shown = c.value_label(&ed.value);
                    ui.busy = Some(format!("{} = {shown}", c.label.trim()));
                    ui.status = None;
                    let hw = &self.sampler.hw;
                    let paths = control::Paths {
                        platform_profile: hw.platform_profile.clone(),
                        battery: hw.battery.clone(),
                        fan_curves: hw.fan_curves.clone(),
                        armoury: hw.armoury.clone(),
                    };
                    spawn_apply(
                        Arc::clone(bg),
                        wake,
                        ed.target.clone(),
                        c.label.clone(),
                        ed.value.clone(),
                        shown,
                        paths,
                    );
                    return true;
                }
                _ => {}
            }
            ui.edit = Some(ed);
            return true;
        }

        let editable: Vec<&control::Control> = list.iter().filter(|c| c.editable()).collect();
        if editable.is_empty() {
            return false;
        }
        let cur = ui
            .sel
            .as_ref()
            .and_then(|t| editable.iter().position(|c| &c.target == t))
            .unwrap_or(0);
        let mut select = |i: usize| ui.sel = Some(editable[i].target.clone());
        match key {
            Key::Up | Key::Char('k') => select(cur.saturating_sub(1)),
            Key::Down | Key::Char('j') => select((cur + 1).min(editable.len() - 1)),
            Key::Home | Key::Char('g') => select(0),
            Key::End | Key::Char('G') => select(editable.len() - 1),
            Key::Enter | Key::Char('e') => {
                let c = editable[cur];
                ui.sel = Some(c.target.clone());
                if ui.busy.is_some() {
                    ui.status = Some((Level::Warn, "still applying the last change".into()));
                } else if let Some(err) = ui.info.as_ref().and_then(|i| i.error.clone()) {
                    ui.status = Some((Level::Err, err));
                } else if ui.info.as_ref().is_none_or(|i| !i.available) {
                    ui.status = Some((Level::Warn, "still asking asusd for its state".into()));
                } else {
                    let v = c.start_value();
                    ui.edit = Some(Edit {
                        target: c.target.clone(),
                        orig: c.current.clone().unwrap_or_else(|| v.clone()),
                        value: v,
                    });
                }
            }
            _ => return false,
        }
        true
    }

    fn on_applied(&mut self, o: Outcome) {
        self.controls.busy = None;
        self.controls.status = Some((o.level, o.msg));
        self.controls.info = Some(o.info);
        if let Some(s) = self.sample.as_mut() {
            self.sampler.refresh_after_change(s);
            // o.info was queried after the change: key it to the new state, so a profile
            // switch doesn't trigger a second, redundant asusd query
            self.controls.info_key = Some((s.profile.clone(), s.power.ac_online));
        }
    }

    fn scroll(&mut self, d: i64) {
        match self.tab {
            1 => self.sensors_scroll = (self.sensors_scroll as i64 + d).max(0) as usize,
            2 if !self.boots.is_empty() => {
                let n = self.boots.len() as i64;
                let new = (self.boot_sel as i64 + d).clamp(0, n - 1) as usize;
                if new != self.boot_sel {
                    self.boot_sel = new;
                    self.load_tele();
                }
            }
            _ => {}
        }
    }
}

fn spawn_scan(bg: BgQueue, wake: WakeWriter, dir: PathBuf) {
    thread::spawn(move || {
        let r = forensics::scan(32, &dir);
        push_bg(&bg, wake, BgMsg::Boots(r));
    });
}

fn spawn_asus_info(bg: BgQueue, wake: WakeWriter) {
    thread::spawn(move || {
        push_bg(&bg, wake, BgMsg::AsusInfo(control::query_info()));
    });
}

fn spawn_apply(
    bg: BgQueue,
    wake: WakeWriter,
    target: Target,
    label: String,
    value: String,
    shown: String,
    paths: control::Paths,
) {
    thread::spawn(move || {
        let o = control::apply(&target, &label, &value, &shown, &paths);
        push_bg(&bg, wake, BgMsg::Applied(o));
    });
}

fn spawn_service_check(bg: BgQueue, wake: WakeWriter) {
    thread::spawn(move || {
        push_bg(&bg, wake, BgMsg::Service(service::is_active()));
    });
}

// ──────────────────────── keyboard input parser ────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Char(char),
    CtrlC,
    Esc,
    Enter,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Unknown,
}

fn parse_keys(buf: &[u8], out: &mut Vec<Key>) {
    out.clear();
    let mut i = 0;
    while i < buf.len() {
        match buf[i] {
            3 => {
                out.push(Key::CtrlC);
                i += 1;
            }
            9 => {
                out.push(Key::Tab);
                i += 1;
            }
            10 | 13 => {
                out.push(Key::Enter);
                i += 1;
            }
            27 => {
                if i + 1 >= buf.len() {
                    out.push(Key::Esc);
                    i += 1;
                } else if buf[i + 1] == b'[' {
                    // CSI sequence
                    let mut j = i + 2;
                    while j < buf.len() && !(0x40..=0x7e).contains(&buf[j]) {
                        j += 1;
                    }
                    if j < buf.len() {
                        let params = &buf[i + 2..j];
                        let k = match buf[j] {
                            b'A' => Key::Up,
                            b'B' => Key::Down,
                            b'C' => Key::Right,
                            b'D' => Key::Left,
                            b'H' => Key::Home,
                            b'F' => Key::End,
                            b'Z' => Key::BackTab,
                            b'~' => match params {
                                b"5" => Key::PageUp,
                                b"6" => Key::PageDown,
                                b"1" | b"7" => Key::Home,
                                b"4" | b"8" => Key::End,
                                _ => Key::Unknown,
                            },
                            _ => Key::Unknown,
                        };
                        out.push(k);
                        i = j + 1;
                    } else {
                        i = buf.len();
                    }
                } else if buf[i + 1] == b'O' && i + 2 < buf.len() {
                    let k = match buf[i + 2] {
                        b'A' => Key::Up,
                        b'B' => Key::Down,
                        b'C' => Key::Right,
                        b'D' => Key::Left,
                        b'H' => Key::Home,
                        b'F' => Key::End,
                        _ => Key::Unknown,
                    };
                    out.push(k);
                    i += 3;
                } else {
                    out.push(Key::Esc);
                    i += 1;
                }
            }
            b if b < 0x80 => {
                out.push(Key::Char(b as char));
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
}

// ──────────────────────── main event loop ────────────────────────

pub fn run(log_dir: PathBuf, interval_ms: u64) -> Result<()> {
    // Restore the terminal on panic (panic = "abort" skips Drop) and on
    // SIGTERM/SIGINT/SIGHUP (handled as a normal quit instead of dying in raw mode).
    sys::install_panic_restore();
    sys::install_winch_handler();
    sys::install_stop_handlers();
    let wake_pipe = WakePipe::new().ok_or("creating wake pipe")?;
    wake_pipe.wake_on_signals();
    let wake = wake_pipe.writer();
    let bg: BgQueue = Arc::new(Mutex::new(Vec::new()));

    let mut app = App::new(log_dir, interval_ms);
    app.prefill_history();
    app.update_logger();
    app.maybe_spawn_bg(&bg, wake);
    app.take_sample(); // prime CPU deltas & initial metrics

    let _raw = RawTerm::enter().ctx("entering terminal raw mode")?;

    let (w, h) = sys::term_size();
    let mut cur = Canvas::new(w, h);
    let mut prev = Canvas::new(0, 0);
    let mut ansi_buf = Vec::with_capacity(8192);
    let mut in_buf = [0u8; 64];
    let mut keys = Vec::with_capacity(8);

    // Take the second sample quickly (250ms) so CPU utilisation deltas populate right away.
    let mut next_sample = Instant::now() + Duration::from_millis(250);
    let mut dirty = true;
    let mut full_redraw = true;

    let mut pfds = [
        PollFd {
            fd: 0,
            events: sys::POLLIN,
            revents: 0,
        },
        PollFd {
            fd: wake_pipe.read_fd(),
            events: sys::POLLIN,
            revents: 0,
        },
    ];

    loop {
        if sys::stop_requested() {
            break;
        }
        if sys::take_resized() {
            let (nw, nh) = sys::term_size();
            cur.resize_clear(nw, nh);
            full_redraw = true;
            dirty = true;
        }

        if let Ok(mut msgs) = bg.lock() {
            for msg in msgs.drain(..) {
                match msg {
                    BgMsg::Boots(r) => app.on_boots(r),
                    BgMsg::Service(s) => {
                        app.service_active = s;
                        app.service_pending = false;
                    }
                    BgMsg::AsusInfo(i) => {
                        app.controls.info_loading = false;
                        app.controls.info = Some(i);
                    }
                    BgMsg::Applied(o) => app.on_applied(o),
                }
                dirty = true;
            }
        }

        let now = Instant::now();
        if !app.paused && now >= next_sample {
            app.take_sample();
            app.update_logger();
            app.maybe_spawn_bg(&bg, wake);
            let step = Duration::from_millis(app.interval_ms);
            next_sample += step;
            if next_sample <= Instant::now() {
                next_sample = Instant::now() + step;
            }
            dirty = true;
        }

        if dirty {
            cur.clear();
            draw(&mut cur, &mut app);
            cur.flush_diff(&mut prev, &mut ansi_buf, full_redraw);
            if !ansi_buf.is_empty() {
                let mut stdout = io::stdout().lock();
                stdout.write_all(&ansi_buf).ctx("writing frame")?;
                stdout.flush().ctx("flushing frame")?;
            }
            dirty = false;
            full_redraw = false;
        }

        let timeout_ms = if app.paused {
            -1 // zero wakeups while paused!
        } else {
            let rem = next_sample.saturating_duration_since(Instant::now());
            rem.as_millis().min(i32::MAX as u128).max(1) as i32
        };

        pfds[0].revents = 0;
        pfds[1].revents = 0;
        let rc = sys::poll_fds(&mut pfds, timeout_ms);
        if rc > 0 {
            if pfds[1].revents & sys::POLLIN != 0 {
                wake_pipe.drain();
            }
            if pfds[0].revents & sys::POLLIN != 0 {
                let n = sys::read_fd(0, &mut in_buf);
                if n == 0 {
                    // stdin EOF
                    break;
                }
                parse_keys(&in_buf[..n], &mut keys);
                for &k in &keys {
                    let rate_changed = app.handle_key(k, &bg, wake);
                    if rate_changed && !app.paused {
                        next_sample = Instant::now() + Duration::from_millis(app.interval_ms);
                    }
                    dirty = true;
                }
            }
        }

        if app.quit || sys::stop_requested() {
            break;
        }
    }
    Ok(())
}

// ───────────────────────────── drawing ─────────────────────────────

pub fn draw(c: &mut Canvas, app: &mut App) {
    let area = Rect::new(0, 0, c.w, c.h);
    if area.w < 80 || area.h < 24 {
        let msg = format!("terminal {}x{} - needs at least 80x24", area.w, area.h);
        let cy = area.h / 2;
        c.puts(
            area.w.saturating_sub(6) / 2,
            cy.saturating_sub(1),
            area.w,
            "ROGTOP",
            Style::WHITE_BOLD,
        );
        c.puts(
            area.w.saturating_sub(msg.len() as u16) / 2,
            cy,
            area.w,
            &msg,
            Style::PLAIN,
        );
        return;
    }

    let big = area.h >= 38 && area.w >= 110;
    let hdr_h = if big { 7 } else { 1 };
    let header = Rect::new(0, 0, area.w, hdr_h);
    let tabs = Rect::new(0, hdr_h, area.w, 1);
    let body = Rect::new(0, hdr_h + 1, area.w, area.h.saturating_sub(hdr_h + 2));
    let footer = Rect::new(0, area.h - 1, area.w, 1);

    if big {
        draw_header_big(c, app, header);
    } else {
        draw_header_compact(c, app, header);
    }
    draw_tabs(c, app, tabs);
    match app.tab {
        0 => dash::draw(c, app, body),
        1 => sensors::draw(c, app, body),
        2 => forensics_tab::draw(c, app, body),
        _ => system::draw(c, app, body),
    }
    draw_footer(c, app, footer);
    if app.help {
        draw_help(c, area);
    }
}

fn profile_style(p: Option<&str>) -> Style {
    match p.unwrap_or("unknown") {
        "quiet" | "low-power" => Style::bold(Color::Cyan),
        "balanced" => Style::bold(Color::Yellow),
        "performance" => Style::bold(Color::Red),
        _ => Style::DIM,
    }
}

fn mux_text(app: &App) -> &'static str {
    if app
        .sampler
        .statics
        .attr("dgpu_disable")
        .is_some_and(|a| a.current == "1")
    {
        return "dGPU disabled";
    }
    match app
        .sampler
        .statics
        .attr("gpu_mux_mode")
        .map(|a| a.current.as_str())
    {
        Some("0") => "MUX dGPU-direct",
        Some("1") => "MUX hybrid",
        _ => "MUX ?",
    }
}

fn draw_logger_status(c: &mut Canvas, app: &App, mut x: u16, y: u16, mx: u16) -> u16 {
    if app.logger_recording() {
        x = c.puts(x, y, mx, "● REC", Style::bold(Color::Red));
        c.puts(
            x,
            y,
            mx,
            &format!(" {}", human_bytes(app.logger.size)),
            Style::DIM,
        )
    } else if app.service_active == Some(true) {
        c.puts(
            x,
            y,
            mx,
            "◐ service up, waiting for data",
            Style::fg(Color::Yellow),
        )
    } else {
        x = c.puts(x, y, mx, "○ LOGGER OFF", Style::bold(Color::Yellow));
        c.puts(x, y, mx, "  rogtop service install", Style::DIM)
    }
}

fn draw_header_big(c: &mut Canvas, app: &App, area: Rect) {
    // Simple black-and-white ROG pixel art logo on the left
    art::draw_logo(c, area.x + 1, area.y);

    let ix = area.x + 1 + art::LOGO_W + 3;
    let mx = area.right().saturating_sub(1);
    let hw = &app.sampler.hw;
    let s = app.sample.as_ref();
    let pol = &app.sampler.statics.cpu;

    // Row 0: title + clock
    {
        let y = area.y;
        let mut x = c.puts(ix, y, mx, "ROGTOP", Style::WHITE_BOLD);
        x = c.puts(
            x,
            y,
            mx,
            &format!(" v{}", env!("CARGO_PKG_VERSION")),
            Style::DIM,
        );
        c.puts(
            x,
            y,
            mx,
            "  ── thermal telemetry · background logger · crash forensics",
            Style::DIM,
        );
        c.puts_right(
            Rect::new(ix, y, mx.saturating_sub(ix), 1),
            y,
            &fmt_hms(now_s()),
            Style::BOLD,
        );
    }
    // Row 1: SYS
    {
        let y = area.y + 1;
        let mut x = c.puts(ix, y, mx, "SYS  ", Style::DIM);
        x = c.puts(x, y, mx, &hw.product, Style::PLAIN);
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(x, y, mx, "BIOS ", Style::DIM);
        x = c.puts(x, y, mx, &hw.bios, Style::PLAIN);
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(x, y, mx, "host ", Style::DIM);
        c.puts(x, y, mx, &hw.hostname, Style::PLAIN);
    }
    // Row 2: CPU
    {
        let y = area.y + 2;
        let mut x = c.puts(ix, y, mx, "CPU  ", Style::DIM);
        x = c.puts(x, y, mx, hw.cpu_short(), Style::PLAIN);
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(
            x,
            y,
            mx,
            &format!("{}C/{}T", hw.ncores, hw.ncpu),
            Style::PLAIN,
        );
        if let Some(d) = &pol.driver {
            x = c.puts(x, y, mx, " │ ", Style::DIM);
            x = c.puts(x, y, mx, d, Style::PLAIN);
            if let Some(p) = &pol.pstate {
                x = c.puts(x, y, mx, &format!(" {p}"), Style::DIM);
            }
            if let Some(e) = &pol.epp {
                c.puts(x, y, mx, &format!(" · epp {e}"), Style::DIM);
            }
        }
    }
    // Row 3: GPU
    {
        let y = area.y + 3;
        let dgpu_state = s.and_then(|s| s.dgpu.as_ref()).map(|g| g.state);
        let (st_txt, st_col) = match dgpu_state {
            Some(GpuState::Active) => ("active", Color::Green),
            Some(GpuState::IdlePoll) => ("idle", Color::Yellow),
            Some(GpuState::Suspended) => ("D3cold", Color::Cyan),
            _ => ("?", Color::Default),
        };
        let mut x = c.puts(ix, y, mx, "GPU  ", Style::DIM);
        if let Some(d) = &hw.dgpu {
            x = c.puts(x, y, mx, d.short_name(), Style::PLAIN);
            x = c.puts(
                x,
                y,
                mx,
                &format!(" [{}] ", d.pci.trim_start_matches("0000:")),
                Style::DIM,
            );
            x = c.puts(x, y, mx, st_txt, Style::bold(st_col));
        }
        if let Some(i) = &hw.igpu {
            x = c.puts(x, y, mx, " │ ", Style::DIM);
            x = c.puts(x, y, mx, i.short_name(), Style::PLAIN);
            x = c.puts(
                x,
                y,
                mx,
                &format!(" [{}]", i.pci.trim_start_matches("0000:")),
                Style::DIM,
            );
        }
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        c.puts(x, y, mx, mux_text(app), Style::PLAIN);
    }
    // Row 4: OS
    {
        let y = area.y + 4;
        let mut x = c.puts(ix, y, mx, "OS   ", Style::DIM);
        x = c.puts(x, y, mx, &hw.os, Style::PLAIN);
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(x, y, mx, &hw.kernel, Style::PLAIN);
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(x, y, mx, "up ", Style::DIM);
        let up = s.map(|s| s.uptime_s).unwrap_or_else(uptime_s);
        c.puts(x, y, mx, &fmt_dur(up), Style::PLAIN);
    }
    // Row 5: PWR + LOG
    {
        let y = area.y + 5;
        let p = s.map(|s| &s.power);
        let prof = s.and_then(|s| s.profile.as_deref());
        let mut x = c.puts(ix, y, mx, "PWR  ", Style::DIM);
        x = c.puts(
            x,
            y,
            mx,
            &format!("[{}]", prof.unwrap_or("unknown").to_ascii_uppercase()),
            profile_style(prof),
        );
        x = c.puts(x, y, mx, " ", Style::PLAIN);
        x = match p.and_then(|p| p.ac_online) {
            Some(true) => c.puts(x, y, mx, "AC", Style::bold(Color::Green)),
            Some(false) => c.puts(x, y, mx, "BATTERY", Style::bold(Color::Yellow)),
            None => c.puts(x, y, mx, "?", Style::DIM),
        };
        if let Some(pct) = p.and_then(|p| p.bat_pct) {
            x = c.puts(x, y, mx, &format!("  bat {pct:.0}%"), Style::DIM);
            if let Some(l) = app.sampler.statics.bat_limit {
                x = c.puts(x, y, mx, &format!(" (limit {l}%)"), Style::DIM);
            }
        }
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(x, y, mx, "LOG ", Style::DIM);
        draw_logger_status(c, app, x, y, mx);
    }
    // Row 6: plain static horizontal rule (no scanner animation)
    {
        let y = area.y + 6;
        c.hline(area.x, y, area.w, '─', Style::DIM);
        let lbl = format!(
            " sample {:.2}s · history {} ",
            app.interval_ms as f64 / 1000.0,
            app.hist.len()
        );
        let lw = lbl.chars().count() as u16;
        if lw + 4 < area.w {
            let x = area.right() - lw - 2;
            c.puts(x, y, area.right(), &lbl, Style::DIM);
        }
    }
}

fn draw_header_compact(c: &mut Canvas, app: &App, area: Rect) {
    let s = app.sample.as_ref();
    let y = area.y;
    let mx = area.right().saturating_sub(9);
    let mut x = c.puts(area.x, y, mx, " ROGTOP", Style::WHITE_BOLD);
    x = c.puts(x, y, mx, " │ ", Style::DIM);
    x = c.puts(x, y, mx, &app.sampler.hw.board, Style::PLAIN);
    x = c.puts(x, y, mx, " │ ", Style::DIM);
    let prof = s.and_then(|s| s.profile.as_deref());
    x = c.puts(
        x,
        y,
        mx,
        &format!("[{}]", prof.unwrap_or("unknown").to_uppercase()),
        profile_style(prof),
    );
    x = c.puts(x, y, mx, " │ ", Style::DIM);
    x = match s.and_then(|s| s.power.ac_online) {
        Some(true) => c.puts(x, y, mx, "AC", Style::bold(Color::Green)),
        Some(false) => c.puts(x, y, mx, "BAT", Style::bold(Color::Yellow)),
        None => x,
    };
    x = c.puts(x, y, mx, " │ ", Style::DIM);
    draw_logger_status(c, app, x, y, mx);
    c.puts_right(area, y, &fmt_hms(now_s()), Style::BOLD);
}

fn draw_tabs(c: &mut Canvas, app: &App, area: Rect) {
    let y = area.y;
    let mx = area.right();
    let mut x = area.x + 1;
    for (i, name) in TABS.iter().enumerate() {
        let t = format!(" {} {} ", i + 1, name);
        let st = if i == app.tab {
            Style::REV_BOLD
        } else {
            Style::DIM
        };
        x = c.puts(x, y, mx, &t, st);
        x = c.puts(x, y, mx, " ", Style::PLAIN);
    }
    let right = if app.tab == 2 {
        format!(
            "{}telemetry window {:.0} min ",
            if app.paused { "[PAUSED]  " } else { "" },
            app.tele_min
        )
    } else {
        format!(
            "{}chart window {:.0}s ",
            if app.paused { "[PAUSED]  " } else { "" },
            app.window_s
        )
    };
    c.puts_right(
        area,
        y,
        &right,
        if app.paused {
            Style::bold(Color::Yellow)
        } else {
            Style::DIM
        },
    );
}

fn draw_footer(c: &mut Canvas, app: &App, area: Rect) {
    let y = area.y;
    let mx = area.right();
    let mut keys: Vec<(&str, &str)> = vec![
        ("q", "quit"),
        ("1-4", "tabs"),
        ("spc", "pause"),
        ("+/-", "rate"),
        ("w", "window"),
    ];
    match app.tab {
        1 => keys.push(("↑↓", "scroll")),
        2 => keys.extend([("↑↓", "select boot"), ("r", "rescan")]),
        3 if app.controls.edit.is_some() => {
            keys = vec![
                ("←→", "adjust"),
                ("PgUp/Dn", "±5"),
                ("d", "default"),
                ("enter", "apply"),
                ("esc", "cancel"),
            ];
        }
        3 => keys.extend([("↑↓", "select setting"), ("enter", "edit")]),
        _ => {}
    }
    keys.push(("?", "help"));

    let mut x = area.x + 1;
    for (k, d) in keys {
        x = c.puts(x, y, mx, k, Style::WHITE_BOLD);
        x = c.puts(x, y, mx, &format!(" {d}  "), Style::DIM);
    }
    const SRC: &str = "hwmon · gpu_metrics · journal ";
    // only when it fits: never overwrite the key hints
    if x as usize + SRC.chars().count() < mx as usize {
        c.puts_right(area, y, SRC, Style::DIM);
    }
}

fn draw_help(c: &mut Canvas, area: Rect) {
    let r = area.centered(82, 28);
    c.fill_rect(r, ' ', Style::PLAIN);
    let inner = c.draw_box(r, "HELP", &[(" esc closes ", Style::DIM)]);
    if inner.h < 10 || inner.w < 40 {
        return;
    }
    art::draw_logo(c, inner.x + 2, inner.y + 1);
    let lx = inner.x + 2 + art::LOGO_W + 3;
    let mx = inner.right();
    c.puts(lx, inner.y + 2, mx, "ROGTOP", Style::WHITE_BOLD);
    c.puts(
        lx,
        inner.y + 3,
        mx,
        "thermal telemetry · logger · crash forensics",
        Style::DIM,
    );

    let mut y = inner.y + art::LOGO_H + 2;
    let items = [
        (
            "1-4 ←/→",
            "switch tab (DASH · SENSORS · FORENSICS · SYSTEM)",
        ),
        ("space p", "pause / resume the display"),
        ("+ / -", "faster / slower sampling (0.25 s … 5 s)"),
        (
            "w",
            "chart window 60/300/900 s · forensics telemetry 5/10/30 min",
        ),
        ("↑ ↓ PgUp", "select boot (forensics) · scroll (sensors)"),
        ("r", "rescan the journal (forensics)"),
        (
            "enter",
            "SYSTEM: edit setting · ←→ adjust · enter apply · esc cancel",
        ),
        ("q esc", "quit"),
    ];
    for (k, d) in items {
        if y >= inner.bottom() {
            break;
        }
        let x = c.puts(inner.x, y, mx, &format!("  {k:<10}"), Style::WHITE_BOLD);
        c.puts(x, y, mx, d, Style::PLAIN);
        y += 1;
    }
    y += 1;
    let notes = [
        (
            "  junction",
            Style::bold(Color::Red),
            " = hottest point of the GPU die. amdgpu powers the laptop off",
        ),
        (
            "    ",
            Style::PLAIN,
            "(SW CTF) when it reaches the emergency limit. ROG Control Center shows edge.",
        ),
        (
            "  logger  ",
            Style::WHITE_BOLD,
            " = systemd user service, one CSV per boot, fsync every second",
        ),
        (
            "    ",
            Style::PLAIN,
            "when hot. Forensics uses it to show the minutes before a shutdown.",
        ),
        (
            "  D3cold  ",
            Style::bold(Color::Cyan),
            " = dGPU powered down; it is never polled then (that would wake it).",
        ),
    ];
    for (k, st, d) in notes {
        if y >= inner.bottom() {
            break;
        }
        let x = c.puts(inner.x, y, mx, k, st);
        c.puts(x, y, mx, d, Style::PLAIN);
        y += 1;
    }
}
