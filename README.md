# rogtop

Lightweight terminal telemetry, background logger, and crash forensics for AMD ASUS ROG laptops
on Linux (written on a Zephyrus G14 GA402RJ: Ryzen 7 6800HS + Radeon RX 6700S, Fedora).
Zero-dependency Rust (~700 KB release binary, single-threaded TUI, no animations or GUI effects).

It exists because ROG Control Center shows the GPU **edge** temperature. The value that
shuts the laptop down is the GPU **junction** (hotspot): `amdgpu` triggers an emergency poweroff
(`SW CTF`) when junction reaches its emergency limit (e.g. 105 °C on RX 6700S). Edge can still
read 60–70 °C at that moment.

## Requirements & compatibility

* **OS / arch**: Linux `x86_64` (glibc), no root required (read-only `sysfs`/`procfs` + `journalctl`).
* **Optional**: `asusctl`/`asusd` to change settings from the SYSTEM tab (no root needed either:
  asusd does the privileged writes).
* **Build**: Rust ≥ 1.88 (`edition = "2024"` with let-chains), builds completely offline with zero
  external crates.
* **Optional**: `systemd` user session (`systemctl --user`, `journalctl`) for the background logger
  service and boot forensics.
* **Hardware**: Generic AMD CPU/GPU `hwmon` sensors (`amdgpu`, `k10temp`/`zenpower`, `acpitz`,
  NVMe, Wi-Fi, battery) work on most AMD laptops. `asus-armoury` firmware attributes and
  `asus_custom_fan_curve` are ASUS-specific. Binary `gpu_metrics` decoding supports RDNA2 dGPU
  (`v1.3`) and Rembrandt APU (`v2.1`); other revisions safely fall back to `hwmon`.

## Install

```sh
git clone https://github.com/BogiSyderbo/rogtop.git
cd rogtop
cargo build --release
install -Dm755 target/release/rogtop ~/.local/bin/rogtop
rogtop service install      # systemd --user unit: logger starts now and at every login
```

`rogtop service uninstall` removes the unit and keeps the logs.

## Commands

| command | what it does |
|---|---|
| `rogtop` | interactive dashboard |
| `rogtop report [--boots 8] [--boot -1] [--minutes 5]` | how recent boots ended + logger telemetry before the end |
| `rogtop now [--json]` | one reading of every sensor |
| `rogtop service install\|uninstall\|status` | manage the logger service |
| `rogtop log` | the logger itself (what the service runs) |
| `rogtop snapshot --tab 1 --out x.svg` | render a dashboard frame to SVG |

## Dashboard tabs

1. **DASH**: thermals (junction first, with the shutdown limit marked), dGPU (clocks, load,
   power vs cap, **headroom to SW CTF**, SMU throttle flags), temperature history, per-core CPU
   (util / clock / temp / power from the APU's SMU table), fans + curve, power, battery.
2. **SENSORS**: every hwmon channel with min/max since launch, plus the decoded `gpu_metrics`
   tables (dGPU v1.3: hotspot, VR temps, PCIe link, throttle bits; APU v2.1: per-core data).
3. **FORENSICS**: every boot in the journal, classified as poweroff, reboot, **thermal shutdown**,
   **hard reset / power loss**, kernel crash, or died in suspend. Shows the kernel evidence, the
   AMD reset reason printed by the next boot, and the logger telemetry from the minutes before the end.
4. **SYSTEM**: machine, **settings controls** (below), CPU policy, fan curves, logger status.

Keys: `1-4`/`←→` tabs · `space` pause · `+/-` sample rate · `w` chart window ·
`↑↓` select boot / scroll · `r` rescan journal · `?` help · `q` quit.

## Changing settings (SYSTEM tab)

The CONTROLS panel changes settings **through asusd**, by running `asusctl`. asusd is the root
daemon that owns them: it saves them and re-applies them at boot, on resume, on profile switches
and on AC plug events. rogtop never writes these sysfs files itself, because asusd would overwrite
the change.

| setting | asusctl command | notes |
|---|---|---|
| profile | `profile set <P>` | live platform profile |
| profile on AC / on battery | `profile set -a/-b <P>` | asusd switches to it on plug/unplug (and at boot) |
| ppt tuning | `profile tuning true/false` | per profile **and** power source; when off, asusd saves PPT changes but does not apply them |
| `ppt_*` power limits | `armoury set <name> <W>` | clamped to the firmware min/max; saved for the live profile + power source |
| charge limit | `battery limit <20-100>` | |
| fan curves | `fan-curve --mod-profile <p> --enable-fan-curves` | custom (asusd curve) vs firmware auto |
| `boot_sound`, `panel_overdrive`, … | `armoury set <name> <v>` | other writable on/off attributes |

**Shown but locked:** `gpu_mux_mode`, `dgpu_disable` and `egpu_enable` need a reboot, and a
wrong combination can leave a black screen. Read-only attributes and the dGPU `power1_cap`
(amdgpu: fixed per profile by firmware) are also locked.

Keys: `↑↓` select · `enter` edit · `←→` (or `+/-`) adjust · `PgUp/PgDn` ±5 · `Home/End` min/max ·
`d` default · `enter` apply · `esc` cancel. While a value is being edited, every key goes to the
edit, so nothing else can fire. Applying is a second `enter`, so nothing changes by accident.

`asusctl` exits 0 even when a change fails. So after every change rogtop reads the value back
(sysfs, or asusd for the AC/battery profiles and the tuning state) and reports
✓ applied, ⚠ accepted but not in effect (for example a PPT change while tuning is off), or ✗ error.

## Logger

* One CSV per boot in `~/.local/state/rogtop/<boot-time>_<boot-id>.csv` (35 columns, 1 Hz, about 13 MB per day).
* Rows go straight to the page cache, so any orderly shutdown keeps them, including the `SW CTF`
  poweroff. `fdatasync` runs **every second while hot or loaded** and every 10 s when idle, so a
  hard reset under load loses at most about 1 s.
* `# start` / `# stop signal` markers: if a boot's file ends without `# stop`, the machine died under the logger.
* Retention: 14 days or 1 GiB.

## Low observer effect

* Fast tier (every tick): CPU, `k10temp`, APU + dGPU SMU metrics, ASUS fans (read via persistent
  `pread` descriptors where always-on).
  Slow tier (5 s): battery/AC (ACPI EC), NVMe and Wi-Fi temps (each read is a device command).
  Very slow tier (30 s, skipped by the background logger): firmware attributes, fan curves, limits.
* The dGPU is **never read while runtime-suspended** (D3cold), because a read would wake it. When it is
  awake but idle and not driving the panel (hybrid MUX), polling backs off to 15 s, longer than
  `amdgpu`'s 5 s autosuspend delay, so monitoring can't keep it awake.
* Event-driven `poll()` TUI with diff-only ANSI updates, no animations, and lazy journal scanning
  (only runs when opening the FORENSICS tab).

## License

MIT: free to use, modify, fork and redistribute; keep the copyright notice. See [LICENSE](LICENSE).

Unofficial community tool; not affiliated with ASUS or Republic of Gamers.
