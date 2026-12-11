// The dashboard: what each frame draws, and the keys it answers. Frame time is in milliseconds
// since the app started; the model's time is in seconds since the replay started.

use crate::canvas::{Canvas, Direction, Rect, Style, split, truncate, width_of};
use crate::motion::{Spring, Transition, ease_out};
use crate::sim::{CRIT, HIGH, Load, load_of};
use crate::source::{AppInfo, OTHER, ProcessInfo, Signal, Source, hex};
use chrono::{Local, TimeZone};
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

const BG: Color = hex(0x0b0f10);
const FG: Color = hex(0xd5d9d6);
const MUTED: Color = hex(0x7b8486);
const DIM: Color = hex(0x454d4f);
const RULE: Color = hex(0x1d2426);
const BORDER: Color = hex(0x262e30);
const SELECTED: Color = hex(0x1a1a14);
const FREE: Color = hex(0x141a1c);
const PLOT: Color = hex(0x0f1517);
const FILL: Color = hex(0x16221e);
const GREEN: Color = hex(0x5fc28f);
const YELLOW: Color = hex(0xd9c86a);
const RED: Color = hex(0xe0675f);
const WHITE: Color = hex(0xffffff);

const SPARK: [&str; 3] = [".", "·", "˙"];
const EIGHTHS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
// How far back the chart and the sparklines reach, in seconds.
const CHART_SPAN: f64 = 20.0;
const SPARK_SPAN: f64 = 4.0;
// The GB an app must grow or shrink by in SPARK_SPAN seconds to turn hot and log an event.
const HOT: f64 = 0.5;
// The chart's floor, as a share of the machine's memory.
const FLOOR: f64 = 0.22;

fn load_color(load: Load) -> Color {
    match load {
        Load::Nominal => GREEN,
        Load::High => YELLOW,
        Load::Crit => RED,
    }
}

/// JavaScript's Math.round: halves go up, also below zero.
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn sign(value: f64) -> i8 {
    if value > 0.0 {
        1
    } else if value < 0.0 {
        -1
    } else {
        0
    }
}

fn channels(color: Color) -> [f64; 3] {
    match color {
        Color::Rgb(r, g, b) => [r as f64, g as f64, b as f64],
        _ => [0.0; 3],
    }
}

/// A color between `from` and `to`, in 16 steps, so animating it adds few styles.
fn mix(from: Color, to: Color, amount: f64) -> Color {
    let step = round(amount.clamp(0.0, 1.0) * 16.0) / 16.0;
    if step <= 0.0 {
        return from;
    }
    if step >= 1.0 {
        return to;
    }
    let a = channels(from);
    let b = channels(to);
    let channel = |index: usize| round(a[index] + (b[index] - a[index]) * step) as u8;
    Color::Rgb(channel(0), channel(1), channel(2))
}

fn gb(value: f64) -> String {
    format!("{value:.2}")
}

fn mem_label(value_gb: f64) -> String {
    if value_gb >= 1.0 {
        format!("{value_gb:.2} GB")
    } else {
        format!("{:.0} MB", round(value_gb * 1024.0))
    }
}

fn signed(value: f64, digits: usize) -> String {
    format!(
        "{}{:.digits$}",
        if value >= 0.0 { "+" } else { "−" },
        value.abs()
    )
}

fn clock(wall: i64) -> String {
    match Local.timestamp_millis_opt(wall).single() {
        Some(date) => date.format("%H:%M:%S").to_string(),
        None => String::from("--:--:--"),
    }
}

/// How the apps panel splits its rows: the list, and the inspector under it.
fn list_layout(rows: i32) -> (i32, i32) {
    let footer = if rows >= 10 {
        5
    } else if rows >= 7 {
        2
    } else {
        0
    };
    (footer, (rows - 2 - footer).max(1))
}

#[derive(Clone, Debug)]
enum EventText {
    /// A signal the kill shortcut sent to an app's processes.
    Kill {
        name: String,
        signal: Signal,
        count: usize,
    },
    /// An app growing or shrinking: its amount climbs while it grows.
    Move {
        name: String,
        amount: Rc<Cell<f64>>,
    },
    Load {
        from: Load,
        to: Load,
    },
}

#[derive(Clone, Debug)]
struct LogEvent {
    wall: i64,
    born: f64,
    icon: &'static str,
    color: Color,
    text: EventText,
}

impl LogEvent {
    fn line(&self) -> String {
        match &self.text {
            EventText::Move { name, amount } => format!("{name} {} GB", signed(amount.get(), 1)),
            EventText::Load { from, to } => format!("load {} → {}", from.as_str(), to.as_str()),
            EventText::Kill {
                name,
                signal,
                count,
            } => {
                let noun = if *count == 1 { "process" } else { "processes" };
                format!("{name} {} → {count} {noun}", signal.name())
            }
        }
    }
}

/// An app moving by more than HOT: the largest amount seen so far, shared with its event.
struct Move {
    amount: Rc<Cell<f64>>,
}

pub enum Action {
    Quit,
    Redraw,
    None,
}

/// Sends a signal to one process: the real one calls kill(2), tests record what they're asked.
pub type Sender = Box<dyn FnMut(u32, Signal) -> io::Result<()>>;

/// A kill waiting for `y`.
struct Confirm {
    name: String,
    pids: Vec<u32>,
    signal: Signal,
    /// Set when killing one individual process from the drill-down view.
    pid_only: Option<u32>,
}

/// The drill-down view showing the individual processes of one app.
struct Drill {
    app: String,
    color: Color,
    selected: Option<u32>,
    scroll: usize,
    processes: Vec<ProcessInfo>,
}

/// A line the footer shows for a few seconds after a key: what a kill did, or why it couldn't.
struct Notice {
    text: String,
    color: Color,
    born: f64,
}

// How long a notice stays in the footer, in milliseconds.
const NOTICE: f64 = 4000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Right,
    Backspace,
    Left,
    Char(char),
    Escape,
}

pub struct Dashboard {
    source: Box<dyn Source>,
    values: HashMap<String, Spring>,
    rows: HashMap<String, Spring>,
    heat: HashMap<String, Transition>,
    used: Spring,
    reveal: Transition,
    selection_row: Spring,
    started: f64,
    // The wall clock when the replay started: events and the footer clock count from it.
    started_wall: i64,
    // A wall clock to use instead of the real one, for recordings.
    pinned_wall: Option<i64>,
    selected: String,
    drill: Option<Drill>,
    events: Vec<LogEvent>,
    moves: HashMap<String, Move>,
    last_load: Load,
    order: Vec<AppInfo>,
    // The apps that didn't fit on the screen this frame: they're shown together as "other".
    folded: Vec<AppInfo>,
    send: Sender,
    confirm: Option<Confirm>,
    // Apps sent SIGTERM: killing one again while it's still listed sends SIGKILL.
    terminated: HashSet<String>,
    // Individual PIDs sent SIGTERM from the drill-down view.
    terminated_pids: HashSet<u32>,
    notice: Option<Notice>,
    // The last frame's time, for notices raised by keys between frames.
    last_now: f64,
    // A newer release, once the background check finds one.
    updates: Option<Receiver<String>>,
    newer: Option<String>,
}

impl Dashboard {
    pub fn new(source: Box<dyn Source>) -> Self {
        let mut dashboard = Self {
            source,
            values: HashMap::new(),
            rows: HashMap::new(),
            heat: HashMap::new(),
            used: Spring::new(0.0, 150.0, 17.0),
            reveal: Transition::new(0.0, 900.0, ease_out),
            selection_row: Spring::new(0.0, 300.0, 28.0),
            started: -1.0,
            started_wall: Local::now().timestamp_millis(),
            pinned_wall: None,
            selected: String::new(),
            drill: None,
            events: Vec::new(),
            moves: HashMap::new(),
            last_load: Load::Nominal,
            order: Vec::new(),
            folded: Vec::new(),
            send: Box::new(crate::live::send_signal),
            confirm: None,
            terminated: HashSet::new(),
            terminated_pids: HashSet::new(),
            notice: None,
            last_now: 0.0,
            updates: None,
            newer: None,
        };
        dashboard.replay();
        dashboard
    }

    /// Uses `wall` (milliseconds since the epoch) as the time the replay started.
    pub fn pin_clock(&mut self, wall: i64) {
        self.pinned_wall = Some(wall);
    }

    /// Sends signals with `send` instead of kill(2).
    #[cfg(test)]
    fn with_sender(mut self, send: Sender) -> Self {
        self.send = send;
        self
    }

    /// Shows a banner in the header when `newer` sends the version of a newer release.
    pub fn watch_updates(&mut self, newer: Receiver<String>) {
        self.updates = Some(newer);
    }

    pub fn replay(&mut self) {
        self.started = -1.0;
        self.events.clear();
        self.moves.clear();
        self.last_load = load_of(self.source.used(0.0) / self.source.total());
        for spring in self.values.values_mut() {
            spring.set(0.0);
        }
        for item in self.heat.values_mut() {
            item.set(0.0);
        }
        self.used.set(0.0);
        self.reveal.set(0.0);
    }

    fn total_label(&self) -> String {
        format!("{}", round(self.source.total()))
    }

    // The model, read at the frame's time

    /// The GB a row holds: "other" includes the apps folded into it.
    fn value_of(&self, name: &str, time: f64) -> f64 {
        let mut value = self.source.value(name, time);
        if name == "other" {
            for app in &self.folded {
                value += self.source.value(&app.name, time);
            }
        }
        value
    }

    fn largest_of(&self, name: &str, time: f64) -> f64 {
        let mut largest = self.source.largest(name, time);
        if name == "other" {
            for app in &self.folded {
                largest = largest.max(self.source.largest(&app.name, time));
            }
        }
        largest
    }

    /// The CPU a row uses, in percent of one core: "other" includes the apps folded into it.
    fn cpu_of(&self, name: &str, time: f64) -> Option<f64> {
        let mut cpu = self.source.cpu(name, time);
        if name == "other" {
            for app in &self.folded {
                if let Some(more) = self.source.cpu(&app.name, time) {
                    cpu = Some(cpu.unwrap_or(0.0) + more);
                }
            }
        }
        cpu
    }

    fn delta_of(&self, name: &str, time: f64) -> f64 {
        self.value_of(name, time) - self.value_of(name, time - SPARK_SPAN)
    }

    /// Logs an app that moves by more than HOT once per move, and every change of load.
    fn track(&mut self, time: f64, born: f64) {
        let wall = self.started_wall + (time * 1000.0) as i64;
        let apps: Vec<String> = self
            .source
            .apps()
            .iter()
            .filter(|app| !app.group)
            .map(|app| app.name.clone())
            .collect();
        for name in apps {
            let delta = self.delta_of(&name, time);
            let amount = self
                .source
                .trend(&name, time)
                .map_or(delta, |trend| trend.amount);
            if let Some(existing) = self.moves.get(&name) {
                let current = existing.amount.get();
                if amount.abs() > current.abs() && sign(amount) == sign(current) {
                    existing.amount.set(amount);
                }
                if delta.abs() < HOT * 0.4 {
                    self.moves.remove(&name);
                }
            } else if delta.abs() > HOT {
                let up = delta > 0.0;
                let shared = Rc::new(Cell::new(amount));
                self.events.push(LogEvent {
                    wall,
                    born,
                    icon: if up { "▲" } else { "▼" },
                    color: if up { YELLOW } else { GREEN },
                    text: EventText::Move {
                        name: name.clone(),
                        amount: shared.clone(),
                    },
                });
                self.moves.insert(name, Move { amount: shared });
            }
        }
        let load = load_of(self.source.used(time) / self.source.total());
        if load != self.last_load {
            self.events.push(LogEvent {
                wall,
                born,
                icon: "●",
                color: load_color(load),
                text: EventText::Load {
                    from: self.last_load,
                    to: load,
                },
            });
            self.last_load = load;
        }
    }

    /// Apps by memory in at most `room` rows, the grouped rows last. Apps that don't fit are
    /// folded into "other", so the list fills the screen without scrolling.
    fn rank(&mut self, time: f64, room: i32) -> Vec<AppInfo> {
        let apps = self.source.apps();
        let mut listed: Vec<(f64, AppInfo)> = apps
            .iter()
            .filter(|app| !app.group)
            .map(|app| (self.source.value(&app.name, time), app.clone()))
            .collect();
        listed.sort_by(|left, right| right.0.total_cmp(&left.0));
        let mut listed: Vec<AppInfo> = listed.into_iter().map(|(_, app)| app).collect();
        let mut groups: Vec<AppInfo> = apps.iter().filter(|app| app.group).cloned().collect();
        self.folded.clear();
        let room = room.max(0) as usize;
        if listed.len() + groups.len() > room {
            let other = groups.iter().find(|app| app.name == "other").cloned();
            let keep =
                (room as i64 - groups.len() as i64 - i64::from(other.is_none())).max(1) as usize;
            self.folded = listed.split_off(keep.min(listed.len()));
            let processes: u32 = self.folded.iter().map(|app| app.processes).sum();
            let merged = AppInfo {
                name: "other".into(),
                color: other.as_ref().map_or(OTHER, |app| app.color),
                processes: other.as_ref().map_or(0, |app| app.processes) + processes,
                group: true,
            };
            groups.retain(|app| app.name != "other");
            groups.insert(0, merged);
        }
        listed.extend(groups);
        listed
    }

    // Drawing helpers: every text carries the background it sits on.

    fn put(c: &mut Canvas, x: i32, y: i32, value: &str, fg: Color, bg: Color) -> i32 {
        c.text(
            x,
            y,
            value,
            Style {
                fg,
                bg,
                bold: false,
            },
            None,
        )
    }

    fn put_bold(c: &mut Canvas, x: i32, y: i32, value: &str, fg: Color) -> i32 {
        c.text(
            x,
            y,
            value,
            Style {
                fg,
                bg: BG,
                bold: true,
            },
            None,
        )
    }

    fn put_right(c: &mut Canvas, end: i32, y: i32, value: &str, fg: Color, bg: Color) -> i32 {
        Self::put(c, end - width_of(value), y, value, fg, bg)
    }

    fn rule(c: &mut Canvas, x: i32, y: i32, columns: i32) {
        if columns > 0 {
            Self::put(c, x, y, &"─".repeat(columns as usize), RULE, BG);
        }
    }

    // Sections

    fn draw_header(&self, c: &mut Canvas, area: Rect, time: f64, now: f64) {
        let mut x = Self::put_bold(c, area.x, area.y, "MEMORY", FG);
        let title = format!("/  {} · {} GB", self.source.machine(), self.total_label());
        x = Self::put(c, x + 2, area.y, &title, MUTED, BG);
        if self.source.live() {
            x = Self::put(c, x + 3, area.y, "live", GREEN, BG);
        }
        let load = load_of(self.source.used(time) / self.source.total());
        let color = load_color(load);
        let label = load.as_str().to_uppercase();
        let pulse = if load == Load::Nominal {
            1.0
        } else {
            0.55 + 0.45 * (now / 260.0).sin()
        };
        let end = area.x + area.columns;
        if let Some(newer) = &self.newer {
            // Between the title and the load: the whole banner, just the version, or nothing.
            let room = end - width_of(&label) - 4 - (x + 3);
            let version = format!("new version {newer}");
            let hint = " · run ram update";
            if width_of(&version) <= room {
                let at = Self::put(c, x + 3, area.y, &version, YELLOW, BG);
                if width_of(&version) + width_of(hint) <= room {
                    let at = Self::put(c, at, area.y, " · run ", MUTED, BG);
                    Self::put(c, at, area.y, "ram update", FG, BG);
                }
            }
        }
        Self::put(c, end - width_of(&label), area.y, &label, color, BG);
        Self::put(
            c,
            end - width_of(&label) - 2,
            area.y,
            "●",
            mix(BG, color, pulse),
            BG,
        );
    }

    fn draw_stats(&self, c: &mut Canvas, area: Rect, shown: f64, time: f64) {
        let cells = split(area, Direction::Columns, &[-1, -1, -1, -1], 3);
        let total = self.source.total();
        let load = load_of(shown / total);
        let top = self.order.iter().find(|app| !app.group);
        let share = top.map_or(0.0, |top| {
            round(self.value_of(&top.name, time) / self.source.used(time) * 100.0)
        });
        let stats: [(&str, Vec<(String, Color)>); 4] = [
            (
                "USED",
                vec![
                    (format!("{shown:.1}"), FG),
                    (format!(" GB of {}", self.total_label()), MUTED),
                ],
            ),
            (
                "FREE",
                vec![
                    (format!("{:.1}", (total - shown).max(0.0)), FG),
                    (" GB".into(), MUTED),
                ],
            ),
            (
                "LOAD",
                vec![
                    (load.as_str().into(), load_color(load)),
                    (format!(" {}%", round(shown / total * 100.0)), MUTED),
                ],
            ),
            (
                "TOP APP",
                vec![
                    (top.map_or(String::new(), |top| top.name.clone()), FG),
                    (format!(" {share}% of used"), MUTED),
                ],
            ),
        ];
        for (index, (label, parts)) in stats.iter().enumerate() {
            let Some(&cell) = cells.get(index) else {
                continue;
            };
            if index > 0 {
                Self::put(c, cell.x - 2, cell.y, "│", RULE, BG);
                Self::put(c, cell.x - 2, cell.y + 1, "│", RULE, BG);
            }
            Self::put(c, cell.x, cell.y, label, MUTED, BG);
            let mut x = cell.x;
            for (value, color) in parts {
                x = c.text(
                    x,
                    cell.y + 1,
                    value,
                    Style {
                        fg: *color,
                        bg: BG,
                        bold: false,
                    },
                    Some(cell),
                );
            }
        }
    }

    /// The machine's memory as one bar of apps, with sub-cell edges, then the free part.
    fn draw_stack(&self, c: &mut Canvas, area: Rect) {
        let parts = split(area, Direction::Rows, &[1, 2, 1], 0);
        let (label, bar, marks) = (parts[0], parts[1], parts[2]);
        Self::put(c, label.x, label.y, "IN USE, BY APP", MUTED, BG);
        let total = format!("{} GB", self.total_label());
        Self::put_right(c, label.x + label.columns, label.y, &total, MUTED, BG);

        // Each segment's end, in columns.
        let mut ends = Vec::with_capacity(self.order.len());
        let mut colors = Vec::with_capacity(self.order.len());
        let mut at = 0.0;
        for app in &self.order {
            let value = self
                .values
                .get(&app.name)
                .map_or(0.0, |spring| spring.value)
                .max(0.0);
            at += value / self.source.total() * bar.columns as f64;
            ends.push(at);
            let warm = self.heat.get(&app.name).map_or(0.0, |item| item.value);
            colors.push(mix(app.color, YELLOW, warm));
        }
        let color_at = |position: f64| {
            ends.iter()
                .position(|&end| position < end)
                .map_or(FREE, |index| colors[index])
        };
        for column in 0..bar.columns {
            let left = color_at(column as f64);
            let right = color_at(column as f64 + 0.999);
            let mut glyph = " ";
            if left != right {
                // The first edge inside this cell, in eighths.
                let edge = ends
                    .iter()
                    .find(|&&end| end > column as f64 && end < column as f64 + 1.0)
                    .map_or(1.0, |&end| end - column as f64);
                glyph = EIGHTHS
                    .get(round(edge * 8.0) as usize)
                    .copied()
                    .unwrap_or(" ");
            }
            for row in 0..bar.rows {
                if glyph == " " || glyph.is_empty() {
                    let dotted = left == FREE && row == bar.rows - 1 && column % 2 == 0;
                    Self::put(
                        c,
                        bar.x + column,
                        bar.y + row,
                        if dotted { "." } else { " " },
                        DIM,
                        left,
                    );
                } else {
                    Self::put(c, bar.x + column, bar.y + row, glyph, left, right);
                }
            }
        }

        let mut mark = |fraction: f64, name: &str, color: Color| {
            let x = bar.x + round(fraction * bar.columns as f64) as i32 - 1;
            Self::put(c, x - width_of(name) - 1, marks.y, name, MUTED, BG);
            Self::put(c, x, marks.y, "▲", color, BG);
        };
        mark(HIGH, "high", YELLOW);
        mark(CRIT, "crit", RED);
    }

    #[allow(clippy::too_many_arguments)]
    fn sparkline(
        &self,
        c: &mut Canvas,
        x: i32,
        y: i32,
        columns: i32,
        name: &str,
        time: f64,
        color: Color,
        bg: Color,
    ) {
        let step = SPARK_SPAN / columns as f64;
        let base = (time / step).floor() * step;
        let samples: Vec<f64> = (0..columns)
            .map(|column| self.value_of(name, base - (columns - 1 - column) as f64 * step))
            .collect();
        let low = samples.iter().copied().fold(f64::INFINITY, f64::min);
        let high = samples.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let range = (high - low).max(0.004);
        let line: String = samples
            .iter()
            .map(|value| {
                let level = ((value - low) / range * SPARK.len() as f64).floor() as usize;
                SPARK[level.min(SPARK.len() - 1)]
            })
            .collect();
        Self::put(c, x, y, &line, color, bg);
    }

    fn draw_apps(&mut self, c: &mut Canvas, rect: Rect, time: f64, shown: f64, now: f64) {
        let border = Style {
            fg: BORDER,
            bg: BG,
            bold: false,
        };
        let title = Style {
            fg: MUTED,
            bg: BG,
            bold: false,
        };
        let inner = c.boxed(rect, border, "APPS BY MEMORY", title);
        let area = inner.inset(1, 1);
        if area.rows < 4 || area.columns < 30 {
            return;
        }
        let end = area.x + area.columns;
        let name_x = area.x + 3;
        let delta_x = end - 6;
        let spark_columns = if area.columns >= 64 {
            (round(area.columns as f64 * 0.15) as i32).min(14)
        } else {
            0
        };
        let spark_x = delta_x - 3 - spark_columns;
        let cpu_end = if spark_columns > 0 {
            spark_x - 3
        } else {
            delta_x - 3
        };
        // The CPU column shows when the source reads CPU and the bars keep room beside it.
        let has_cpu = self
            .order
            .iter()
            .any(|app| self.cpu_of(&app.name, time).is_some());
        let base_name_columns = 15;
        let cpu_columns = 6;
        let show_cpu = has_cpu && cpu_end - cpu_columns - 16 - name_x >= base_name_columns + 1 + 6;
        let share_end = if show_cpu {
            cpu_end - cpu_columns
        } else {
            cpu_end
        };
        let used_end = share_end - 6;
        let bar_end = used_end - 10;

        Self::put(c, name_x, area.y, "APP", MUTED, BG);
        Self::put_right(c, used_end, area.y, "USED", MUTED, BG);
        Self::put_right(c, share_end, area.y, "SHARE", MUTED, BG);
        if show_cpu {
            Self::put_right(c, cpu_end, area.y, "CPU", MUTED, BG);
        }
        if spark_columns > 0 {
            Self::put(
                c,
                spark_x,
                area.y,
                &format!("LAST {SPARK_SPAN} S"),
                MUTED,
                BG,
            );
        }
        Self::put(c, delta_x, area.y, "Δ", MUTED, BG);
        Self::rule(c, area.x, area.y + 1, area.columns);

        let count = self.order.len() as i32;
        let (footer, room) = list_layout(area.rows);
        let list_y = area.y + 2;
        let list_rows = count.min(room).max(1);
        let list = Rect::new(area.x, list_y, area.columns, list_rows);

        let mut scale: f64 = 1.0;
        let mut longest_name = base_name_columns;
        for app in &self.order {
            // Bars scale to the largest app. "other" and "system" can hold more than any one app,
            // and would squash every bar; their bars stop at full width instead.
            if !app.group {
                scale = scale.max(
                    self.values
                        .get(&app.name)
                        .map_or(0.0, |spring| spring.value),
                );
            }
            longest_name = longest_name.max(width_of(&app.name));
        }
        scale *= 1.08;
        let name_and_bar_columns = bar_end - name_x;
        let name_limit = base_name_columns.max(name_and_bar_columns * 2 / 3);
        let name_columns = longest_name.min(name_limit).min(name_and_bar_columns);
        let bar_x = name_x + name_columns + 1;
        let bar_columns = bar_end - bar_x;
        let selected_y = round(self.selection_row.update(now)) as i32;
        if selected_y >= 0 && selected_y < list_rows {
            c.paint(
                Rect::new(area.x, list_y + selected_y, area.columns, 1),
                SELECTED,
            );
            Self::put(c, area.x, list_y + selected_y, "▎", YELLOW, SELECTED);
        }

        let order = self.order.clone();
        for (position, app) in order.iter().enumerate() {
            let row = self
                .rows
                .get_mut(&app.name)
                .map_or(position as f64, |spring| spring.update(now));
            let row = round(row) as i32;
            if row < 0 || row >= list_rows {
                continue;
            }
            let y = list_y + row;
            let bg = if row == selected_y { SELECTED } else { BG };
            let value = self
                .values
                .get(&app.name)
                .map_or(0.0, |spring| spring.value)
                .max(0.0);
            let delta = self.delta_of(&app.name, time);
            let warm = self.heat.get(&app.name).map_or(0.0, |item| item.value);

            Self::put(c, area.x + 1, y, "■", app.color, bg);
            let name_style = Style {
                fg: if app.group { MUTED } else { FG },
                bg,
                bold: app.name == self.selected,
            };
            c.text(
                name_x,
                y,
                &truncate(&app.name, name_columns),
                name_style,
                Some(list),
            );

            if bar_columns > 2 {
                let filled = (value / scale * bar_columns as f64).clamp(0.0, bar_columns as f64);
                let whole = filled.floor();
                let half = if filled - whole >= 0.5 { "╴" } else { "" };
                Self::put(c, bar_x, y, &"─".repeat(bar_columns as usize), RULE, bg);
                let color = if app.group {
                    DIM
                } else {
                    mix(app.color, YELLOW, warm)
                };
                let bar = format!("{}{half}", "─".repeat(whole as usize));
                Self::put(c, bar_x, y, &bar, color, bg);
            }
            let used_color = if warm > 0.5 {
                mix(FG, YELLOW, warm)
            } else {
                FG
            };
            Self::put_right(c, used_end, y, &format!("{} GB", gb(value)), used_color, bg);
            let share = round(value / shown.max(0.01) * 100.0);
            Self::put_right(c, share_end, y, &format!("{share}%"), MUTED, bg);
            match self.cpu_of(&app.name, time).filter(|_| show_cpu) {
                Some(cpu) => {
                    // Past a full core it reads like a warning; a busy app reads brighter.
                    let color = if app.group {
                        MUTED
                    } else if cpu >= 100.0 {
                        YELLOW
                    } else if cpu >= 25.0 {
                        FG
                    } else {
                        MUTED
                    };
                    Self::put_right(c, cpu_end, y, &format!("{}%", round(cpu)), color, bg);
                }
                None if show_cpu => {
                    Self::put_right(c, cpu_end - 1, y, "·", DIM, bg);
                }
                None => {}
            }
            if app.group {
                continue;
            }
            if spark_columns > 0 {
                let color = if warm > 0.1 {
                    mix(DIM, YELLOW, warm)
                } else {
                    DIM
                };
                self.sparkline(c, spark_x, y, spark_columns, &app.name, time, color, bg);
            }
            if delta.abs() >= 0.1 {
                let arrow = if delta > 0.0 { "▲" } else { "▼" };
                let color = if delta > 0.0 { YELLOW } else { GREEN };
                Self::put(
                    c,
                    delta_x,
                    y,
                    &format!("{arrow} {}", signed(delta, 1)),
                    color,
                    bg,
                );
            } else {
                Self::put(c, delta_x + 1, y, "·", DIM, bg);
            }
        }

        let Some(app) = order.iter().find(|app| app.name == self.selected) else {
            return;
        };
        if footer == 0 {
            return;
        }
        let fy = list_y + list_rows;
        Self::rule(c, area.x, fy, area.columns);
        let value = self.value_of(&app.name, time);
        let share = round(value / self.source.used(time) * 100.0);
        let x = Self::put(c, area.x, fy + 1, "INSPECT", MUTED, BG);
        let name_end = Self::put(c, x + 3, fy + 1, &app.name, FG, BG);
        let summary = if app.processes > 0 {
            let noun = if app.processes == 1 {
                "process"
            } else {
                "processes"
            };
            format!(
                "{} {noun} · {} GB · {share}% of used",
                app.processes,
                gb(value)
            )
        } else if cfg!(target_os = "macos") && self.source.live() && app.name == "system" {
            format!("{} GB · {share}% of used · wired memory", gb(value))
        } else {
            format!(
                "{} GB · {share}% of used · not held by any one process",
                gb(value)
            )
        };
        c.text(
            name_end + 3,
            fy + 1,
            &summary,
            Style {
                fg: MUTED,
                bg: BG,
                bold: false,
            },
            Some(area),
        );
        if footer < 5 {
            return;
        }
        if app.processes > 0 {
            let largest = self.largest_of(&app.name, time);
            let concentrated = largest / value > 0.45 && app.processes > 1;
            Self::put(c, area.x, fy + 3, "LARGEST", MUTED, BG);
            let text = if app.processes > 1 {
                format!("one process holds {} GB", gb(largest))
            } else {
                format!("a single process · {} GB", gb(largest))
            };
            Self::put(
                c,
                area.x + 10,
                fy + 3,
                &text,
                if concentrated { YELLOW } else { FG },
                BG,
            );
        }
        Self::put(c, area.x, fy + 4, "TREND", MUTED, BG);
        match self.source.trend(&app.name, time) {
            Some(trend) if trend.amount.abs() >= 0.05 => {
                let up = trend.amount > 0.0;
                let text = format!(
                    "{} · {} GB in {:.1} s",
                    if up { "growing" } else { "shrinking" },
                    signed(trend.amount, 1),
                    trend.seconds
                );
                Self::put(
                    c,
                    area.x + 10,
                    fy + 4,
                    &text,
                    if up { YELLOW } else { GREEN },
                    BG,
                );
            }
            _ => {
                let delta = signed(self.delta_of(&app.name, time), 2);
                let text = format!("steady · {delta} GB in {SPARK_SPAN} s");
                Self::put(c, area.x + 10, fy + 4, &text, MUTED, BG);
            }
        }
    }

    fn draw_processes(&mut self, c: &mut Canvas, rect: Rect, time: f64) {
        let Some(app_name) = self.drill.as_ref().map(|d| d.app.clone()) else {
            return;
        };
        let processes = self.source.processes(&app_name, time);
        let drill = self.drill.as_mut().unwrap();
        drill.processes = processes;

        let border = Style {
            fg: BORDER,
            bg: BG,
            bold: false,
        };
        let title_style = Style {
            fg: MUTED,
            bg: BG,
            bold: false,
        };
        let count = drill.processes.len();
        let noun = if count == 1 { "PROCESS" } else { "PROCESSES" };
        let title = format!("{} · {count} {noun}", drill.app.to_uppercase());
        let inner = c.boxed(rect, border, &title, title_style);
        let area = inner.inset(1, 1);
        if area.rows < 4 || area.columns < 30 {
            return;
        }
        let end = area.x + area.columns;
        let pid_end = area.x + 8;
        let name_x = pid_end + 2;
        let has_cpu = drill.processes.iter().any(|p| p.cpu.is_some());
        let cpu_columns = 6;
        let base_name_columns = 15;
        let show_cpu = has_cpu && end - cpu_columns - 16 - name_x >= base_name_columns + 1 + 6;
        let cpu_end = end;
        let share_end = if show_cpu { cpu_end - cpu_columns } else { end };
        let used_end = share_end - 6;
        let bar_end = used_end - 10;

        Self::put_right(c, pid_end, area.y, "PID", MUTED, BG);
        Self::put(c, name_x, area.y, "PROCESS", MUTED, BG);
        Self::put_right(c, used_end, area.y, "USED", MUTED, BG);
        Self::put_right(c, share_end, area.y, "SHARE", MUTED, BG);
        if show_cpu {
            Self::put_right(c, cpu_end, area.y, "CPU", MUTED, BG);
        }
        Self::rule(c, area.x, area.y + 1, area.columns);

        let (footer, room) = list_layout(area.rows);
        let room_usize = room.max(1) as usize;
        let list_y = area.y + 2;

        if drill.processes.is_empty() {
            Self::put(
                c,
                area.x + 2,
                list_y,
                "no running processes · press esc to go back",
                MUTED,
                BG,
            );
            return;
        }

        // Keep selection anchored to a valid PID.
        let selected_idx = drill
            .selected
            .and_then(|pid| drill.processes.iter().position(|p| p.pid == pid))
            .unwrap_or(0);
        drill.selected = Some(drill.processes[selected_idx].pid);

        // Keep the selected row visible in the scroll window.
        if selected_idx < drill.scroll {
            drill.scroll = selected_idx;
        } else if selected_idx >= drill.scroll + room_usize {
            drill.scroll = selected_idx + 1 - room_usize;
        }
        let max_scroll = count.saturating_sub(room_usize);
        if drill.scroll > max_scroll {
            drill.scroll = max_scroll;
        }

        let visible_end = (drill.scroll + room_usize).min(count);
        let list_rows = (visible_end - drill.scroll) as i32;
        let list = Rect::new(area.x, list_y, area.columns, list_rows.max(1));

        let app_total: f64 = drill
            .processes
            .iter()
            .map(|p| p.memory)
            .sum::<f64>()
            .max(0.001);
        let scale = (drill.processes[0].memory.max(0.001)) * 1.08;
        let mut longest_name = base_name_columns;
        for proc in &drill.processes[drill.scroll..visible_end] {
            longest_name = longest_name.max(width_of(&proc.label));
        }
        let name_and_bar = (bar_end - name_x).max(1);
        let name_limit = base_name_columns.max(name_and_bar * 2 / 3);
        let name_columns = longest_name.min(name_limit).min(name_and_bar);
        let bar_x = name_x + name_columns + 1;
        let bar_columns = bar_end - bar_x;

        for (offset, proc) in drill.processes[drill.scroll..visible_end]
            .iter()
            .enumerate()
        {
            let y = list_y + offset as i32;
            let is_selected = drill.scroll + offset == selected_idx;
            let bg = if is_selected { SELECTED } else { BG };
            if is_selected {
                c.paint(Rect::new(area.x, y, area.columns, 1), SELECTED);
                Self::put(c, area.x, y, "▎", YELLOW, SELECTED);
            }
            Self::put_right(c, pid_end, y, &proc.pid.to_string(), MUTED, bg);
            let label_style = Style {
                fg: FG,
                bg,
                bold: is_selected,
            };
            c.text(
                name_x,
                y,
                &truncate(&proc.label, name_columns),
                label_style,
                Some(list),
            );
            if bar_columns > 2 {
                let filled =
                    (proc.memory / scale * bar_columns as f64).clamp(0.0, bar_columns as f64);
                let whole = filled.floor();
                let half = if filled - whole >= 0.5 { "╴" } else { "" };
                Self::put(c, bar_x, y, &"─".repeat(bar_columns as usize), RULE, bg);
                let bar = format!("{}{half}", "─".repeat(whole as usize));
                Self::put(c, bar_x, y, &bar, drill.color, bg);
            }
            Self::put_right(c, used_end, y, &mem_label(proc.memory), FG, bg);
            let share = round(proc.memory / app_total * 100.0);
            Self::put_right(c, share_end, y, &format!("{share}%"), MUTED, bg);
            match proc.cpu.filter(|_| show_cpu) {
                Some(cpu) => {
                    let color = if cpu >= 100.0 {
                        YELLOW
                    } else if cpu >= 25.0 {
                        FG
                    } else {
                        MUTED
                    };
                    Self::put_right(c, cpu_end, y, &format!("{}%", round(cpu)), color, bg);
                }
                None if show_cpu => {
                    Self::put_right(c, cpu_end - 1, y, "·", DIM, bg);
                }
                None => {}
            }
        }

        if footer == 0 {
            return;
        }
        let fy = list_y + room.min(count as i32);
        Self::rule(c, area.x, fy, area.columns);
        if count > room_usize {
            let range = format!(" {}-{} of {count} ", drill.scroll + 1, visible_end);
            Self::put_right(c, end, fy, &range, MUTED, BG);
        }
        let proc = &drill.processes[selected_idx];
        let share = round(proc.memory / app_total * 100.0);
        let x = Self::put(c, area.x, fy + 1, "INSPECT", MUTED, BG);
        let pid_text = format!("pid {}", proc.pid);
        let pid_x_end = Self::put(c, x + 3, fy + 1, &pid_text, FG, BG);
        let show_tabs = footer >= 5 && !proc.tabs.is_empty();
        let label = if show_tabs {
            "Tab (Renderer)"
        } else {
            &proc.label
        };
        let summary = format!(
            "{label} · {} · {share}% of {}",
            mem_label(proc.memory),
            drill.app
        );
        c.text(
            pid_x_end + 3,
            fy + 1,
            &summary,
            Style {
                fg: MUTED,
                bg: BG,
                bold: false,
            },
            Some(area),
        );
        if footer < 5 {
            return;
        }
        let cmd_room = (area.columns - 10).max(1);
        if show_tabs {
            let heading = if proc.tabs.len() == 1 { "TAB" } else { "TABS" };
            Self::put(c, area.x, fy + 2, heading, MUTED, BG);
            Self::put(
                c,
                area.x + 10,
                fy + 2,
                &truncate(&proc.tabs.join(" · "), cmd_room),
                FG,
                BG,
            );
        }
        Self::put(c, area.x, fy + 3, "CMD", MUTED, BG);
        c.text(
            area.x + 10,
            fy + 3,
            &truncate(&proc.detail, cmd_room),
            Style {
                fg: FG,
                bg: BG,
                bold: false,
            },
            Some(area),
        );
        Self::put(c, area.x, fy + 4, "BACK", MUTED, BG);
        let hint = if self.source.live() {
            "esc returns to apps · x kills this process"
        } else {
            "esc returns to apps"
        };
        Self::put(c, area.x + 10, fy + 4, hint, MUTED, BG);
    }

    fn draw_chart(&mut self, c: &mut Canvas, plot: Rect, time: f64, now: f64) {
        if plot.rows <= 0 || plot.columns <= 0 {
            return;
        }
        c.paint(plot, PLOT);
        let total = self.source.total();
        let low = total * FLOOR;
        let units = plot.rows * 2;
        let level_of = |value: f64| (value - low) / (total - low) * units as f64;
        let step = CHART_SPAN / plot.columns as f64;
        let base = (time / step).floor() * step;
        let shown = round(self.reveal.update(now) * plot.columns as f64) as i32;
        let threshold = (level_of(HIGH * total) / 2.0).floor() as i32;

        #[derive(PartialEq)]
        enum State {
            Fill,
            Line,
            Empty,
        }
        for column in 0..plot.columns {
            let x = plot.x + column;
            let age = plot.columns - 1 - column;
            let value = self.source.used(base - age as f64 * step);
            let color = if value >= HIGH * total { YELLOW } else { GREEN };
            let top = if age < shown {
                (level_of(value).floor() as i32).clamp(1, units)
            } else {
                0
            };
            let state = |unit: i32| {
                if unit < top - 1 {
                    State::Fill
                } else if unit == top - 1 {
                    State::Line
                } else {
                    State::Empty
                }
            };
            for up in 0..plot.rows {
                let y = plot.y + plot.rows - 1 - up;
                let below = state(2 * up);
                let above = state(2 * up + 1);
                if above == State::Fill {
                    Self::put(c, x, y, " ", FG, FILL);
                } else if above == State::Line {
                    Self::put(c, x, y, "▀", color, FILL);
                } else if below == State::Line {
                    Self::put(c, x, y, "▄", color, PLOT);
                } else if below == State::Fill {
                    Self::put(c, x, y, "▄", FILL, PLOT);
                } else if up == threshold {
                    Self::put(c, x, y, if column % 2 == 0 { "╌" } else { " " }, DIM, PLOT);
                }
            }
        }
    }

    fn draw_total(&mut self, c: &mut Canvas, rect: Rect, time: f64, now: f64) {
        let border = Style {
            fg: BORDER,
            bg: BG,
            bold: false,
        };
        let title = Style {
            fg: MUTED,
            bg: BG,
            bold: false,
        };
        let inner = c.boxed(
            rect,
            border,
            &format!("TOTAL MEMORY · LAST {CHART_SPAN} S"),
            title,
        );
        let area = inner.inset(1, 1);
        if area.rows < 7 || area.columns < 16 {
            return;
        }
        let event_rows = ((area.rows as f64 * 0.3).floor() as i32).max(3);
        let parts = split(area, Direction::Rows, &[-1, 1, 1, 1, event_rows], 0);
        let (chart_area, axis, divider, log) = (parts[0], parts[1], parts[3], parts[4]);
        let plot = Rect::new(
            chart_area.x + 4,
            chart_area.y,
            chart_area.columns - 4,
            chart_area.rows,
        );
        self.draw_chart(c, plot, time, now);
        for fraction in [1.0, 2.0 / 3.0, 1.0 / 3.0] {
            let offset = ((1.0 - fraction) / (1.0 - FLOOR) * plot.rows as f64).floor() as i32;
            let y = plot.y + offset.min(plot.rows - 1);
            let label = format!("{}", round(self.source.total() * fraction));
            Self::put_right(c, chart_area.x + 2, y, &label, MUTED, BG);
        }
        Self::put(c, plot.x, axis.y, &format!("-{CHART_SPAN} s"), MUTED, BG);
        Self::put_right(c, plot.x + plot.columns, axis.y, "now", MUTED, BG);
        Self::rule(c, area.x, divider.y, area.columns);

        Self::put(c, log.x, log.y, "EVENTS", MUTED, BG);
        let room = (log.rows - 1).max(0) as usize;
        let recent = &self.events[self.events.len().saturating_sub(room)..];
        if recent.is_empty() {
            Self::put(c, log.x, log.y + 1, "all quiet", DIM, BG);
        }
        for (row, event) in recent.iter().enumerate() {
            let y = log.y + 1 + row as i32;
            let age = (now - event.born) / 1000.0;
            let fresh = (1.0 - age / 1.2).max(0.0);
            let x = Self::put(c, log.x, y, &clock(event.wall), MUTED, BG);
            Self::put(c, x + 1, y, event.icon, event.color, BG);
            let line = event.line();
            let typed: String = line
                .chars()
                .take(((age * 70.0).floor() as usize).max(1))
                .collect();
            let style = Style {
                fg: mix(FG, WHITE, fresh),
                bg: BG,
                bold: fresh > 0.3,
            };
            c.text(x + 3, y, &typed, style, Some(log));
        }
    }

    fn draw_footer(&self, c: &mut Canvas, area: Rect, time: f64, now: f64) {
        let mut x = area.x;
        if let Some(confirm) = &self.confirm {
            // A kill waiting for `y` takes the whole hint line, in the color of what it does.
            let count = confirm.pids.len();
            let noun = if count == 1 { "process" } else { "processes" };
            let (verb, color) = match confirm.signal {
                Signal::Term => ("kill", YELLOW),
                Signal::Kill => ("force kill", RED),
            };
            x = Self::put_bold(c, x, area.y, &format!("{verb} {}?", confirm.name), color);
            let detail = format!("  {} to {count} {noun}", confirm.signal.name());
            x = Self::put(c, x, area.y, &detail, MUTED, BG);
            if confirm.signal == Signal::Kill {
                x = Self::put(c, x, area.y, " (still running after SIGTERM)", MUTED, BG);
            }
            x = Self::put_bold(c, x + 4, area.y, "y", WHITE);
            Self::put(
                c,
                x + 1,
                area.y,
                "confirm · any other key cancels",
                MUTED,
                BG,
            );
        } else {
            let hints: &[(&str, &str)] = match (self.drill.is_some(), self.source.live()) {
                (true, true) => &[
                    ("↑↓", "select"),
                    ("x", "kill pid"),
                    ("esc", "back"),
                    ("q", "quit"),
                ],
                (true, false) => &[
                    ("↑↓", "select"),
                    ("esc", "back"),
                    ("r", "replay"),
                    ("q", "quit"),
                ],
                (false, true) => &[
                    ("↑↓", "select"),
                    ("↵", "inspect"),
                    ("x", "kill"),
                    ("q", "quit"),
                ],
                (false, false) => &[
                    ("↑↓", "select"),
                    ("↵", "inspect"),
                    ("r", "replay"),
                    ("q", "quit"),
                ],
            };
            for (keys, label) in hints {
                x = Self::put_bold(c, x, area.y, keys, WHITE);
                x = Self::put(c, x + 1, area.y, label, MUTED, BG) + 4;
            }
            if let Some(notice) = self
                .notice
                .as_ref()
                .filter(|notice| now - notice.born < NOTICE)
            {
                Self::put(c, x, area.y, &notice.text, notice.color, BG);
            }
        }
        let wall = clock(self.started_wall + (time * 1000.0) as i64);
        Self::put_right(c, area.x + area.columns, area.y, &wall, MUTED, BG);
    }

    /// Draws the frame at `now`, in milliseconds since the app started.
    pub fn view(&mut self, buffer: &mut Buffer, now: f64) {
        if self.started < 0.0 {
            self.started = now;
            self.started_wall = self
                .pinned_wall
                .unwrap_or_else(|| Local::now().timestamp_millis());
            self.reveal.to(1.0);
        }
        self.last_now = now;
        if self.newer.is_none() {
            self.newer = self
                .updates
                .as_ref()
                .and_then(|newer| newer.try_recv().ok());
        }
        let time = (now - self.started) / 1000.0;
        self.source.tick(time);
        self.track(time, now);

        let mut c = Canvas::new(buffer);
        c.paint(c.rect, BG);
        let page = c.rect.inset(1, 3);
        // Below 34 rows the gaps between sections go first.
        let gap = if page.rows >= 34 { 1 } else { 0 };
        let parts = split(
            page,
            Direction::Rows,
            &[1, 1, gap, 2, gap, 4, gap, -1, gap, 1],
            0,
        );
        let (header, line, stats, stack, panels, footer) =
            (parts[0], parts[1], parts[3], parts[5], parts[7], parts[9]);
        // The apps panel's border and padding take two rows above the list and two below.
        self.order = self.rank(time, list_layout(panels.rows - 4).1);
        if !self.order.iter().any(|app| app.name == self.selected) {
            self.selected = self
                .order
                .first()
                .map_or(String::new(), |app| app.name.clone());
        }
        let order = self.order.clone();
        for (position, app) in order.iter().enumerate() {
            let position_f = position as f64;
            // A row that's new starts where it belongs; one that changes rank slides there.
            self.rows
                .entry(app.name.clone())
                .or_insert_with(|| Spring::new(position_f, 260.0, 26.0))
                .to(position_f);
            if app.name == self.selected {
                if time == 0.0 {
                    self.selection_row.set(position_f);
                } else {
                    self.selection_row.to(position_f);
                }
            }
            // The bars come in one after another when the replay starts.
            let target = if time * 1000.0 > position_f * 55.0 {
                self.value_of(&app.name, time)
            } else {
                0.0
            };
            let value = self
                .values
                .entry(app.name.clone())
                .or_insert_with(|| Spring::new(0.0, 150.0, 17.0));
            value.to(target);
            value.update(now);
            let hot = !app.group && self.delta_of(&app.name, time) > HOT;
            let warm = self
                .heat
                .entry(app.name.clone())
                .or_insert_with(|| Transition::new(0.0, 500.0, ease_out));
            warm.to(if hot { 1.0 } else { 0.0 });
            warm.update(now);
        }
        self.used.to(self.source.used(time));
        let shown = self.used.update(now).max(0.0);

        self.draw_header(&mut c, header, time, now);
        Self::rule(&mut c, line.x, line.y, line.columns);
        self.draw_stats(&mut c, stats, shown, time);
        self.draw_stack(&mut c, stack);
        if panels.columns >= 110 {
            let halves = split(panels, Direction::Columns, &[-16, -9], 3);
            if self.drill.is_some() {
                self.draw_processes(&mut c, halves[0], time);
            } else {
                self.draw_apps(&mut c, halves[0], time, shown, now);
            }
            self.draw_total(&mut c, halves[1], time, now);
        } else if self.drill.is_some() {
            self.draw_processes(&mut c, panels, time);
        } else {
            self.draw_apps(&mut c, panels, time, shown, now);
        }
        self.draw_footer(&mut c, footer, time, now);
    }

    pub fn key(&mut self, key: Key) -> Action {
        if let Some(confirm) = self.confirm.take() {
            if key == Key::Char('y') {
                self.kill(confirm);
            } else {
                self.say("kill cancelled", MUTED);
            }
            return Action::Redraw;
        }
        if self.drill.is_some() {
            return self.drill_key(key);
        }
        match key {
            Key::Char('q') | Key::Escape => return Action::Quit,
            Key::Enter | Key::Right => {
                self.enter_drill();
                return Action::Redraw;
            }
            Key::Char('x') => {
                self.ask_kill();
                return Action::Redraw;
            }
            Key::Char('r') if !self.source.live() => {
                self.replay();
                return Action::Redraw;
            }
            _ => {}
        }
        let step: i64 = match key {
            Key::Up | Key::Char('k') => -1,
            Key::Down | Key::Char('j') => 1,
            _ => 0,
        };
        if step == 0 || self.order.is_empty() {
            return Action::None;
        }
        let count = self.order.len() as i64;
        let at = self
            .order
            .iter()
            .position(|app| app.name == self.selected)
            .map_or(-1, |at| at as i64);
        self.selected = self.order[(at + step + count).rem_euclid(count) as usize]
            .name
            .clone();
        Action::Redraw
    }

    fn drill_key(&mut self, key: Key) -> Action {
        match key {
            Key::Char('q') => return Action::Quit,
            Key::Escape | Key::Backspace | Key::Left => {
                self.drill = None;
                self.source.inspect(None);
                return Action::Redraw;
            }
            Key::Char('x') => {
                self.ask_kill_process();
                return Action::Redraw;
            }
            Key::Char('r') if !self.source.live() => {
                self.replay();
                return Action::Redraw;
            }
            _ => {}
        }
        let step: i64 = match key {
            Key::Up | Key::Char('k') => -1,
            Key::Down | Key::Char('j') => 1,
            _ => 0,
        };
        if step == 0 {
            return Action::None;
        }
        let Some(drill) = self.drill.as_mut() else {
            return Action::None;
        };
        if drill.processes.is_empty() {
            return Action::None;
        }
        let count = drill.processes.len() as i64;
        let at = drill
            .selected
            .and_then(|pid| drill.processes.iter().position(|p| p.pid == pid))
            .map_or(0, |at| at as i64);
        let next = (at + step + count).rem_euclid(count) as usize;
        drill.selected = Some(drill.processes[next].pid);
        Action::Redraw
    }

    fn enter_drill(&mut self) {
        let Some(app) = self
            .order
            .iter()
            .find(|app| app.name == self.selected)
            .cloned()
        else {
            return;
        };
        if app.group {
            self.say(
                format!(
                    "{} is a group: pick one app to inspect its processes",
                    app.name
                ),
                MUTED,
            );
            return;
        }
        self.source.inspect(Some(&app.name));
        self.drill = Some(Drill {
            app: app.name,
            color: app.color,
            selected: None,
            scroll: 0,
            processes: Vec::new(),
        });
    }

    fn say(&mut self, text: impl Into<String>, color: Color) {
        self.notice = Some(Notice {
            text: text.into(),
            color,
            born: self.last_now,
        });
    }

    /// Asks to signal the selected app's processes: SIGTERM, or SIGKILL if it outlived one.
    fn ask_kill(&mut self) {
        let Some(app) = self
            .order
            .iter()
            .find(|app| app.name == self.selected)
            .cloned()
        else {
            return;
        };
        if !self.source.live() {
            self.say("kill works on this machine's apps, not in --demo", MUTED);
            return;
        }
        if app.group {
            self.say(
                format!("{} is many apps together: pick one app to kill", app.name),
                MUTED,
            );
            return;
        }
        // Never ram itself, init or the kernel.
        let me = std::process::id();
        let pids: Vec<u32> = self
            .source
            .pids(&app.name)
            .iter()
            .copied()
            .filter(|&pid| pid > 1 && pid != me)
            .collect();
        if pids.is_empty() {
            self.say(format!("no processes of {} to kill", app.name), MUTED);
            return;
        }
        let signal = if self.terminated.contains(&app.name) {
            Signal::Kill
        } else {
            Signal::Term
        };
        self.confirm = Some(Confirm {
            name: app.name,
            pids,
            signal,
            pid_only: None,
        });
    }

    /// Asks to signal the single process selected in the drill-down view.
    fn ask_kill_process(&mut self) {
        if !self.source.live() {
            self.say("kill works on this machine's apps, not in --demo", MUTED);
            return;
        }
        let Some(drill) = self.drill.as_ref() else {
            return;
        };
        let Some(pid) = drill.selected else {
            return;
        };
        let me = std::process::id();
        if pid <= 1 || pid == me {
            self.say(format!("won't kill pid {pid}"), MUTED);
            return;
        }
        let label = drill
            .processes
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| format!("pid {pid} ({})", p.label))
            .unwrap_or_else(|| format!("pid {pid}"));
        let signal = if self.terminated_pids.contains(&pid) {
            Signal::Kill
        } else {
            Signal::Term
        };
        self.confirm = Some(Confirm {
            name: label,
            pids: vec![pid],
            signal,
            pid_only: Some(pid),
        });
    }

    fn kill(&mut self, confirm: Confirm) {
        let (mut sent, mut denied, mut failed) = (0, 0, 0);
        for &pid in &confirm.pids {
            match (self.send)(pid, confirm.signal) {
                Ok(()) => sent += 1,
                // It exited since the last sample: nothing left to do.
                Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {}
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => denied += 1,
                Err(_) => failed += 1,
            }
        }
        let name = confirm.name;
        let signal = confirm.signal;
        if sent > 0 {
            if let Some(pid) = confirm.pid_only {
                match signal {
                    Signal::Term => self.terminated_pids.insert(pid),
                    Signal::Kill => self.terminated_pids.remove(&pid),
                };
            } else {
                match signal {
                    Signal::Term => self.terminated.insert(name.clone()),
                    Signal::Kill => self.terminated.remove(&name),
                };
            }
            let started = self.started.max(0.0);
            self.events.push(LogEvent {
                wall: self.started_wall + (self.last_now - started) as i64,
                born: self.last_now,
                icon: "✕",
                color: RED,
                text: EventText::Kill {
                    name: name.clone(),
                    signal,
                    count: sent,
                },
            });
        }
        let noun = |count: usize| if count == 1 { "process" } else { "processes" };
        let mut text = if sent > 0 {
            format!("sent {} to {sent} {} of {name}", signal.name(), noun(sent))
        } else if denied + failed > 0 {
            format!("couldn't signal {name}")
        } else {
            format!("{name} had already exited")
        };
        if denied > 0 {
            text += &format!(" · {denied} not permitted (another user's)");
        }
        if failed > 0 {
            text += &format!(" · {failed} failed");
        }
        let color = if denied + failed > 0 { RED } else { YELLOW };
        self.say(text, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::screen;
    use crate::sim::Scenario;
    use crate::source::Trend;
    use ratatui::layout::Rect as Area;

    /// A headless dashboard that steps 33 ms a frame, like the app at 30 fps.
    struct TestApp {
        dashboard: Dashboard,
        buffer: Buffer,
        now: f64,
    }

    impl TestApp {
        fn new(source: Box<dyn Source>, columns: u16, rows: u16) -> Self {
            Self::with(Dashboard::new(source), columns, rows)
        }

        fn with(dashboard: Dashboard, columns: u16, rows: u16) -> Self {
            let mut app = Self {
                dashboard,
                buffer: Buffer::empty(Area::new(0, 0, columns, rows)),
                now: 0.0,
            };
            app.draw();
            app
        }

        fn draw(&mut self) {
            self.buffer.reset();
            self.dashboard.view(&mut self.buffer, self.now);
        }

        fn run(&mut self, ms: f64) -> String {
            let mut at = 0.0;
            while at < ms {
                self.now += 33.0;
                self.draw();
                at += 33.0;
            }
            screen(&self.buffer)
        }

        fn press(&mut self, key: Key) {
            self.dashboard.key(key);
            self.draw();
        }

        fn resize(&mut self, columns: u16, rows: u16) {
            self.buffer = Buffer::empty(Area::new(0, 0, columns, rows));
            self.draw();
        }
    }

    fn matches(screen: &str, needle: &str) -> bool {
        screen.lines().any(|line| line.contains(needle))
    }

    #[test]
    fn the_dashboard_shows_the_spike_its_events_and_the_selected_app() {
        let mut app = TestApp::new(Box::new(Scenario::new()), 130, 40);
        let screen = app.run(7300.0);
        for needle in [
            "● HIGH",
            "16.4 GB of 18",
            "high 91%",
            "▲ +2.3",
            "▲ Google Chrome +2.3 GB",
            "● load nominal → high",
            "INSPECT   Google Chrome   24 processes",
            "growing · +2.3 GB in 1.4 s",
        ] {
            assert!(matches(&screen, needle), "missing {needle:?} in\n{screen}");
        }

        app.press(Key::Down);
        let screen = app.run(500.0);
        assert!(
            matches(&screen, "INSPECT   Docker Desktop   9 processes"),
            "{screen}"
        );

        app.press(Key::Char('r'));
        let replayed = app.run(1000.0);
        assert!(matches(&replayed, "all quiet"), "{replayed}");
        assert!(matches(&replayed, "● NOMINAL"), "{replayed}");
    }

    #[test]
    fn a_small_terminal_drops_the_chart_and_folds_the_apps_that_dont_fit_into_other() {
        let mut app = TestApp::new(Box::new(Scenario::new()), 80, 24);
        let screen = app.run(2000.0);
        assert!(matches(&screen, "APPS BY MEMORY"), "{screen}");
        assert!(!matches(&screen, "TOTAL MEMORY"), "{screen}");
        assert!(matches(&screen, "Cursor"), "{screen}");
        assert!(!matches(&screen, "Spotify"), "{screen}");
        // Everything below Cursor, plus the scenario's own "other", is folded into one row.
        let other = screen
            .lines()
            .find(|line| line.contains("■ other"))
            .expect("an other row");
        assert!(other.contains(" 5.3"), "{other}");
        assert!(matches(&screen, "INSPECT   "), "{screen}");
    }

    struct OneApp(Vec<AppInfo>);

    impl Source for OneApp {
        fn live(&self) -> bool {
            false
        }
        fn machine(&self) -> &str {
            "test"
        }
        fn total(&self) -> f64 {
            64.0
        }
        fn apps(&self) -> &[AppInfo] {
            &self.0
        }
        fn value(&self, _: &str, _: f64) -> f64 {
            15.85
        }
        fn used(&self, _: f64) -> f64 {
            31.7
        }
        fn largest(&self, _: &str, _: f64) -> f64 {
            15.85
        }
        fn trend(&self, _: &str, _: f64) -> Option<Trend> {
            None
        }
    }

    #[test]
    fn app_names_borrow_space_from_the_bars_and_fit_beside_the_memory_figures_on_resize() {
        let name = "com.apple.WebKit.WebContent";
        let source = OneApp(vec![AppInfo {
            name: name.into(),
            color: hex(0x5fb98a),
            processes: 1,
            group: false,
        }]);
        let mut app = TestApp::new(Box::new(source), 105, 24);
        let screen = app.run(1000.0);
        let row = screen
            .lines()
            .find(|line| line.contains("■ com.apple"))
            .expect("the app's row");
        assert!(row.contains(&format!("■ {name} ─")), "{row}");
        assert!(row.contains("15.85 GB") && row.contains("50%"), "{row}");

        app.resize(50, 24);
        let screen = screen_of(&app);
        let row = screen
            .lines()
            .find(|line| line.contains("■ com.apple"))
            .expect("the app's row");
        assert!(
            row.contains('…') && row.contains("15.85 GB") && row.contains("50%"),
            "{row}"
        );
    }

    fn screen_of(app: &TestApp) -> String {
        screen(&app.buffer)
    }

    /// Apps holding fixed amounts, in GB, with no history.
    struct Fixed(Vec<(AppInfo, f64)>, Vec<AppInfo>);

    impl Fixed {
        fn new(apps: &[(&str, f64, bool)]) -> Self {
            let rows: Vec<(AppInfo, f64)> = apps
                .iter()
                .map(|&(name, gb, group)| {
                    let info = AppInfo {
                        name: name.into(),
                        color: hex(0x5fb98a),
                        processes: 1,
                        group,
                    };
                    (info, gb)
                })
                .collect();
            let infos = rows.iter().map(|(info, _)| info.clone()).collect();
            Self(rows, infos)
        }
    }

    impl Source for Fixed {
        fn live(&self) -> bool {
            false
        }
        fn machine(&self) -> &str {
            "test"
        }
        fn total(&self) -> f64 {
            32.0
        }
        fn apps(&self) -> &[AppInfo] {
            &self.1
        }
        fn value(&self, name: &str, _: f64) -> f64 {
            self.0
                .iter()
                .find(|(info, _)| info.name == name)
                .map_or(0.0, |(_, gb)| *gb)
        }
        fn used(&self, _: f64) -> f64 {
            self.0.iter().map(|(_, gb)| gb).sum()
        }
        fn largest(&self, name: &str, time: f64) -> f64 {
            self.value(name, time)
        }
        fn trend(&self, _: &str, _: f64) -> Option<Trend> {
            None
        }
    }

    /// How many cells of the bar on `name`'s row are drawn in `color`.
    fn bar_cells(app: &TestApp, name: &str, color: Color) -> usize {
        let area = app.buffer.area;
        let y = (0..area.height)
            .find(|&y| {
                screen(&app.buffer)
                    .lines()
                    .nth(y as usize)
                    .is_some_and(|line| line.contains(&format!("■ {name} ")))
            })
            .expect("the app's row");
        (0..area.width)
            .filter(|&x| {
                let cell = &app.buffer[(x, y)];
                cell.fg == color && matches!(cell.symbol(), "─" | "╴")
            })
            .count()
    }

    #[test]
    fn each_app_shows_its_cpu_when_the_bars_have_room_for_it() {
        let mut app = TestApp::new(Box::new(Scenario::new()), 130, 40);
        let screen = app.run(6500.0);
        let header = screen.lines().find(|line| line.contains("SHARE")).unwrap();
        assert!(header.contains("SHARE   CPU"), "{header}");
        // Chrome works past a full core while it grows; system has no CPU of its own.
        let chrome = screen
            .lines()
            .find(|line| line.contains("■ Google Chrome"))
            .unwrap();
        let cpu = chrome
            .split_whitespace()
            .filter_map(|word| word.strip_suffix('%')?.parse::<u32>().ok())
            .nth(1)
            .expect("Chrome's CPU");
        assert!(cpu >= 100, "{chrome}");
        let system = screen
            .lines()
            .find(|line| line.contains("■ system"))
            .unwrap();
        let apps_panel = system.split('│').nth(1).unwrap_or_default();
        assert!(apps_panel.trim_end().ends_with('·'), "{system}");

        // Too narrow for the bars to keep room: the CPU column goes first.
        app.resize(60, 30);
        let screen = screen_of(&app);
        assert!(!matches(&screen, " CPU"), "{screen}");
        assert!(matches(&screen, "■ Google Chrome"), "{screen}");
    }

    #[test]
    fn a_large_other_does_not_squash_the_app_bars() {
        let source = Fixed::new(&[
            ("Ardia", 2.0, false),
            ("Slack", 1.0, false),
            ("other", 13.0, true),
        ]);
        let mut app = TestApp::new(Box::new(source), 130, 40);
        app.run(3000.0);
        let green = hex(0x5fb98a);
        let ardia = bar_cells(&app, "Ardia", green);
        let slack = bar_cells(&app, "Slack", green);
        let other = bar_cells(&app, "other", DIM);
        // The largest app's bar takes nearly the whole width (the scale keeps 8% headroom), the
        // next app half of it, and "other" stops at full width.
        assert!(ardia * 100 >= other * 90, "ardia {ardia} of {other}");
        assert!(
            slack.abs_diff(ardia / 2) <= 1,
            "slack {slack}, ardia {ardia}"
        );
    }

    /// A live-looking source whose apps run the given processes.
    struct Running(Fixed, HashMap<String, Vec<u32>>);

    impl Source for Running {
        fn live(&self) -> bool {
            true
        }
        fn machine(&self) -> &str {
            "test"
        }
        fn total(&self) -> f64 {
            self.0.total()
        }
        fn apps(&self) -> &[AppInfo] {
            self.0.apps()
        }
        fn value(&self, name: &str, time: f64) -> f64 {
            self.0.value(name, time)
        }
        fn used(&self, time: f64) -> f64 {
            self.0.used(time)
        }
        fn largest(&self, name: &str, time: f64) -> f64 {
            self.0.largest(name, time)
        }
        fn trend(&self, _: &str, _: f64) -> Option<Trend> {
            None
        }
        fn pids(&self, name: &str) -> &[u32] {
            self.1.get(name).map_or(&[], Vec::as_slice)
        }
        fn processes(&self, name: &str, _time: f64) -> Vec<ProcessInfo> {
            self.pids(name)
                .iter()
                .enumerate()
                .map(|(i, &pid)| ProcessInfo {
                    pid,
                    label: format!("{name} helper {}", i + 1),
                    detail: format!("/usr/bin/{name} --worker={}", i + 1),
                    tabs: Vec::new(),
                    memory: 1.0 / (i as f64 + 1.0),
                    cpu: Some(12.0),
                })
                .collect()
        }
    }

    type Sent = Rc<std::cell::RefCell<Vec<(u32, Signal)>>>;

    /// A dashboard over Spotify (pids 40, 41 and ram's own) and Slack (pid 50, another user's).
    fn killable() -> (TestApp, Sent) {
        let apps = Fixed::new(&[
            ("Spotify", 2.0, false),
            ("Slack", 1.0, false),
            ("system", 3.0, true),
        ]);
        let me = std::process::id();
        let pids = HashMap::from([
            ("Spotify".to_string(), vec![40, 41, me]),
            ("Slack".to_string(), vec![50]),
        ]);
        let sent: Sent = Rc::default();
        let log = sent.clone();
        let dashboard = Dashboard::new(Box::new(Running(apps, pids))).with_sender(Box::new(
            move |pid, signal| {
                log.borrow_mut().push((pid, signal));
                if pid == 50 {
                    Err(io::Error::from_raw_os_error(libc::EPERM))
                } else {
                    Ok(())
                }
            },
        ));
        let mut app = TestApp::with(dashboard, 130, 40);
        app.run(500.0);
        (app, sent)
    }

    fn footer(app: &TestApp) -> String {
        screen(&app.buffer)
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn kill_asks_first_and_any_other_key_cancels() {
        let (mut app, sent) = killable();
        assert!(footer(&app).contains("x kill"), "{}", footer(&app));
        app.press(Key::Char('x'));
        assert!(
            footer(&app).contains("kill Spotify?  SIGTERM to 2 processes"),
            "{}",
            footer(&app)
        );
        // Even q only cancels while a kill is waiting.
        assert!(matches!(app.dashboard.key(Key::Char('q')), Action::Redraw));
        app.draw();
        assert!(footer(&app).contains("kill cancelled"), "{}", footer(&app));
        assert!(sent.borrow().is_empty());
    }

    #[test]
    fn kill_sends_sigterm_then_sigkill_and_never_to_ram_itself() {
        let (mut app, sent) = killable();
        app.press(Key::Char('x'));
        app.press(Key::Char('y'));
        assert_eq!(*sent.borrow(), [(40, Signal::Term), (41, Signal::Term)]);
        let screen = app.run(1500.0);
        assert!(
            screen.contains("sent SIGTERM to 2 processes of Spotify"),
            "{screen}"
        );
        assert!(
            screen.contains("✕ Spotify SIGTERM → 2 processes"),
            "{screen}"
        );

        // Still listed: the next kill is SIGKILL.
        app.press(Key::Char('x'));
        assert!(
            footer(&app).contains(
                "force kill Spotify?  SIGKILL to 2 processes (still running after SIGTERM)"
            ),
            "{}",
            footer(&app)
        );
        app.press(Key::Char('y'));
        assert_eq!(sent.borrow()[2..], [(40, Signal::Kill), (41, Signal::Kill)]);
    }

    #[test]
    fn kill_reports_processes_it_may_not_signal() {
        let (mut app, _) = killable();
        app.press(Key::Down);
        app.press(Key::Char('x'));
        app.press(Key::Char('y'));
        let footer = footer(&app);
        assert!(
            footer.contains("couldn't signal Slack · 1 not permitted (another user's)"),
            "{footer}"
        );
    }

    #[test]
    fn kill_refuses_groups_and_the_demo() {
        let (mut app, sent) = killable();
        app.press(Key::Down);
        app.press(Key::Down);
        app.press(Key::Char('x'));
        assert!(
            footer(&app).contains("system is many apps together"),
            "{}",
            footer(&app)
        );

        let mut demo = TestApp::new(Box::new(Scenario::new()), 130, 40);
        demo.run(500.0);
        assert!(!footer(&demo).contains("x kill"));
        demo.press(Key::Char('x'));
        assert!(footer(&demo).contains("not in --demo"), "{}", footer(&demo));
        assert!(sent.borrow().is_empty());
    }

    #[test]
    fn a_newer_release_shows_in_the_header() {
        let mut app = TestApp::new(Box::new(Scenario::new()), 130, 40);
        let (sender, receiver) = std::sync::mpsc::channel();
        app.dashboard.watch_updates(receiver);
        let before = app.run(100.0);
        assert!(!before.contains("new version"), "{before}");
        sender.send("9.9.9".to_string()).unwrap();
        let header = app
            .run(100.0)
            .lines()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        assert!(
            header.contains("new version 9.9.9 · run ram update"),
            "{header}"
        );
        assert!(header.trim_end().ends_with("● NOMINAL"), "{header}");

        // Less room: just the version. Too little: nothing, never half a word.
        app.resize(80, 24);
        let header = screen(&app.buffer)
            .lines()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        assert!(
            header.contains("new version 9.9.9") && !header.contains("ram update"),
            "{header}"
        );
        app.resize(60, 24);
        let header = screen(&app.buffer)
            .lines()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        assert!(
            !header.contains("new") && header.trim_end().ends_with("● NOMINAL"),
            "{header}"
        );
    }

    #[test]
    fn enter_shows_subprocesses_and_esc_returns_to_apps() {
        let mut app = TestApp::new(Box::new(Scenario::new()), 130, 40);
        app.run(6500.0);
        // Google Chrome is the top app during the spike.
        app.press(Key::Enter);
        let screen = screen_of(&app);
        assert!(screen.contains("GOOGLE CHROME · 24 PROCESSES"), "{screen}");
        assert!(screen.contains("Tab (Renderer)"), "{screen}");
        assert!(screen.contains("GPU"), "{screen}");
        assert!(screen.contains("INSPECT"), "{screen}");
        assert!(screen.contains("CMD"), "{screen}");
        assert!(footer(&app).contains("esc back"), "{}", footer(&app));

        // Moving down updates the inspected process.
        app.press(Key::Down);
        let moved = screen_of(&app);
        assert!(moved.contains("--type=gpu-process"), "{moved}");

        // Esc returns to the main apps list instead of quitting.
        assert!(matches!(app.dashboard.key(Key::Escape), Action::Redraw));
        app.draw();
        let back = screen_of(&app);
        assert!(back.contains("APPS BY MEMORY"), "{back}");
        assert!(footer(&app).contains("↵ inspect"), "{}", footer(&app));

        // Right arrow also opens the drill-down, and Left arrow returns.
        app.press(Key::Right);
        assert!(screen_of(&app).contains("GOOGLE CHROME · 24 PROCESSES"));
        app.press(Key::Left);
        assert!(screen_of(&app).contains("APPS BY MEMORY"));
    }

    #[test]
    fn enter_refuses_groups() {
        let (mut app, _) = killable();
        // Move down to `system` (group).
        app.press(Key::Down);
        app.press(Key::Down);
        app.press(Key::Enter);
        assert!(
            footer(&app).contains("system is a group"),
            "{}",
            footer(&app)
        );
        assert!(screen_of(&app).contains("APPS BY MEMORY"));
    }

    #[test]
    fn kill_inside_drill_down_signals_only_the_selected_process() {
        let (mut app, sent) = killable();
        app.press(Key::Enter);
        // Spotify has pids 40, 41, and ram's own; pid 40 is largest/selected first.
        app.press(Key::Char('x'));
        assert!(
            footer(&app).contains("kill pid 40 (Spotify helper 1)?  SIGTERM to 1 process"),
            "{}",
            footer(&app)
        );
        app.press(Key::Char('y'));
        assert_eq!(*sent.borrow(), [(40, Signal::Term)]);

        // Killing the same pid again escalates to SIGKILL.
        app.press(Key::Char('x'));
        assert!(
            footer(&app).contains("force kill pid 40"),
            "{}",
            footer(&app)
        );
        app.press(Key::Char('y'));
        assert_eq!(sent.borrow()[1..], [(40, Signal::Kill)]);
    }

    #[test]
    fn wide_short_terminal_does_not_panic_in_chart() {
        for rows in 10..=26 {
            let mut app = TestApp::new(Box::new(Scenario::new()), 130, rows);
            app.run(1000.0);
            app.press(Key::Enter);
            app.draw();
        }
    }
}
