// The machine's own memory: what each app holds, and what is in use. It samples once a second on a
// background thread, so the screen never blocks, and keeps the last 30 s.
//
// Linux reads both from /proc. macOS reads what is in use from the kernel (host_statistics64), and
// what each app holds from `ps`: ps runs setuid root there, so it can see the memory of root-owned
// processes such as WindowServer, which an unprivileged process can't read directly.

use crate::source::{AppInfo, OTHER, PALETTE, ProcessInfo, SYSTEM, Signal, Source, Trend};
use anyhow::{Context, Result};
use ratatui::style::Color;
use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const EVERY: f64 = 1.0;
const KEEP: f64 = 30.0;
const TAB_REFRESH: f64 = 5.0;
// The longest process name Linux keeps in `comm`; longer names are cut to this many bytes.
const COMM: usize = 15;

/// What one app's processes hold together, in bytes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Holding {
    pub bytes: f64,
    pub processes: u32,
    pub largest: f64,
    /// Its processes' IDs, so the dashboard can signal them.
    pub pids: Vec<u32>,
    /// The CPU time each of those processes has used so far, in seconds, in the same order.
    pub cpu: Vec<f64>,
    /// Resident bytes each process holds, in the same order as `pids`.
    pub mem: Vec<f64>,
    /// The `comm` / executable path for each process, in the same order as `pids`.
    pub comms: Vec<String>,
}

/// Apps by name, in the order their first process was seen.
pub type Holdings = Vec<(String, Holding)>;

/// Adds processes up by app.
#[derive(Default)]
struct Tally {
    apps: Holdings,
    index: HashMap<String, usize>,
}

impl Tally {
    /// Counts process `pid` toward `name`; processes holding nothing are left out.
    fn add(&mut self, name: String, pid: u32, bytes: f64, cpu: f64, comm: String) {
        if bytes <= 0.0 {
            return;
        }
        let apps = &mut self.apps;
        let at = *self.index.entry(name.clone()).or_insert_with(|| {
            apps.push((name, Holding::default()));
            apps.len() - 1
        });
        let app = &mut apps[at].1;
        app.bytes += bytes;
        app.processes += 1;
        app.largest = app.largest.max(bytes);
        app.pids.push(pid);
        app.cpu.push(cpu);
        app.mem.push(bytes);
        app.comms.push(comm);
    }
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub time: f64,
    pub used: f64,
    pub values: HashMap<String, f64>,
    pub largest: HashMap<String, f64>,
    /// Each app's CPU use since the sample before, in percent of one core. Empty for the first.
    pub cpu: HashMap<String, f64>,
}

struct Memory {
    used: f64,
    /// Wired bytes reported by macOS.
    wired: Option<f64>,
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

/// `ps -A -o pid=,rss=,time=,comm=` output, grouped by app. RSS is in KB; processes holding none
/// are left out.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_ps(output: &str) -> Holdings {
    let mut tally = Tally::default();
    for line in output.lines() {
        let Some((pid, rest)) = number_then_rest(line) else {
            continue;
        };
        let Some((kb, rest)) = number_then_rest(rest) else {
            continue;
        };
        let Some((time, command)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        let (Some(cpu), command) = (parse_cpu_time(time), command.trim()) else {
            continue;
        };
        if command.is_empty() {
            continue;
        }
        tally.add(
            app_of(command),
            pid as u32,
            kb as f64 * 1024.0,
            cpu,
            command.to_string(),
        );
    }
    tally.apps
}

/// Seconds from a CPU time as `ps` prints it: `[[days-]hours:]minutes:seconds[.fraction]`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_cpu_time(text: &str) -> Option<f64> {
    let (days, clock) = match text.split_once('-') {
        Some((days, clock)) => (days.parse::<f64>().ok()?, clock),
        None => (0.0, text),
    };
    let mut seconds = 0.0;
    for part in clock.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86400.0 + seconds)
}

/// Each app's CPU use, in percent of one core, from the CPU time its processes used over the
/// `seconds` since `before` was read. Processes that started since then aren't counted yet.
pub fn cpu_of(apps: &Holdings, before: &HashMap<u32, f64>, seconds: f64) -> HashMap<String, f64> {
    apps.iter()
        .map(|(name, app)| {
            let used: f64 = app
                .pids
                .iter()
                .zip(&app.cpu)
                .filter_map(|(pid, now)| Some((now - before.get(pid)?).max(0.0)))
                .sum();
            (name.clone(), used / seconds.max(0.001) * 100.0)
        })
        .collect()
}

/// A whole number at the start of `line`, and the trimmed text after it.
fn number_then_rest(line: &str) -> Option<(u64, &str)> {
    let line = line.trim_start();
    let end = line.find(char::is_whitespace)?;
    let number = line[..end].parse().ok()?;
    Some((number, line[end..].trim()))
}

/// The name a Linux process goes by: its `comm`, unless the kernel cut that at 15 bytes, then the
/// longer name of its executable or of `argv[0]` that `comm` is the start of.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn linux_name(comm: &str, exe: Option<&str>, argv0: Option<&str>) -> String {
    if comm.len() < COMM {
        return comm.to_string();
    }
    let exe = exe.map(|path| path.strip_suffix(" (deleted)").unwrap_or(path));
    // Some programs, Chrome among them, rewrite their command line into one string with spaces.
    let argv0 = argv0.and_then(|arg| arg.split_whitespace().next());
    for path in [exe, argv0].into_iter().flatten() {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.len() > comm.len() && name.starts_with(comm) {
            return name.to_string();
        }
    }
    comm.to_string()
}

/// Activity Monitor's used memory and the system's wired memory, from the kernel's page counts.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_memory(anonymous: f64, purgeable: f64, wired: f64, compressed: f64, page: f64) -> Memory {
    Memory {
        used: (anonymous - purgeable + wired + compressed) * page,
        wired: Some(wired * page),
    }
}

/// Bytes in use from `/proc/meminfo`: everything the kernel can't hand out without swapping.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_meminfo(text: &str) -> Option<f64> {
    Some((meminfo_field(text, "MemTotal")? - meminfo_field(text, "MemAvailable")?) * 1024.0)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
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

/// One sample: every app, largest first, and the "system" row.
fn sample_of(
    time: f64,
    memory: Memory,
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
    // On Linux, shared pages can make the summed app RSS exceed used memory.
    let system = memory
        .wired
        .unwrap_or_else(|| (memory.used - held).max(0.0));
    values.insert("system".into(), system / GB);
    largest.insert("system".into(), 0.0);
    processes.insert("system".into(), 0);
    let listed = ranked.iter().map(|(name, _)| name.clone()).collect();
    (
        Sample {
            time,
            used: memory.used / GB,
            values,
            largest,
            cpu: HashMap::new(),
        },
        listed,
        processes,
    )
}

#[cfg(target_os = "linux")]
mod system {
    use super::{Holdings, Memory, Tally, linux_name, meminfo_field, parse_meminfo};
    use anyhow::{Context, Result};
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;

    const FIREFOX: &str = "Firefox";

    /// What each app holds, from every process's `statm` in /proc, and the CPU time from `stat`.
    pub fn apps() -> Result<Holdings> {
        // SAFETY: sysconf only reads system constants.
        let (page, tick) = unsafe {
            (
                libc::sysconf(libc::_SC_PAGESIZE) as f64,
                libc::sysconf(libc::_SC_CLK_TCK) as f64,
            )
        };
        apps_in(Path::new("/proc"), page, tick)
    }

    /// Seconds of CPU a process has used, from its `stat`: user plus system time, in clock ticks.
    pub(super) fn cpu_seconds(stat: &str, tick: f64) -> Option<f64> {
        // The name in parentheses can hold spaces and parentheses: the fields start after the last.
        let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
        let user: f64 = fields.nth(11)?.parse().ok()?;
        let system: f64 = fields.next()?.parse().ok()?;
        Some((user + system) / tick.max(1.0))
    }

    pub(super) fn apps_in(proc: &Path, page: f64, tick: f64) -> Result<Holdings> {
        let mut processes = Vec::new();
        let mut firefox_dirs = HashSet::new();
        for entry in fs::read_dir(proc).context("couldn't read /proc")? {
            let Ok(entry) = entry else {
                continue;
            };
            if !entry
                .file_name()
                .as_encoded_bytes()
                .iter()
                .all(u8::is_ascii_digit)
            {
                continue;
            }
            // A process can exit between listing /proc and reading it: it is skipped.
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let dir = entry.path();
            let Ok(statm) = fs::read_to_string(dir.join("statm")) else {
                continue;
            };
            let Some(pages) = statm
                .split_whitespace()
                .nth(1)
                .and_then(|value| value.parse::<f64>().ok())
            else {
                continue;
            };
            if pages <= 0.0 {
                continue;
            }
            let Ok(comm) = fs::read_to_string(dir.join("comm")) else {
                continue;
            };
            let comm = comm.trim_end_matches('\n');
            let exe = fs::read_link(dir.join("exe")).ok();
            let exe_name = exe
                .as_deref()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .map(|name| name.strip_suffix(" (deleted)").unwrap_or(name));
            let install_dir = exe.as_deref().and_then(Path::parent);
            let name = match exe_name {
                Some("firefox" | "firefox-bin" | "firefox-esr") => {
                    if let Some(install_dir) = install_dir {
                        firefox_dirs.insert(install_dir.to_path_buf());
                    }
                    FIREFOX.to_owned()
                }
                _ if comm.len() < super::COMM => comm.to_owned(),
                _ => {
                    let exe = exe.as_deref().map(Path::to_string_lossy);
                    let argv0 = fs::read(dir.join("cmdline")).ok().map(|line| {
                        let first = line.split(|&byte| byte == 0).next().unwrap_or_default();
                        String::from_utf8_lossy(first).into_owned()
                    });
                    linux_name(comm, exe.as_deref(), argv0.as_deref())
                }
            };
            let crash_dir = if exe_name == Some("crashhelper") {
                install_dir.map(Path::to_path_buf)
            } else {
                None
            };
            let cpu = fs::read_to_string(dir.join("stat"))
                .ok()
                .and_then(|stat| cpu_seconds(&stat, tick))
                .unwrap_or(0.0);
            processes.push((name, pid, pages * page, cpu, comm.to_owned(), crash_dir));
        }

        // A crash helper may be listed before Firefox, and other Gecko apps also ship one.
        let mut tally = Tally::default();
        for (name, pid, bytes, cpu, comm, crash_dir) in processes {
            let name = if crash_dir.is_some_and(|dir| firefox_dirs.contains(&dir)) {
                FIREFOX.to_owned()
            } else {
                name
            };
            tally.add(name, pid, bytes, cpu, comm);
        }
        Ok(tally.apps)
    }

    /// Full command lines for `pids`, from `/proc/<pid>/cmdline`.
    pub fn cmdlines(pids: &[u32]) -> std::collections::HashMap<u32, String> {
        let mut map = std::collections::HashMap::new();
        for &pid in pids {
            let Ok(bytes) = fs::read(format!("/proc/{pid}/cmdline")) else {
                continue;
            };
            let parts: Vec<String> = bytes
                .split(|&b| b == 0)
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect();
            if !parts.is_empty() {
                map.insert(pid, parts.join(" "));
            }
        }
        map
    }

    /// Bytes in use now.
    pub fn memory() -> Option<Memory> {
        Some(Memory {
            used: parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)?,
            wired: None,
        })
    }

    /// The machine's memory in bytes.
    pub fn total() -> Result<f64> {
        let text = fs::read_to_string("/proc/meminfo").context("couldn't read /proc/meminfo")?;
        meminfo_field(&text, "MemTotal")
            .map(|kb| kb * 1024.0)
            .context("no MemTotal in /proc/meminfo")
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::{Holdings, Memory, macos_memory, parse_ps};
    use anyhow::{Context, Result, bail};
    use mach2::host_info::{HOST_VM_INFO64_COUNT, host_flavor_t, host_info64_t};
    use mach2::kern_return::KERN_SUCCESS;
    use mach2::mach_host::host_statistics64;
    use mach2::mach_init::mach_host_self;
    use mach2::vm_statistics::vm_statistics64;
    use std::process::Command;
    use std::sync::OnceLock;

    // From <mach/host_info.h>; mach2 doesn't define it.
    const HOST_VM_INFO64: host_flavor_t = 4;

    /// What each app holds and the CPU time it used, from `ps`.
    pub fn apps() -> Result<Holdings> {
        let output = Command::new("ps")
            .args(["-A", "-o", "pid=,rss=,time=,comm="])
            .output()
            .context("couldn't run ps")?;
        if !output.status.success() {
            bail!("ps exited with {}", output.status);
        }
        Ok(parse_ps(&String::from_utf8_lossy(&output.stdout)))
    }

    /// Used and wired memory, from the same counters `vm_stat` prints.
    pub fn memory() -> Option<Memory> {
        // mach_host_self adds a port reference each call: ask once.
        static HOST: OnceLock<u32> = OnceLock::new();
        // SAFETY: mach_host_self has no preconditions.
        let host = *HOST.get_or_init(|| unsafe { mach_host_self() });
        let mut stats = vm_statistics64::default();
        let mut count = HOST_VM_INFO64_COUNT;
        // SAFETY: `stats` is a vm_statistics64 and `count` is its size in integers, as the
        // HOST_VM_INFO64 flavor expects.
        let result = unsafe {
            host_statistics64(
                host,
                HOST_VM_INFO64,
                &mut stats as *mut vm_statistics64 as host_info64_t,
                &mut count,
            )
        };
        if result != KERN_SUCCESS {
            return None;
        }
        // SAFETY: sysconf only reads a system constant.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as f64;
        Some(macos_memory(
            f64::from(stats.internal_page_count),
            f64::from(stats.purgeable_count),
            f64::from(stats.wire_count),
            f64::from(stats.compressor_page_count),
            page,
        ))
    }

    /// The machine's memory in bytes.
    pub fn total() -> Result<f64> {
        let mut bytes: u64 = 0;
        let mut size = size_of::<u64>();
        // SAFETY: hw.memsize is a u64, and `size` says how much room `bytes` has.
        let result = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut bytes as *mut u64).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result != 0 {
            bail!("couldn't read hw.memsize");
        }
        Ok(bytes as f64)
    }

    /// Full command lines for `pids`, from `ps -ww -p <pids> -o pid=,args=`.
    pub fn cmdlines(pids: &[u32]) -> std::collections::HashMap<u32, String> {
        if pids.is_empty() {
            return std::collections::HashMap::new();
        }
        let list: String = pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let Ok(output) = Command::new("ps")
            .args(["-ww", "-p", &list, "-o", "pid=,args="])
            .output()
        else {
            return std::collections::HashMap::new();
        };
        super::parse_ps_args(&String::from_utf8_lossy(&output.stdout))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod system {
    use super::{Holdings, Memory};
    use anyhow::{Result, bail};

    pub fn apps() -> Result<Holdings> {
        bail!("ram reads memory on macOS and Linux only")
    }

    pub fn memory() -> Option<Memory> {
        None
    }

    pub fn total() -> Result<f64> {
        bail!("ram reads memory on macOS and Linux only")
    }

    pub fn cmdlines(_pids: &[u32]) -> std::collections::HashMap<u32, String> {
        std::collections::HashMap::new()
    }
}

/// Parses `ps -ww -p ... -o pid=,args=` lines into a map of pid → full command line.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_ps_args(output: &str) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    for line in output.lines() {
        let Some((pid, rest)) = number_then_rest(line) else {
            continue;
        };
        if !rest.is_empty() {
            map.insert(pid as u32, rest.to_string());
        }
    }
    map
}

fn is_browser(app_name: &str) -> bool {
    let lower = app_name.to_ascii_lowercase();
    [
        "chrome",
        "chromium",
        "ardia",
        "brave",
        "arc",
        "edge",
        "vivaldi",
        "opera",
        "safari",
        "firefox",
        "zen",
        "helium",
        "orion",
        "waterfox",
        "librewolf",
        "floorp",
        "comet",
        "dia",
        "ladybird",
    ]
    .iter()
    .any(|&needle| lower.contains(needle))
}

/// Returns the value of `--flag=<value>` in `args`, delimited by whitespace.
fn flag_value<'a>(args: &'a str, flag: &str) -> Option<&'a str> {
    for token in args.split_whitespace() {
        if let Some(value) = token.strip_prefix(flag)
            && !value.is_empty()
        {
            return Some(value);
        }
    }
    None
}

fn has_flag(args: &str, flag: &str) -> bool {
    args.split_whitespace()
        .any(|token| token == flag || token.starts_with(&format!("{flag}=")))
}

fn extract_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("file://"))
        .unwrap_or(url);
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches("www.");
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn prettify_utility_sub_type(sub: &str) -> String {
    if sub.contains("NetworkService") {
        return "Network".into();
    }
    if sub.contains("StorageService") {
        return "Storage".into();
    }
    if sub.contains("AudioService") {
        return "Audio".into();
    }
    if sub.contains("VideoCaptureService") {
        return "Video Capture".into();
    }
    if sub.contains("DataDecoderService") {
        return "Data Decoder".into();
    }
    if sub.contains("ProxyResolver") {
        return "Proxy Resolver".into();
    }
    if sub.contains("Unzipper") {
        return "Unzipper".into();
    }
    if sub.contains("CdmService") || sub.contains("MediaFoundation") {
        return "Media / DRM".into();
    }
    if sub.contains("OnDeviceModel") || sub.contains("OptimizationGuide") {
        return "On-Device AI".into();
    }
    let tail = sub.rsplit('.').next().unwrap_or(sub);
    let short = tail.strip_suffix("Service").unwrap_or(tail);
    let short = if short.is_empty() { tail } else { short };
    format!("Utility ({short})")
}

/// Turns an app's process `comm` and optional full command line into `(short_label, detail)`.
pub fn describe_process(app_name: &str, comm: &str, args: Option<&str>) -> (String, String) {
    let args = args.map(str::trim).filter(|s| !s.is_empty());
    let detail = args.unwrap_or(comm).to_string();
    let comm_base = comm.rsplit('/').next().unwrap_or(comm).trim();
    let browser = is_browser(app_name);

    // 1. Firefox / Gecko site isolation or helper processes
    if let Some(args_str) = args
        && let Some(origin) =
            flag_value(args_str, "webIsolated=").or_else(|| flag_value(args_str, "webCOOP+COEP="))
        && let Some(host) = extract_host(origin)
    {
        return (host, detail);
    }
    if app_name.eq_ignore_ascii_case("firefox") {
        let label = match comm_base {
            "Isolated Web Co" => Some("Tab (Web Content)"),
            "Web Content" => Some("Web Content"),
            "WebExtensions" => Some("Extensions"),
            "RDD Process" => Some("Media Decoder"),
            "Socket Process" => Some("Network"),
            "Utility Process" => Some("Utility"),
            "Privileged Cont" => Some("Privileged Content"),
            "crashhelper" => Some("Crash Helper"),
            "forkserver" => Some("Fork Server"),
            "firefox" | "firefox-bin" | "firefox-esr"
                if !args.is_some_and(|a| a.contains("-contentproc")) =>
            {
                Some("Browser (main)")
            }
            _ => None,
        };
        if let Some(label) = label {
            return (label.to_string(), detail);
        }
    }

    // 2. Chromium / Electron processes via `--type=...`
    if let Some(args_str) = args
        && let Some(kind) = flag_value(args_str, "--type=")
    {
        let label = match kind {
            "gpu-process" => "GPU".to_string(),
            "zygote" => "Zygote".to_string(),
            "crashpad-handler" => "Crashpad".to_string(),
            "ppapi" | "plugin" => "Plugin".to_string(),
            "utility" => {
                if let Some(sub) = flag_value(args_str, "--utility-sub-type=") {
                    prettify_utility_sub_type(sub)
                } else if let Some(svc) = flag_value(args_str, "--service-name=") {
                    format!("Service ({svc})")
                } else {
                    "Utility".to_string()
                }
            }
            "renderer" => {
                if let Some(url) =
                    flag_value(args_str, "--app-url=").or_else(|| flag_value(args_str, "--url="))
                    && let Some(host) = extract_host(url)
                {
                    host
                } else if has_flag(args_str, "--extension-process") {
                    "Extension".to_string()
                } else if has_flag(args_str, "--instant-process") {
                    "New Tab".to_string()
                } else if let Some(win) = flag_value(args_str, "--vscode-window-kind=") {
                    format!("Window ({win})")
                } else if browser {
                    "Tab (Renderer)".to_string()
                } else {
                    "Renderer".to_string()
                }
            }
            other => other.to_string(),
        };
        return (label, detail);
    }

    // 3. Electron / VS Code / Cursor Node workers
    if let Some(args_str) = args
        && (args_str.contains("--ms-enable-electron-run-as-node")
            || args_str.contains("extensionHost")
            || args_str.contains("tsserver")
            || args_str.contains("ptyHost")
            || args_str.contains("fileWatcher")
            || args_str.contains("sharedProcess"))
    {
        for known in [
            "extensionHost",
            "tsserver",
            "ptyHost",
            "fileWatcher",
            "sharedProcess",
            "eslintServer",
        ] {
            if args_str.contains(known) {
                return (known.to_string(), detail);
            }
        }
        if let Some(script) = args_str.split_whitespace().skip(1).find(|tok| {
            !tok.starts_with('-')
                && (tok.ends_with(".js") || tok.ends_with(".mjs") || tok.ends_with(".cjs"))
        }) {
            let name = script.rsplit('/').next().unwrap_or(script);
            return (name.to_string(), detail);
        }
    }

    // 4. Crashpad handler
    if comm_base.contains("crashpad")
        || args.is_some_and(|a| a.contains("crashpad_handler") || a.contains("crashpad-handler"))
    {
        return ("Crashpad".to_string(), detail);
    }

    // 5. WebKit / Safari helpers
    if comm_base.contains("WebKit.WebContent") {
        return ("Tab (WebContent)".to_string(), detail);
    }
    if comm_base.contains("WebKit.GPU") {
        return ("GPU".to_string(), detail);
    }
    if comm_base.contains("WebKit.Networking") {
        return ("Network".to_string(), detail);
    }

    // 6. macOS `.app` helper suffix fallback (e.g. "Google Chrome Helper (Renderer)")
    if let Some(pos) = comm_base.find("Helper (") {
        let role = comm_base[pos + "Helper (".len()..].trim_end_matches(')');
        let label = match role {
            "Renderer" if browser => "Tab (Renderer)".to_string(),
            other => other.to_string(),
        };
        return (label, detail);
    }
    if comm_base.ends_with(" Helper") {
        return ("Helper".to_string(), detail);
    }

    // 7. Main browser process (no --type= and not a helper)
    if browser && comm_base.eq_ignore_ascii_case(app_name) {
        return ("Browser (main)".to_string(), detail);
    }

    // 8. General CLI / interpreter processes: show binary + first non-flag arg
    if let Some(args_str) = args {
        let mut tokens = args_str.split_whitespace();
        let bin = tokens
            .next()
            .map(|t| t.rsplit('/').next().unwrap_or(t))
            .unwrap_or(comm_base);
        if let Some(arg) = tokens.find(|t| !t.starts_with('-')) {
            let short_arg = if arg.contains('/') && !arg.contains("://") {
                arg.rsplit('/').next().unwrap_or(arg)
            } else {
                arg
            };
            if !short_arg.is_empty() {
                if bin.eq_ignore_ascii_case(app_name) {
                    return (short_arg.to_string(), detail);
                }
                return (format!("{bin} {short_arg}"), detail);
            }
        }
    }

    (comm_base.to_string(), detail)
}

type TabTitles = HashMap<u32, Vec<String>>;

fn parse_ardia_tabs(stdout: &[u8]) -> TabTitles {
    let Ok(tabs) = serde_json::from_slice::<Vec<serde_json::Value>>(stdout) else {
        return HashMap::new();
    };
    let mut by_pid = TabTitles::new();
    for tab in tabs {
        let Some(pid) = tab["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|&pid| pid > 0)
        else {
            continue;
        };
        for field in ["customTitle", "title"] {
            if let Some(title) = tab[field].as_str() {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                if !title.is_empty() {
                    by_pid.entry(pid).or_default().push(title);
                    break;
                }
            }
        }
    }
    by_pid
}

fn ardia_tab_titles() -> TabTitles {
    std::process::Command::new("ardia")
        .args(["tabs", "--usage", "--json", "--flat"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|result| result.status.success())
        .map_or_else(HashMap::new, |result| parse_ardia_tabs(&result.stdout))
}

/// Sends `signal` to process `pid`.
pub fn send_signal(pid: u32, signal: Signal) -> io::Result<()> {
    let number = match signal {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    let pid =
        libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: kill only reads its arguments; a pid that no longer exists returns ESRCH.
    if unsafe { libc::kill(pid, number) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

type Reading = Option<(f64, Memory, Holdings)>;

#[derive(Clone, Debug)]
struct RawProcess {
    pid: u32,
    bytes: f64,
    comm: String,
}

pub struct Live {
    machine: String,
    total: f64,
    samples: Vec<Sample>,
    colors: HashMap<String, Color>,
    rows: Vec<AppInfo>,
    busy: bool,
    last: f64,
    // Each app's process IDs in the latest sample.
    pids: HashMap<String, Vec<u32>>,
    // Each app's individual processes in the latest sample.
    procs: HashMap<String, Vec<RawProcess>>,
    // Per-PID CPU use since the sample before, in percent of one core.
    proc_cpu: HashMap<u32, f64>,
    // Cached command lines for PIDs of the currently inspected app.
    cmdlines: HashMap<u32, String>,
    inspected: Option<String>,
    ardia_tabs: TabTitles,
    ardia_request: Option<Receiver<TabTitles>>,
    last_tab_request: Option<f64>,
    // The CPU time each process had used at the latest sample, and when that was.
    cpu: HashMap<u32, f64>,
    cpu_at: Option<f64>,
    sender: Sender<Reading>,
    receiver: Receiver<Reading>,
}

impl Live {
    pub fn new() -> Result<Self> {
        let total = system::total()? / GB;
        let apps = system::apps().context("can't read what each app holds")?;
        let memory = system::memory().context("can't read the memory in use")?;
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
            pids: HashMap::new(),
            procs: HashMap::new(),
            proc_cpu: HashMap::new(),
            cmdlines: HashMap::new(),
            inspected: None,
            ardia_tabs: HashMap::new(),
            ardia_request: None,
            last_tab_request: None,
            cpu: HashMap::new(),
            cpu_at: None,
            sender,
            receiver,
        };
        // The first sample is read before the first frame, so the screen never starts empty.
        live.record(0.0, memory, &apps);
        Ok(live)
    }

    fn color_of(&mut self, name: &str) -> Color {
        let next = PALETTE
            .get(self.colors.len() % PALETTE.len())
            .copied()
            .unwrap_or(OTHER);
        *self.colors.entry(name.to_string()).or_insert(next)
    }

    fn refresh_cmdlines(&mut self) {
        let Some(name) = self.inspected.as_deref() else {
            return;
        };
        let Some(pids) = self.pids.get(name) else {
            return;
        };
        let missing: Vec<u32> = pids
            .iter()
            .copied()
            .filter(|pid| !self.cmdlines.contains_key(pid))
            .collect();
        if !missing.is_empty() {
            self.cmdlines.extend(system::cmdlines(&missing));
        }
    }

    fn refresh_tab_titles(&mut self, time: f64) {
        let inspecting_ardia = self
            .inspected
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("Ardia"));
        if let Some(request) = &self.ardia_request {
            let titles = match request.try_recv() {
                Ok(titles) => titles,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => HashMap::new(),
            };
            self.ardia_request = None;
            if inspecting_ardia {
                self.ardia_tabs = titles;
            }
        }
        if inspecting_ardia
            && self
                .last_tab_request
                .is_none_or(|last| time - last >= TAB_REFRESH)
        {
            let (sender, receiver) = mpsc::channel();
            self.ardia_request = Some(receiver);
            self.last_tab_request = Some(time);
            // Ardia measures CPU for this query, which can take a few seconds.
            thread::spawn(move || {
                let _ = sender.send(ardia_tab_titles());
            });
        }
    }

    fn record(&mut self, time: f64, memory: Memory, apps: &Holdings) {
        let (mut sample, listed, processes) = sample_of(time, memory, apps);
        if let Some(before) = self.cpu_at.filter(|before| time > *before) {
            let dt = (time - before).max(0.001);
            sample.cpu = cpu_of(apps, &self.cpu, dt);
            self.proc_cpu = apps
                .iter()
                .flat_map(|(_, held)| held.pids.iter().copied().zip(held.cpu.iter().copied()))
                .filter_map(|(pid, now)| {
                    let prev = self.cpu.get(&pid)?;
                    Some((pid, (now - prev).max(0.0) / dt * 100.0))
                })
                .collect();
        }
        self.cpu = apps
            .iter()
            .flat_map(|(_, held)| held.pids.iter().copied().zip(held.cpu.iter().copied()))
            .collect();
        self.cpu_at = Some(time);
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
        self.pids = apps
            .iter()
            .map(|(name, held)| (name.clone(), held.pids.clone()))
            .collect();
        self.procs = apps
            .iter()
            .map(|(name, held)| {
                let items = held
                    .pids
                    .iter()
                    .enumerate()
                    .map(|(i, &pid)| RawProcess {
                        pid,
                        bytes: held.mem.get(i).copied().unwrap_or(0.0),
                        comm: held.comms.get(i).cloned().unwrap_or_default(),
                    })
                    .collect();
                (name.clone(), items)
            })
            .collect();
        self.cmdlines.retain(|pid, _| self.cpu.contains_key(pid));
        self.ardia_tabs.retain(|pid, _| self.cpu.contains_key(pid));
        self.refresh_cmdlines();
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
    fn pids(&self, name: &str) -> &[u32] {
        self.pids.get(name).map_or(&[], Vec::as_slice)
    }
    fn cpu(&self, name: &str, time: f64) -> Option<f64> {
        self.samples.last()?.cpu.get(name)?;
        Some(self.at(time, |sample| sample.cpu.get(name).copied().unwrap_or(0.0)))
    }
    fn processes(&self, name: &str, _time: f64) -> Vec<ProcessInfo> {
        let Some(items) = self.procs.get(name) else {
            return Vec::new();
        };
        let mut list: Vec<ProcessInfo> = items
            .iter()
            .map(|item| {
                let args = self.cmdlines.get(&item.pid).map(String::as_str);
                let (label, detail) = describe_process(name, &item.comm, args);
                let tabs = if name.eq_ignore_ascii_case("Ardia") {
                    self.ardia_tabs.get(&item.pid).cloned().unwrap_or_default()
                } else {
                    Vec::new()
                };
                let label = match tabs.as_slice() {
                    [] => label,
                    [title] => title.clone(),
                    [title, ..] => format!("{} tabs · {title}", tabs.len()),
                };
                ProcessInfo {
                    pid: item.pid,
                    label,
                    detail,
                    tabs,
                    memory: item.bytes / GB,
                    cpu: self.proc_cpu.get(&item.pid).copied(),
                }
            })
            .collect();
        list.sort_by(|a, b| b.memory.total_cmp(&a.memory).then(a.pid.cmp(&b.pid)));
        list
    }
    fn inspect(&mut self, name: Option<&str>) {
        self.inspected = name.map(str::to_string);
        if !name.is_some_and(|name| name.eq_ignore_ascii_case("Ardia")) {
            self.ardia_tabs.clear();
            self.last_tab_request = None;
        }
        self.refresh_cmdlines();
    }
    fn tick(&mut self, time: f64) {
        self.refresh_tab_titles(time);
        while let Ok(reading) = self.receiver.try_recv() {
            self.busy = false;
            if let Some((at, memory, apps)) = reading {
                self.record(at, memory, &apps);
            }
        }
        if self.busy || time - self.last < EVERY {
            return;
        }
        self.busy = true;
        self.last = time;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let reading = system::apps()
                .ok()
                .and_then(|apps| Some((time, system::memory()?, apps)));
            let _ = sender.send(reading);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ardia_titles_keep_shared_tabs_and_skip_unattributed_rows() {
        let tabs = parse_ardia_tabs(
            br#"[
                {"pid": 123, "title": "First\npage"},
                {"pid": 123, "title": "Second page", "customTitle": " My tab "},
                {"pid": 456, "title": "Third page", "customTitle": " "},
                {"pid": null, "title": "Sleeping"},
                {"pid": 0, "title": "No process"},
                {"pid": 789, "title": ""}
            ]"#,
        );
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[&123], ["First page", "My tab"]);
        assert_eq!(tabs[&456], ["Third page"]);
        assert!(parse_ardia_tabs(b"unavailable").is_empty());
    }

    fn holding(apps: &Holdings, name: &str) -> Option<Holding> {
        apps.iter()
            .find(|(app, _)| app == name)
            .map(|(_, holding)| holding.clone())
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
                "  501  1048576   1:02.50 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "  502  2097152   0:00.25 /Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
                "  610   524288   0:03.00 /usr/local/bin/node",
                "    2        0   0:00.00 kthreadd",
                "garbage",
                "  611 garbage",
                "  612   524288 garbage /usr/bin/broken",
            ]
            .join("\n")
            .as_str(),
        );
        assert_eq!(
            holding(&apps, "Google Chrome"),
            Some(Holding {
                bytes: 3.0 * GB,
                processes: 2,
                largest: 2.0 * GB,
                pids: vec![501, 502],
                cpu: vec![62.5, 0.25],
                mem: vec![1.0 * GB, 2.0 * GB],
                comms: vec![
                    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into(),
                    "/Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)".into(),
                ],
            })
        );
        assert_eq!(holding(&apps, "node").map(|app| app.bytes), Some(0.5 * GB));
        assert_eq!(holding(&apps, "kthreadd"), None);
        assert_eq!(holding(&apps, "broken"), None);
    }

    #[test]
    fn cpu_times_from_ps_are_read_in_seconds() {
        assert_eq!(parse_cpu_time("0:00.25"), Some(0.25));
        assert_eq!(parse_cpu_time("125:30.00"), Some(125.0 * 60.0 + 30.0));
        assert_eq!(parse_cpu_time("01:02:03"), Some(3723.0));
        assert_eq!(parse_cpu_time("2-01:00:00"), Some(2.0 * 86400.0 + 3600.0));
        assert_eq!(parse_cpu_time("garbage"), None);
    }

    #[test]
    fn cpu_use_is_the_cpu_time_each_app_used_since_the_sample_before() {
        let app = |pids: Vec<u32>, cpu: Vec<f64>| Holding {
            bytes: GB,
            processes: pids.len() as u32,
            largest: GB,
            mem: vec![GB; pids.len()],
            comms: vec![String::new(); pids.len()],
            pids,
            cpu,
        };
        let apps: Holdings = vec![
            // 1.5 s over 2 s, on two cores: 75% of one core.
            ("busy".into(), app(vec![1, 2], vec![11.0, 20.5])),
            // A process started since the sample before isn't counted until the next one.
            ("new".into(), app(vec![3], vec![4.0])),
            // A reused pid with less CPU time than before never goes negative.
            ("reused".into(), app(vec![4], vec![1.0])),
        ];
        let before = HashMap::from([(1, 10.0), (2, 20.0), (4, 9.0)]);
        let cpu = cpu_of(&apps, &before, 2.0);
        assert_eq!(cpu["busy"], 75.0);
        assert_eq!(cpu["new"], 0.0);
        assert_eq!(cpu["reused"], 0.0);
    }

    #[test]
    fn used_memory_on_macos_is_counted_the_way_activity_monitor_counts_it() {
        // Anonymous 410000, purgeable 10000, wired 150000, compressed 50000, 16 KB pages.
        assert_eq!(
            macos_memory(410000.0, 10000.0, 150000.0, 50000.0, 16384.0).used,
            (410000.0 - 10000.0 + 150000.0 + 50000.0) * 16384.0
        );
    }

    #[test]
    fn macos_system_keeps_its_wired_memory_when_app_rss_exceeds_used() {
        let apps =
            parse_ps("123 10485760 0:00.00 /Applications/Browser.app/Contents/MacOS/Browser");
        let memory = macos_memory(410000.0, 10000.0, 150000.0, 50000.0, 16384.0);
        let (sample, _, _) = sample_of(1.0, memory, &apps);
        assert!(sample.values["Browser"] > sample.used);
        assert_eq!(sample.values["system"], 150000.0 * 16384.0 / GB);
    }

    #[test]
    fn linux_names_cut_at_15_bytes_are_restored_from_the_executable_or_argv0() {
        assert_eq!(linux_name("node", Some("/usr/bin/node"), None), "node");
        assert_eq!(
            linux_name(
                "systemd-journal",
                Some("/usr/lib/systemd/systemd-journald"),
                None
            ),
            "systemd-journald"
        );
        // Another user's process: no executable link, but argv[0] is readable.
        assert_eq!(
            linux_name(
                "gnome-shell-cal",
                None,
                Some("/usr/libexec/gnome-shell-calendar-server")
            ),
            "gnome-shell-calendar-server"
        );
        // A rewritten command line, and a deleted executable.
        assert_eq!(
            linux_name(
                "chrome_crashpad",
                None,
                Some("/opt/chrome/chrome_crashpad_handler --monitor-self")
            ),
            "chrome_crashpad_handler"
        );
        assert_eq!(
            linux_name(
                "code-insiders-x",
                Some("/opt/code-insiders-x64 (deleted)"),
                None
            ),
            "code-insiders-x64"
        );
        // Nothing longer that matches: keep comm.
        assert_eq!(
            linux_name("kworker/R-netns", None, Some("")),
            "kworker/R-netns"
        );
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
                        pids: vec![index],
                        cpu: vec![0.0],
                        mem: vec![bytes],
                        comms: vec![format!("app{index}")],
                    },
                )
            })
            .collect();
        let memory = |used| Memory { used, wired: None };
        let (sample, listed, processes) = sample_of(3.0, memory(10.0 * GB), &apps);
        assert_eq!(listed.len(), 12);
        assert_eq!(listed[0], "app0");
        assert_eq!(processes.get("app11"), Some(&1));
        assert!((sample.values["system"] - (10.0 - 7.8)).abs() < 1e-9);
        // Shared pages can make the apps add up to more than is in use: system never goes negative.
        assert_eq!(sample_of(3.0, memory(GB), &apps).0.values["system"], 0.0);
    }

    #[test]
    fn process_descriptions_label_browser_electron_and_cli_subprocesses() {
        assert_eq!(
            describe_process(
                "Google Chrome",
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                Some("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --flag")
            )
            .0,
            "Browser (main)"
        );
        assert_eq!(
            describe_process(
                "Google Chrome",
                "Google Chrome Helper (Renderer)",
                Some("/opt/chrome/chrome --type=renderer --renderer-client-id=4")
            )
            .0,
            "Tab (Renderer)"
        );
        assert_eq!(
            describe_process(
                "Ardia",
                "Ardia Helper (Renderer)",
                Some("/Applications/Ardia.app/Contents/MacOS/Ardia --type=renderer --app-url=https://www.github.com/cesarferreira/ram")
            )
            .0,
            "github.com"
        );
        assert_eq!(
            describe_process(
                "Google Chrome",
                "chrome",
                Some("/opt/chrome/chrome --type=renderer --extension-process")
            )
            .0,
            "Extension"
        );
        assert_eq!(
            describe_process(
                "Google Chrome",
                "chrome",
                Some("/opt/chrome/chrome --type=gpu-process")
            )
            .0,
            "GPU"
        );
        assert_eq!(
            describe_process(
                "Google Chrome",
                "chrome",
                Some("/opt/chrome/chrome --type=utility --utility-sub-type=network.mojom.NetworkService")
            )
            .0,
            "Network"
        );
        assert_eq!(
            describe_process(
                "Cursor",
                "Cursor Helper",
                Some("/Applications/Cursor.app/Contents/MacOS/Cursor --ms-enable-electron-run-as-node /resources/app/out/bootstrap-fork.js --type=extensionHost")
            )
            .0,
            "extensionHost"
        );
        assert_eq!(
            describe_process(
                "Firefox",
                "Isolated Web Co",
                Some("/usr/lib/firefox/firefox -contentproc -childID 3 webIsolated=https://news.ycombinator.com")
            )
            .0,
            "news.ycombinator.com"
        );
        assert_eq!(
            describe_process(
                "Firefox",
                "Isolated Web Co",
                Some("/usr/lib/firefox/firefox -contentproc")
            )
            .0,
            "Tab (Web Content)"
        );
        assert_eq!(
            describe_process(
                "node",
                "node",
                Some("/usr/local/bin/node /app/node_modules/.bin/vite --port 3000")
            )
            .0,
            "vite"
        );
    }

    #[test]
    fn ps_args_output_maps_pids_to_full_command_lines() {
        let parsed = parse_ps_args(
            "  501 /opt/chrome/chrome --type=gpu-process\n  502 /usr/bin/node server.js\nbad\n",
        );
        assert_eq!(
            parsed.get(&501).map(String::as_str),
            Some("/opt/chrome/chrome --type=gpu-process")
        );
        assert_eq!(
            parsed.get(&502).map(String::as_str),
            Some("/usr/bin/node server.js")
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn firefox_helpers_count_toward_one_app() {
        use std::fs;
        use std::os::unix::fs::symlink;

        let proc = std::env::temp_dir().join(format!("ram-firefox-test-{}", std::process::id()));
        fs::create_dir(&proc).unwrap();
        let processes = [
            (100, "crashhelper", "/opt/firefox/crashhelper"),
            (101, "firefox-bin", "/opt/firefox/firefox-bin"),
            (102, "forkserver", "/opt/firefox/firefox-bin"),
            (103, "WebExtensions", "/opt/firefox/firefox-bin"),
            (104, "RDD Process", "/opt/firefox/firefox-bin"),
            (105, "Utility Process", "/opt/firefox/firefox-bin"),
            (106, "Isolated Web Co", "/opt/firefox/firefox-bin (deleted)"),
            (107, "Utility Process", "/opt/other/utility"),
            (108, "crashhelper", "/opt/other/crashhelper"),
            (109, "firefox-esr", "/usr/lib/firefox-esr/firefox-esr"),
            (110, "firefox", "/usr/lib/firefox/firefox"),
            (111, "forkserver", ""),
        ];
        for (pid, comm, exe) in processes {
            let dir = proc.join(pid.to_string());
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("statm"), format!("1000 {pid} 0 0 0 0 0\n")).unwrap();
            fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
            if !exe.is_empty() {
                symlink(exe, dir.join("exe")).unwrap();
            }
        }

        let apps = system::apps_in(&proc, 4096.0, 100.0);
        fs::remove_dir_all(proc).unwrap();
        let apps: HashMap<_, _> = apps.unwrap().into_iter().collect();
        assert!(apps.contains_key("Firefox"), "{apps:?}");
        let firefox = &apps["Firefox"];
        let mut pids = firefox.pids.clone();
        pids.sort_unstable();
        assert_eq!(pids, [100, 101, 102, 103, 104, 105, 106, 109, 110]);
        assert_eq!(firefox.processes, 9);
        assert_eq!(firefox.bytes, pids.iter().sum::<u32>() as f64 * 4096.0);
        assert_eq!(firefox.largest, 110.0 * 4096.0);
        assert_eq!(apps["Utility Process"].pids, [107]);
        assert_eq!(apps["crashhelper"].pids, [108]);
        assert_eq!(apps["forkserver"].pids, [111]);
    }

    #[test]
    fn cpu_time_is_user_plus_system_ticks_after_the_name() {
        let stat = "42 (Web (Content) 1) S 1 42 42 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 9 0";
        assert_eq!(system::cpu_seconds(stat, 100.0), Some(3.0));
        assert_eq!(system::cpu_seconds("42 (cut", 100.0), None);
    }

    #[test]
    fn a_busy_process_shows_cpu_time() {
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < 300 {
            std::hint::black_box(start.elapsed());
        }
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        let apps = system::apps().unwrap();
        let this = apps.iter().find(|(app, _)| *app == name).unwrap();
        assert!(this.1.cpu.iter().sum::<f64>() >= 0.1, "{:?}", this.1.cpu);
    }

    #[test]
    fn a_running_process_is_listed_with_its_pid_and_sigterm_ends_it() {
        use std::os::unix::process::ExitStatusExt;
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let apps = system::apps().unwrap();
        let sleep = apps
            .iter()
            .find(|(name, _)| name == "sleep")
            .map(|(_, held)| &held.pids);
        assert!(
            sleep.is_some_and(|pids| pids.contains(&child.id())),
            "{sleep:?}"
        );
        send_signal(child.id(), Signal::Term).unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
        // Gone now: signalling it again reports ESRCH, which the dashboard ignores.
        let gone = send_signal(child.id(), Signal::Kill).unwrap_err();
        assert_eq!(gone.raw_os_error(), Some(libc::ESRCH));
    }

    #[test]
    fn proc_sees_this_process_under_its_full_name() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        let apps = system::apps().unwrap();
        let this = apps.iter().find(|(app, _)| *app == name);
        assert!(
            this.is_some_and(|(_, held)| held.bytes > 0.0),
            "{name} not in /proc reading"
        );
    }

    #[test]
    #[ignore = "prints the /proc reading next to ps; run with --ignored --nocapture"]
    fn proc_matches_ps() {
        let apps = system::apps().unwrap();
        let output = std::process::Command::new("ps")
            .args(["-A", "-o", "pid=,rss=,time=,comm="])
            .output()
            .unwrap();
        let ps = parse_ps(&String::from_utf8_lossy(&output.stdout));
        let sum = |apps: &Holdings| apps.iter().map(|(_, held)| held.bytes).sum::<f64>() / GB;
        let count = |apps: &Holdings| apps.iter().map(|(_, held)| held.processes).sum::<u32>();
        println!(
            "proc: {:.2} GB in {} processes, {} apps",
            sum(&apps),
            count(&apps),
            apps.len()
        );
        println!(
            "ps:   {:.2} GB in {} processes, {} apps",
            sum(&ps),
            count(&ps),
            ps.len()
        );
        let restored: Vec<&String> = apps
            .iter()
            .map(|(app, _)| app)
            .filter(|app| app.len() > COMM)
            .collect();
        println!("names longer than comm: {restored:?}");
    }
}
