// The scenario the dashboard replays: a machine with 18 GB, where apps hold steady with a little
// noise until a few of them grow or shrink. Everything is a function of time in seconds since the
// replay started, so history is computed rather than stored, and negative times are the baseline.

use crate::source::{AppInfo, ProcessInfo, Source, Trend, hex};
use ratatui::style::Color;

/// A change in one app's memory: `amount` GB over `duration` seconds from `at`.
#[derive(Clone, Copy, Debug)]
pub struct Spike {
    pub at: f64,
    pub duration: f64,
    pub amount: f64,
}

pub struct AppSpec {
    pub name: &'static str,
    pub color: Color,
    /// GB held before any spike.
    pub base: f64,
    /// GB held by its largest process before any spike. Spikes land in that process.
    pub largest: f64,
    pub processes: u32,
    pub spikes: &'static [Spike],
    /// Grouped rows drawn muted and kept at the bottom.
    pub group: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    Nominal,
    High,
    Crit,
}

impl Load {
    pub fn as_str(self) -> &'static str {
        match self {
            Load::Nominal => "nominal",
            Load::High => "high",
            Load::Crit => "crit",
        }
    }
}

pub const TOTAL: f64 = 18.0;
pub const HIGH: f64 = 0.85;
pub const CRIT: f64 = 0.95;
pub const MACHINE: &str = "macbook pro";

const fn app(
    name: &'static str,
    color: u32,
    base: f64,
    largest: f64,
    processes: u32,
    spikes: &'static [Spike],
    group: bool,
) -> AppSpec {
    AppSpec {
        name,
        color: hex(color),
        base,
        largest,
        processes,
        spikes,
        group,
    }
}

const fn spike(at: f64, duration: f64, amount: f64) -> Spike {
    Spike {
        at,
        duration,
        amount,
    }
}

pub const APPS: [AppSpec; 12] = [
    app(
        "Google Chrome",
        0x5fb98a,
        3.37,
        0.68,
        24,
        &[spike(5.0, 1.4, 2.3), spike(26.0, 1.1, -2.4)],
        false,
    ),
    app("Docker Desktop", 0x4a8f6c, 1.98, 1.41, 9, &[], false),
    app("Cursor", 0x55a882, 1.87, 0.74, 17, &[], false),
    app("kernel_task", 0x3f7f86, 1.46, 1.46, 1, &[], false),
    app("WindowServer", 0x4a6d9a, 0.83, 0.83, 1, &[], false),
    app("Slack", 0x57658a, 0.72, 0.31, 6, &[], false),
    app("Figma", 0x5f6f78, 0.62, 0.38, 5, &[], false),
    app("Claude", 0x545b66, 0.57, 0.29, 7, &[], false),
    app(
        "node",
        0x4b5d58,
        0.45,
        0.21,
        4,
        &[spike(16.0, 2.2, 0.9), spike(34.0, 1.6, -0.8)],
        false,
    ),
    app("Spotify", 0x3e4652, 0.38, 0.19, 4, &[], false),
    app("other", 0x2f3a3a, 0.28, 0.06, 212, &[], true),
    app("system", 0x2a3131, 1.56, 0.4, 148, &[], true),
];

/// Each app's CPU use when idle, in percent of one core, in the order of APPS. System has none.
const CPU: [Option<f64>; 12] = [
    Some(38.0),
    Some(12.0),
    Some(21.0),
    Some(9.0),
    Some(14.0),
    Some(4.0),
    Some(7.0),
    Some(3.0),
    Some(2.0),
    Some(1.5),
    Some(6.0),
    None,
];

pub fn ease_in_out(progress: f64) -> f64 {
    if progress < 0.5 {
        return 4.0 * progress * progress * progress;
    }
    let left = -2.0 * progress + 2.0;
    1.0 - (left * left * left) / 2.0
}

/// How far along a spike is at `time`, 0 to 1.
pub fn progress_of(spike: &Spike, time: f64) -> f64 {
    ease_in_out(((time - spike.at) / spike.duration).clamp(0.0, 1.0))
}

/// The GB the spikes added by `time`.
fn grown(app: &AppSpec, time: f64) -> f64 {
    app.spikes
        .iter()
        .map(|spike| spike.amount * progress_of(spike, time))
        .sum()
}

/// A smooth wobble around zero, different for every app.
fn noise(index: usize, time: f64) -> f64 {
    let phase = index as f64 * 1.37 + 0.4;
    ((time * 1.3 + phase).sin()
        + 0.6 * (time * 2.9 + phase * 2.1).sin()
        + 0.35 * (time * 6.7 + phase * 3.3).sin())
        / 1.95
}

/// The GB `APPS[index]` holds at `time`.
pub fn value_at(index: usize, time: f64) -> f64 {
    let Some(app) = APPS.get(index) else {
        return 0.0;
    };
    let wobble = (app.base * 0.008).max(0.006);
    (app.base + grown(app, time) + wobble * noise(index, time)).max(0.01)
}

pub fn used_at(time: f64) -> f64 {
    (0..APPS.len()).map(|index| value_at(index, time)).sum()
}

pub fn largest_at(index: usize, time: f64) -> f64 {
    APPS.get(index)
        .map_or(0.0, |app| (app.largest + grown(app, time)).max(0.01))
}

/// The CPU `APPS[index]` uses at `time`: it works hard while its memory moves.
pub fn cpu_at(index: usize, time: f64) -> Option<f64> {
    let base = (*CPU.get(index)?)?;
    let busy = if spike_at(index, time, 1.0).is_some() {
        85.0
    } else {
        0.0
    };
    Some((base + busy + base * 0.25 * noise(index + 5, time * 0.7)).max(0.0))
}

pub fn load_of(fraction: f64) -> Load {
    if fraction >= CRIT {
        Load::Crit
    } else if fraction >= HIGH {
        Load::High
    } else {
        Load::Nominal
    }
}

/// The spike of `APPS[index]` running at `time`, or that ended less than `linger` s before it.
pub fn spike_at(index: usize, time: f64, linger: f64) -> Option<&'static Spike> {
    APPS.get(index)?
        .spikes
        .iter()
        .find(|spike| time >= spike.at && time <= spike.at + spike.duration + linger)
}

/// The scenario as a source for the dashboard.
pub struct Scenario {
    rows: Vec<AppInfo>,
}

impl Scenario {
    pub fn new() -> Self {
        let rows = APPS
            .iter()
            .map(|app| AppInfo {
                name: app.name.to_string(),
                color: app.color,
                processes: app.processes,
                group: app.group,
            })
            .collect();
        Self { rows }
    }
}

impl Default for Scenario {
    fn default() -> Self {
        Self::new()
    }
}

fn index_of(name: &str) -> usize {
    APPS.iter()
        .position(|app| app.name == name)
        .unwrap_or(usize::MAX)
}

impl Source for Scenario {
    fn live(&self) -> bool {
        false
    }
    fn machine(&self) -> &str {
        MACHINE
    }
    fn total(&self) -> f64 {
        TOTAL
    }
    fn apps(&self) -> &[AppInfo] {
        &self.rows
    }
    fn value(&self, name: &str, time: f64) -> f64 {
        value_at(index_of(name), time)
    }
    fn used(&self, time: f64) -> f64 {
        used_at(time)
    }
    fn largest(&self, name: &str, time: f64) -> f64 {
        largest_at(index_of(name), time)
    }
    fn cpu(&self, name: &str, time: f64) -> Option<f64> {
        cpu_at(index_of(name), time)
    }
    fn trend(&self, name: &str, time: f64) -> Option<Trend> {
        // A spike is reported for the 4 s after it ends, like the sparkline beside it.
        let spike = spike_at(index_of(name), time, 4.0)?;
        Some(Trend {
            amount: spike.amount * progress_of(spike, time),
            seconds: spike.duration.min(time - spike.at),
        })
    }
    fn processes(&self, name: &str, time: f64) -> Vec<ProcessInfo> {
        let index = index_of(name);
        let Some(app) = APPS.get(index) else {
            return Vec::new();
        };
        if app.group || app.processes == 0 {
            return Vec::new();
        }
        let total_mem = value_at(index, time);
        let total_cpu = cpu_at(index, time);
        let spike_mem = grown(app, time);
        let templates: &[(&str, &str)] = match app.name {
            "Google Chrome" => &[
                ("Tab (Renderer)", "--type=renderer --renderer-client-id=12"),
                ("GPU", "--type=gpu-process --gpu-preferences"),
                ("Browser (main)", "Google Chrome"),
                ("Tab (Renderer)", "--type=renderer --renderer-client-id=8"),
                ("Tab (Renderer)", "--type=renderer --renderer-client-id=15"),
                ("Extension", "--type=renderer --extension-process"),
                (
                    "Network",
                    "--type=utility --utility-sub-type=network.mojom.NetworkService",
                ),
                (
                    "Storage",
                    "--type=utility --utility-sub-type=storage.mojom.StorageService",
                ),
            ],
            "Cursor" => &[
                (
                    "extensionHost",
                    "--ms-enable-electron-run-as-node extensionHost",
                ),
                ("Renderer", "--type=renderer --vscode-window-kind=main"),
                ("tsserver", "--ms-enable-electron-run-as-node tsserver.js"),
                ("GPU", "--type=gpu-process"),
                ("ptyHost", "--ms-enable-electron-run-as-node ptyHost"),
            ],
            "Docker Desktop" => &[
                (
                    "com.docker.virtualization",
                    "com.docker.virtualization --memory 4096",
                ),
                ("com.docker.backend", "com.docker.backend"),
                ("Docker Desktop", "Docker Desktop"),
                ("com.docker.build", "com.docker.build"),
            ],
            "node" => &[
                ("vite", "node node_modules/.bin/vite --port 3000"),
                ("next-server", "node server.js"),
                ("eslint", "node eslint-worker.js"),
            ],
            _ => &[],
        };
        let count = app.processes as usize;
        // First process holds `largest` + any active spike; the rest share the remaining memory.
        let first_mem = (app.largest + spike_mem).clamp(0.01, total_mem);
        let rest_mem = (total_mem - first_mem).max(0.0);
        let weights: Vec<f64> = (1..count).map(|i| 1.0 / (i as f64 + 0.6)).collect();
        let weight_sum: f64 = weights.iter().sum::<f64>().max(1e-9);
        let base_pid = 1000 + (index as u32 + 1) * 100;
        let mut list = Vec::with_capacity(count);
        for i in 0..count {
            let mem = if i == 0 {
                first_mem
            } else {
                rest_mem * weights[i - 1] / weight_sum
            };
            let share = mem / total_mem.max(0.001);
            let (label, detail) = if let Some(&(l, d)) = templates.get(i) {
                (l.to_string(), d.to_string())
            } else if app.name == "Google Chrome" {
                (
                    "Tab (Renderer)".to_string(),
                    format!("--type=renderer --renderer-client-id={}", i + 16),
                )
            } else if count == 1 {
                (app.name.to_string(), app.name.to_string())
            } else {
                (
                    format!("{} worker {}", app.name, i + 1),
                    format!("{} --worker={}", app.name, i + 1),
                )
            };
            list.push(ProcessInfo {
                pid: base_pid + i as u32,
                label,
                detail,
                tabs: Vec::new(),
                memory: mem,
                cpu: total_cpu.map(|c| c * share),
            });
        }
        list.sort_by(|a, b| b.memory.total_cmp(&a.memory).then(a.pid.cmp(&b.pid)));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scenario_starts_nominal_and_chromes_spike_makes_the_load_high() {
        assert_eq!(load_of(used_at(0.0) / TOTAL), Load::Nominal);
        assert_eq!(load_of(used_at(7.0) / TOTAL), Load::High);
        assert!(used_at(7.0) / TOTAL > HIGH);
        assert_eq!(APPS.len(), 12);
    }
}
