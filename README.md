# rogtop

Terminal dashboard, background logger and crash forensics for AMD ASUS ROG laptops on Linux.

**Built for and tested on:** ASUS ROG Zephyrus G14 **GA402RJ** (2022: Ryzen 7 6800HS + Radeon RX 6700S)
running **Fedora 44**. Other AMD ROG laptops and distros will probably work, but they are untested.

It shows the values ROG Control Center leaves out: GPU junction (hotspot) temperature, throttle
flags, headroom to the thermal shutdown limit. It also records telemetry so you can see what
happened before a crash or sudden shutdown.

## Features

* **Dashboard**: temperatures, clocks, power, fans, battery and per-core CPU data, with history charts.
* **Sensors**: every hwmon channel plus decoded AMD `gpu_metrics` tables.
* **Forensics**: shows how each recent boot ended (normal shutdown, thermal shutdown, hard reset,
  kernel crash, died in suspend) with the logged telemetry from the minutes before.
* **Controls**: change the profile, power limits, charge limit and fan curves through `asusctl`.
* **Logger**: a systemd user service that writes one CSV per boot, built to survive hard resets.
* Low overhead: no external crates, never wakes a sleeping dGPU, no root needed.

## Requirements

* Linux x86_64 with systemd (for the logger and boot forensics)
* Rust 1.88+ to build
* Optional: `asusctl` / `asusd` for the settings controls

## Install

```sh
git clone https://github.com/BogiSyderbo/rogtop.git
cd rogtop
cargo build --release
install -Dm755 target/release/rogtop ~/.local/bin/rogtop
rogtop service install    # start the background logger (now and at every login)
```

## Usage

| command | what it does |
|---|---|
| `rogtop` | interactive dashboard (`?` for keys) |
| `rogtop report` | how recent boots ended, with telemetry from before the end |
| `rogtop now [--json]` | one reading of every sensor |
| `rogtop service install\|uninstall\|status` | manage the logger service |
| `rogtop snapshot --out x.svg` | render a dashboard frame to SVG |

Logs are stored in `~/.local/state/rogtop/` and kept for 14 days (1 GiB max).

## License

MIT, see [LICENSE](LICENSE). Unofficial community tool, not affiliated with ASUS or Republic of Gamers.
