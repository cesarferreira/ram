// Where the dashboard's numbers come from: the scripted scenario or the machine itself. Times are
// seconds since the dashboard started; memory is in GB.

use ratatui::style::Color;

pub const fn hex(value: u32) -> Color {
    Color::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// One row of the dashboard: an app, or a group such as "other" and "system".
#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    pub name: String,
    pub color: Color,
    pub processes: u32,
    /// Grouped rows are drawn muted, kept at the bottom, and never raise events.
    pub group: bool,
}

/// What the kill shortcut sends: SIGTERM asks a process to quit, SIGKILL ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

impl Signal {
    pub fn name(self) -> &'static str {
        match self {
            Signal::Term => "SIGTERM",
            Signal::Kill => "SIGKILL",
        }
    }
}

/// One process belonging to an app, shown when drilling into that app.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Short human-readable label (e.g. "Tab (Renderer)", "GPU", "Network", or command name).
    pub label: String,
    /// Full command line or detail shown in the inspector footer.
    pub detail: String,
    /// Browser tab titles associated with this process, when the browser exposes them.
    pub tabs: Vec<String>,
    /// Memory held, in GB.
    pub memory: f64,
    /// CPU use in percent of one core, or None when unknown.
    pub cpu: Option<f64>,
}

/// How an app's memory moved: `amount` GB over `seconds`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trend {
    pub amount: f64,
    pub seconds: f64,
}

pub trait Source {
    fn live(&self) -> bool;
    fn machine(&self) -> &str;
    /// The machine's memory, in GB.
    fn total(&self) -> f64;
    /// The rows to show now.
    fn apps(&self) -> &[AppInfo];
    /// The GB an app held at `time`.
    fn value(&self, name: &str, time: f64) -> f64;
    /// The GB in use at `time`.
    fn used(&self, time: f64) -> f64;
    /// The GB its largest process held at `time`.
    fn largest(&self, name: &str, time: f64) -> f64;
    /// How it is moving at `time`, or None while it holds steady.
    fn trend(&self, name: &str, time: f64) -> Option<Trend>;
    /// The IDs of the processes an app runs, as last sampled: none for the demo and for groups.
    fn pids(&self, _name: &str) -> &[u32] {
        &[]
    }
    /// Its CPU use at `time`, in percent of one core, or None when unknown: before a live source has
    /// two samples, and for "system".
    fn cpu(&self, _name: &str, _time: f64) -> Option<f64> {
        None
    }
    /// The individual processes of `name`, largest memory first. Empty for groups.
    fn processes(&self, _name: &str, _time: f64) -> Vec<ProcessInfo> {
        Vec::new()
    }
    /// Tells a live source which app is currently being inspected so it can look up process details.
    fn inspect(&mut self, _name: Option<&str>) {}
    /// Called every frame: a live source samples here.
    fn tick(&mut self, _time: f64) {}
}

pub const PALETTE: [Color; 10] = [
    hex(0x5fb98a),
    hex(0x4a8f6c),
    hex(0x55a882),
    hex(0x3f7f86),
    hex(0x4a6d9a),
    hex(0x57658a),
    hex(0x5f6f78),
    hex(0x545b66),
    hex(0x4b5d58),
    hex(0x3e4652),
];
pub const OTHER: Color = hex(0x2f3a3a);
pub const SYSTEM: Color = hex(0x2a3131);
