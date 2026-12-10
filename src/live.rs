// The machine's own memory: `ps` for what each app holds, and the kernel for what is in use. It
// samples once a second on a background thread, so the screen never blocks, and keeps the last 30 s.

use crate::source::{AppInfo, OTHER, PALETTE, SYSTEM, Source, Trend};
use anyhow::{Context, Result, bail};
use ratatui::style::Color;
use std::collections::HashMap;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const EVERY: f64 = 1.0;
const KEEP: f64 = 30.0;
const PS: [&str; 3] = ["-A", "-o", "rss=,comm="];

/// What one app's processes hold together, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Holding {
    pub bytes: f64,
    pub processes: u32,
    pub largest: f64,
}

/// Apps by name, in the order `ps` first listed them.
pub type Holdings = Vec<(String, Holding)>;

#[derive(Clone, Debug)]
pub struct Sample {
    pub time: f64,
    pub used: f64,
    pub values: HashMap<String, f64>,
    pub largest: HashMap<String, f64>,
}

/// The app a command belongs to: on macOS the outermost `.app` bundle in its path, so Chrome's
/// helpers count as Chrome; otherwise the executable's name.
pub fn app_of(command: &str) -> String {
    let path = match command.find(".app/") {
        Some(bundle) => &command[..bundle],
        None => command.strip_suffix(".app").unwrap_or(command),
    };
    let name = path.rsplit('/').next().unwrap_or(path).trim();
    if name.is_empty() {
        command.trim().to_string()
    } else {
        name.to_string()
    }
}

/// `ps -A -o rss=,comm=` output, grouped by app. RSS is in KB; processes holding none are left out.
pub fn parse_ps(output: &str) -> Holdings {
    let mut apps: Holdings = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(split) = line.find(char::is_whitespace) else {
            continue;
        };
        let (rss, command) = line.split_at(split);
        let command = command.trim();
        if command.is_empty() || !rss.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(kb) = rss.parse::<f64>() else {
            continue;
        };
        let bytes = kb * 1024.0;
        if bytes <= 0.0 {
            continue;
        }
        let name = app_of(command);
        let at = *index.entry(name.clone()).or_insert_with(|| {
            apps.push((name, Holding::default()));
            apps.len() - 1
        });
        let app = &mut apps[at].1;
        app.bytes += bytes;
        app.processes += 1;
        app.largest = app.largest.max(bytes);
    }
    apps
}

/// The first number after `label:` and whitespace, anywhere in `text`.
fn number_after(text: &str, label: &str) -> Option<f64> {
    let pattern = format!("{label}:");
    let mut rest = text;
    while let Some(at) = rest.find(&pattern) {
        rest = &rest[at + pattern.len()..];
        let trimmed = rest.trim_start();
        if trimmed.len() == rest.len() {
            continue;
        }
        let digits: String = trimmed.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(value) = digits.parse() {
            return Some(value);
        }
    }
    None
}

/// Bytes in use from `vm_stat`, the way Activity Monitor counts them: app memory (anonymous pages
/// that can't be purged), wired memory, and what the compressor holds.
pub fn parse_vm_stat(output: &str) -> Option<f64> {
    let page = output
        .split("page size of ")
        .nth(1)
        .and_then(|rest| rest.split(" bytes").next())
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(4096.0);
    let pages = |label: &str| number_after(output, label);
    let app = match pages("Anonymous pages") {
        Some(anonymous) => anonymous - pages("Pages purgeable").unwrap_or(0.0),
        None => pages("Pages active")?,
    };
    let used =
        app + pages("Pages wired down")? + pages("Pages occupied by compressor").unwrap_or(0.0);
    Some(used * page)
}

/// Bytes in use from `/proc/meminfo`: everything the kernel can't hand out without swapping.
pub fn parse_meminfo(text: &str) -> Option<f64> {
    Some((meminfo_field(text, "MemTotal")? - meminfo_field(text, "MemAvailable")?) * 1024.0)
}

fn meminfo_field(text: &str, name: &str) -> Option<f64> {
    text.lines().find_map(|line| {
        let rest = line.strip_prefix(name)?.strip_prefix(':')?;
        let value = rest.trim_start();
        if value.len() == rest.len() {
            return None;
        }
        value.strip_suffix(" kB")?.parse().ok()
    })
}

/// One sample: every app, largest first, and what no process holds as "system". The dashboard
/// folds the apps that don't fit on the screen into "other".
pub fn sample_of(
    time: f64,
    used: f64,
    apps: &Holdings,
) -> (Sample, Vec<String>, HashMap<String, u32>) {
    let mut ranked: Vec<&(String, Holding)> = apps.iter().collect();
    ranked.sort_by(|left, right| right.1.bytes.total_cmp(&left.1.bytes));
    let mut values = HashMap::new();
    let mut largest = HashMap::new();
    let mut processes = HashMap::new();
    let mut held = 0.0;
    for (name, app) in &ranked {
        held += app.bytes;
        values.insert(name.clone(), app.bytes / GB);
        largest.insert(name.clone(), app.largest / GB);
        processes.insert(name.clone(), app.processes);
    }
    // Shared pages count once per process in RSS, so the apps can add up to more than is in use.
    values.insert("system".into(), (used - held).max(0.0) / GB);
    largest.insert("system".into(), 0.0);
    processes.insert("system".into(), 0);
    let listed = ranked.iter().map(|(name, _)| name.clone()).collect();
    (
        Sample {
            time,
            used: used / GB,
            values,
            largest,
        },
        listed,
        processes,
    )
}

fn read_ps() -> Result<Holdings> {
    let output = Command::new("ps")
        .args(PS)
        .output()
        .context("couldn't run ps")?;
    if !output.status.success() {
        bail!("ps exited with {}", output.status);
    }
    Ok(parse_ps(&String::from_utf8_lossy(&output.stdout)))
}

/// Bytes in use now, from whatever this system offers.
fn used_bytes() -> Option<f64> {
    if cfg!(target_os = "linux") {
        return parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?);
    }
    if cfg!(target_os = "macos") {
        let output = Command::new("vm_stat").output().ok()?;
        return parse_vm_stat(&String::from_utf8_lossy(&output.stdout));
    }
    None
}

/// The machine's memory in bytes.
fn total_bytes() -> Result<f64> {
    if cfg!(target_os = "linux") {
        let text =
            std::fs::read_to_string("/proc/meminfo").context("couldn't read /proc/meminfo")?;
        return meminfo_field(&text, "MemTotal")
            .map(|kb| kb * 1024.0)
            .context("no MemTotal in /proc/meminfo");
    }
    if cfg!(target_os = "macos") {
        let output = Command::new("sysctl").args(["-n", "hw.memsize"]).output()?;
        return String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .context("couldn't read hw.memsize");
    }
    bail!("ram reads memory on macOS and Linux only")
}

type Reading = Option<(f64, f64, Holdings)>;

pub struct Live {
    machine: String,
    total: f64,
    samples: Vec<Sample>,
    colors: HashMap<String, Color>,
    rows: Vec<AppInfo>,
    busy: bool,
    last: f64,
    sender: Sender<Reading>,
    receiver: Receiver<Reading>,
}

impl Live {
    pub fn new() -> Result<Self> {
        let total = total_bytes()? / GB;
        let apps = read_ps().context("can't read memory with ps")?;
        let used = used_bytes().context("can't read the memory in use")?;
        let machine = gethostname::gethostname().to_string_lossy().to_lowercase();
        let machine = machine
            .strip_suffix(".local")
            .unwrap_or(&machine)
            .to_string();
        let (sender, receiver) = mpsc::channel();
        let mut live = Self {
            machine,
            total,
            samples: Vec::new(),
            colors: HashMap::new(),
            rows: Vec::new(),
            busy: false,
            last: 0.0,
            sender,
            receiver,
        };
        // The first sample is read before the first frame, so the screen never starts empty.
        live.record(0.0, used, &apps);
        Ok(live)
    }

    fn color_of(&mut self, name: &str) -> Color {
        let next = PALETTE
            .get(self.colors.len() % PALETTE.len())
            .copied()
            .unwrap_or(OTHER);
        *self.colors.entry(name.to_string()).or_insert(next)
    }

    fn record(&mut self, time: f64, used: f64, apps: &Holdings) {
        let (sample, listed, processes) = sample_of(time, used, apps);
        self.samples.push(sample);
        while self.samples.len() > 2 && self.samples[1].time < time - KEEP {
            self.samples.remove(0);
        }
        let mut rows: Vec<AppInfo> = listed
            .into_iter()
            .map(|name| AppInfo {
                color: self.color_of(&name),
                processes: processes.get(&name).copied().unwrap_or(0),
                name,
                group: false,
            })
            .collect();
        rows.push(AppInfo {
            name: "system".into(),
            color: SYSTEM,
            processes: 0,
            group: true,
        });
        self.rows = rows;
    }

    /// A value at `time`, between the samples around it; the first or last outside them.
    fn at(&self, time: f64, read: impl Fn(&Sample) -> f64) -> f64 {
        let Some(first) = self.samples.first() else {
            return 0.0;
        };
        if time <= first.time {
            return read(first);
        }
        for (index, before) in self.samples.iter().enumerate().rev() {
            if before.time <= time {
                let Some(after) = self.samples.get(index + 1) else {
                    return read(before);
                };
                let progress = (time - before.time) / (after.time - before.time).max(0.001);
                return read(before) + (read(after) - read(before)) * progress;
            }
        }
        read(first)
    }
}

impl Source for Live {
    fn live(&self) -> bool {
        true
    }
    fn machine(&self) -> &str {
        &self.machine
    }
    fn total(&self) -> f64 {
        self.total
    }
    fn apps(&self) -> &[AppInfo] {
        &self.rows
    }
    fn value(&self, name: &str, time: f64) -> f64 {
        self.at(time, |sample| {
            sample.values.get(name).copied().unwrap_or(0.0)
        })
    }
    fn used(&self, time: f64) -> f64 {
        self.at(time, |sample| sample.used)
    }
    fn largest(&self, name: &str, time: f64) -> f64 {
        self.at(time, |sample| {
            sample.largest.get(name).copied().unwrap_or(0.0)
        })
    }
    fn trend(&self, name: &str, time: f64) -> Option<Trend> {
        let amount = self.value(name, time) - self.value(name, time - 4.0);
        (amount.abs() >= 0.05).then_some(Trend {
            amount,
            seconds: 4.0,
        })
    }
    fn tick(&mut self, time: f64) {
        while let Ok(reading) = self.receiver.try_recv() {
            self.busy = false;
            if let Some((at, used, apps)) = reading {
                self.record(at, used, &apps);
            }
        }
        if self.busy || time - self.last < EVERY {
            return;
        }
        self.busy = true;
        self.last = time;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let reading = read_ps()
                .ok()
                .and_then(|apps| Some((time, used_bytes()?, apps)));
            let _ = sender.send(reading);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holding(apps: &Holdings, name: &str) -> Option<Holding> {
        apps.iter()
            .find(|(app, _)| app == name)
            .map(|(_, holding)| *holding)
    }

    #[test]
    fn helpers_inside_a_macos_bundle_count_as_the_app() {
        assert_eq!(
            app_of(
                "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/131/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)"
            ),
            "Google Chrome"
        );
        assert_eq!(app_of("/Applications/Slack.app"), "Slack");
        assert_eq!(app_of("/usr/sbin/WindowServer"), "WindowServer");
        assert_eq!(app_of("kernel_task"), "kernel_task");
        assert_eq!(app_of("node"), "node");
    }

    #[test]
    fn ps_output_is_grouped_by_app_skipping_processes_that_hold_nothing() {
        let apps = parse_ps(
            [
                "  1048576 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "  2097152 /Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
                "   524288 /usr/local/bin/node",
                "        0 kthreadd",
                "garbage",
            ]
            .join("\n")
            .as_str(),
        );
        assert_eq!(
            holding(&apps, "Google Chrome"),
            Some(Holding {
                bytes: 3.0 * GB,
                processes: 2,
                largest: 2.0 * GB
            })
        );
        assert_eq!(holding(&apps, "node").map(|app| app.bytes), Some(0.5 * GB));
        assert_eq!(holding(&apps, "kthreadd"), None);
    }

    #[test]
    fn used_memory_comes_from_vm_stat_the_way_activity_monitor_counts_it() {
        let output = "Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                               12000.
Pages active:                            400000.
Pages inactive:                          390000.
Pages purgeable:                          10000.
Pages wired down:                        150000.
Pages occupied by compressor:             50000.
Anonymous pages:                         410000.
";
        assert_eq!(
            parse_vm_stat(output),
            Some((410000.0 - 10000.0 + 150000.0 + 50000.0) * 16384.0)
        );
        assert_eq!(parse_vm_stat("nothing here"), None);
    }

    #[test]
    fn used_memory_comes_from_mem_available_on_linux() {
        let text = "MemTotal:       32000000 kB\nMemFree:         2000000 kB\nMemAvailable:   16000000 kB\n";
        assert_eq!(parse_meminfo(text), Some(16000000.0 * 1024.0));
    }

    #[test]
    fn a_sample_lists_every_app_largest_first_and_leaves_the_remainder_to_system() {
        let apps: Holdings = (0..12)
            .map(|index| {
                let bytes = (12 - index) as f64 * 0.1 * GB;
                (
                    format!("app{index}"),
                    Holding {
                        bytes,
                        processes: 1,
                        largest: bytes,
                    },
                )
            })
            .collect();
        let (sample, listed, processes) = sample_of(3.0, 10.0 * GB, &apps);
        assert_eq!(listed.len(), 12);
        assert_eq!(listed[0], "app0");
        assert_eq!(processes.get("app11"), Some(&1));
        assert!((sample.values["system"] - (10.0 - 7.8)).abs() < 1e-9);
        // Shared pages can make the apps add up to more than is in use: system never goes negative.
        assert_eq!(sample_of(3.0, GB, &apps).0.values["system"], 0.0);
    }
}
