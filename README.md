<div align="center">
  <h1>ram</h1>
  <p><strong>See which app is eating your memory, as it happens.</strong></p>
  <p>
    <a href="https://github.com/cesarferreira/ram/actions/workflows/test.yml"><img alt="Tests" src="https://img.shields.io/github/actions/workflow/status/cesarferreira/ram/test.yml?branch=main&amp;logo=github&amp;label=tests"></a>
    <a href="https://github.com/vercel-labs/tui"><img alt="Built with tui" src="https://img.shields.io/badge/built%20with-tui-black"></a>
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

Your machine slows down and you want to know why. `ram` shows how much memory is in use, which apps hold it, and which of them is growing right now. It updates every second in your terminal. Every process inside an app counts toward that app, so Chrome's two dozen helpers show up as one Chrome. When an app jumps by half a gigabyte, its row turns amber and the jump is logged with a timestamp.

## Install

Download the binary for your platform from the [latest release](https://github.com/cesarferreira/ram/releases/latest). There are builds for `darwin-arm64`, `linux-x64` and `linux-arm64`:

```bash
curl -fsSL https://github.com/cesarferreira/ram/releases/latest/download/ram-darwin-arm64.tar.gz | tar -xz -C ~/.local/bin
```

Or build it from source. You need Node.js 24 or later, clang and a linker:

```bash
git clone https://github.com/cesarferreira/ram.git
cd ram
make install
```

`make install` builds a native binary with [scriptc](https://www.npmjs.com/package/scriptc) and copies it to `~/.local/bin/ram`. To install it somewhere else, set `PREFIX`, for example `sudo make install PREFIX=/usr/local`. To run it without building, use `make dev`.

`package.json` allows the locked version of `scriptc` to run its native setup script during installation. When updating `scriptc`, review its setup script and update the approval with `npm install-scripts approve scriptc`.

## Quickstart

Run `ram` to see your own machine:

```bash
ram
```

```text
MEMORY  /  macbook-pro · 18 GB   live                                ● HIGH

USED              FREE            LOAD            TOP APP
16.4 GB of 18     1.6 GB          high 91%        Google Chrome 35% of used

APP                          USED  SHARE   LAST 4 S        Δ
Google Chrome             5.67 GB    35%   ........·˙˙   ▲ +2.3
Docker Desktop            1.98 GB    12%   ·..˙˙·····.     ·
Cursor                    1.87 GB    11%   ..·˙˙·.....     ·
```

The top row is the app holding the most memory. `▲ +2.3` means it grew by 2.3 GB in the last 4 seconds. Long app names use some of the space reserved for memory bars when the panel is wide enough. Press `↓` to select another app; the panel under the list shows how many processes it runs and how much its largest process holds. The status in the top right turns from `NOMINAL` to `HIGH` at 85% of memory and to `CRIT` at 95%.

To watch the scripted scenario from the GIF, run `ram --demo`.

## Commands

| I want to… | Run |
|---|---|
| See this machine's memory | `ram` |
| Replay the demo scenario | `ram --demo` |
| Inspect another app | `↑` / `↓` |
| Replay the demo from the start | `r` (in `--demo`) |
| Quit | `q` or `Esc` |
| Run from source without building | `make dev` / `make demo` |
| Build the native binary into `build/ram` | `make build` |
| Install or remove the binary | `make install` / `make uninstall` |
| Run the tests | `make test` |
| Record `assets/ram.gif` again | `make gif` |
| Tag and publish a release with binaries | `make patch` / `make minor` / `make major`, or `make release VERSION=x.y.z` |

Run `make` to list every target.

## How it reads memory

`ram` samples once a second and keeps the last 30 seconds.

- **Used** comes from `vm_stat` on macOS, counted the way Activity Monitor does: app memory, wired memory and compressed memory. On Linux it is `MemTotal − MemAvailable` from `/proc/meminfo`.
- **Apps** come from `ps`. On macOS, every process inside an `.app` bundle counts toward that app. The list fills the panel, largest first, and the apps that don't fit are grouped as `other`.
- **system** is memory in use that no process accounts for: the kernel, wired memory and caches.
- App sizes are resident memory (RSS). A page shared between processes counts once for each of them, so the apps can add up to more than **used**. When they do, `system` shows 0.

## Beyond the basics

- **Built to move.** Bars and totals spring into place, rows slide when an app overtakes another, the 20-second chart scrolls and turns amber above the high mark, and new events type themselves in. It's drawn with [tui](https://github.com/vercel-labs/tui) at 30 frames a second.
- **One small binary.** `make build` compiles the same TypeScript to a native executable of about 2 MB that starts fast and runs without Node.js.
- **Make your own scenario.** The demo lives in `sim.ts`, where every value is a function of time. Add apps or spikes there. `live.ts` reads the machine, and both implement the `Source` interface in `source.ts`.

## More resources

[tui](https://github.com/vercel-labs/tui) · [scriptc](https://www.npmjs.com/package/scriptc)

[MIT License](LICENSE)
