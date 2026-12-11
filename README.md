<div align="center">
  <h1>ram</h1>
  <p><strong>See which app is eating your memory, as it happens.</strong></p>
  <p>
    <a href="https://github.com/cesarferreira/ram/actions/workflows/rust-tests.yml"><img alt="Tests" src="https://img.shields.io/github/actions/workflow/status/cesarferreira/ram/rust-tests.yml?branch=main&amp;logo=github&amp;label=tests"></a>
    <a href="https://ratatui.rs"><img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-black"></a>
    <a href="#install"><img alt="Platforms: macOS and Linux" src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey"></a>
    <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-green"></a>
  </p>
  <img src="assets/ram.gif" width="100%" alt="ram replaying its demo: Chrome grows by 2.3 GB, the load goes high, then crit, then settles back to nominal">
  <p>
    <a href="#install">Install</a> ·
    <a href="#quickstart">Quickstart</a> ·
    <a href="#commands">Commands</a> ·
    <a href="#how-it-reads-memory">How it reads memory</a>
  </p>
</div>

Your machine slows down and you want to know why. `ram` shows how much memory is in use, which apps hold it, and which of them is growing right now. It updates every second in your terminal. On macOS, processes in the same app bundle share one row, including Chrome's helpers. On Linux, Firefox and its helpers share one Firefox row. When an app jumps by half a gigabyte, its row turns amber and the jump is logged with a timestamp.

## Install

Download the binary for your platform from the [latest release](https://github.com/cesarferreira/ram/releases/latest). There are builds for Apple Silicon Macs (`darwin-arm64`) and Linux (`linux-x64`, `linux-arm64`). This picks the right one and puts it in `~/.local/bin`:

```bash
os=$(uname -s | tr '[:upper:]' '[:lower:]'); arch=$(uname -m | sed 's/x86_64/x64/; s/aarch64/arm64/')
mkdir -p ~/.local/bin
curl -fsSL "https://github.com/cesarferreira/ram/releases/latest/download/ram-$os-$arch.tar.gz" | tar -xz -C ~/.local/bin
```

Or install it from [crates.io](https://crates.io/crates/ram-cli) with Cargo. The crate is called `ram-cli` because `ram` was taken; the command is still `ram`:

```bash
cargo install ram-cli
```

Or build it from source with a Rust toolchain:

```bash
git clone https://github.com/cesarferreira/ram.git
cd ram
make install
```

`make install` installs and registers the release binary with Cargo. Cargo defaults to `~/.cargo/bin`. Remove it with `cargo uninstall ram-cli`. `make uninstall` is available for binaries installed by the older Makefile into `~/.local/bin` or a custom `PREFIX`.

### Updating

When a newer release is out, the header says so: `new version 0.4.0 · run ram update`. `ram update` upgrades ram the way it was installed: with `cargo install ram-cli` if it came from crates.io, by replacing the binary with the new release if it came from a release download, and by printing the steps if it was built from a checkout with `make install` or `cargo install --path`.

The check runs in the background with `curl` and caches the answer in `~/.cache/ram`. Once it knows about a newer release, it doesn't ask GitHub again until you update; while you're up to date, it asks at most once a day. Set `RAM_NO_UPDATE_CHECK=1` to turn it off.

## Quickstart

Run `ram` to see your own machine:

```bash
ram
```

```text
MEMORY  /  macbook-pro · 18 GB   live                                ● HIGH

USED              FREE            LOAD            TOP APP
16.4 GB of 18     1.6 GB          high 91%        Google Chrome 35% of used

APP                          USED  SHARE   CPU   LAST 4 S        Δ
Google Chrome             5.67 GB    35%  124%   ........·˙˙   ▲ +2.3
Docker Desktop            1.98 GB    12%   14%   ·..˙˙·····.     ·
Cursor                    1.87 GB    11%   22%   ..·˙˙·.....     ·
```

The top row is the app holding the most memory. `▲ +2.3` means it grew by 2.3 GB in the last 4 seconds. **CPU** is how hard the app is working, in percent of one core like `top`, so a busy app can go past 100%. The column is dropped when the panel is too narrow for it. Long app names use some of the space reserved for memory bars when the panel is wide enough. Press `↓` to select another app; the panel under the list shows how many processes it runs and how much its largest process holds. Press `Enter` on an app to see each process's PID, memory, share, CPU, and command line. Press `Esc` to go back. The status in the top right turns from `NOMINAL` to `HIGH` at 85% of memory and to `CRIT` at 95%.

When you inspect Ardia and the `ardia` CLI is on your `PATH`, renderer rows show the tab titles Ardia reports. When several tabs share a PID, the row shows their count, the inspector lists their titles, and the memory figure covers the shared process. For Chrome and Firefox, match the PID in `ram` with Chrome's Task Manager (**Process ID** column) or Firefox's `about:processes` page.

To watch the scripted scenario from the GIF, run `ram --demo`.

## Commands

| I want to… | Run |
|---|---|
| See this machine's memory | `ram` |
| Replay the demo scenario | `ram --demo` |
| Update to the latest release | `ram update` |
| Inspect another app | `↑` / `↓` |
| Inspect an app's subprocesses | `Enter` (`Esc` or `Backspace` goes back) |
| Kill the selected app or process | `x`, then `y` to confirm. It sends SIGTERM; pressing `x` again while it is still listed sends SIGKILL |
| Replay the demo from the start | `r` (in `--demo`) |
| Quit | `q` (or `Esc` from the main view) |
| Run from source | `make dev` / `make demo` |
| Build the release binary | `make build-release` |
| Install or remove the binary | `make install` / `cargo uninstall ram-cli` |
| Run the tests | `make test` |
| Record `assets/ram.gif` again | `make gif` |
| Publish to crates.io and tag a release with binaries | `make patch` / `make minor` / `make major` (needs `cargo-release`, `git-cliff` and `cargo login`) |

Run `make` to list every target.

## How it reads memory

`ram` samples once a second and keeps the last 30 seconds.

- **Used** comes from the kernel's page counts on macOS (the ones `vm_stat` prints), counted the way Activity Monitor does: app memory, wired memory and compressed memory. On Linux it is `MemTotal − MemAvailable` from `/proc/meminfo`.
- **Apps** come from `/proc` on Linux, read directly without starting another process. On macOS they come from `ps`, which runs as root there and so can see root-owned processes such as `WindowServer`. On macOS, every process inside an `.app` bundle counts toward that app. The list fills the panel, largest first, and the apps that don't fit are grouped as `other`.
- **system** shows wired memory on macOS, the memory the kernel reports as having to stay in RAM. On Linux it shows the difference between **used** and the sum of app sizes, with a minimum of zero.
- **CPU** is the CPU time an app's processes used since the sample before, from `/proc/<pid>/stat` on Linux and the `time` column of `ps` on macOS. It shows from the second sample on, and a process counts from its second sample. Rows stay sorted by memory, so a busy app that holds little memory sits in `other`.
- App sizes are resident memory (RSS). A page shared between processes counts once for each of them, so the apps can add up to more than **used**.

## Beyond the basics

- **Built to move.** Bars and totals spring into place, rows slide when an app overtakes another, the 20-second chart scrolls and turns amber above the high mark, and new events type themselves in. It's drawn with [ratatui](https://ratatui.rs) at 30 frames a second.
- **One small binary.** A single Rust executable of about 1 MB with no runtime to install.
- **Make your own scenario.** The demo lives in `src/sim.rs`, where every value is a function of time. Add apps or spikes there. `src/live.rs` reads the machine, and both implement the `Source` trait in `src/source.rs`.

## More resources

[ratatui](https://ratatui.rs) · [Changelog](CHANGELOG.md)

[MIT License](LICENSE)
