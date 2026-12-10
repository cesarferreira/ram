// Dumps the --demo scenario frame by frame as JSON lines of cells: what scripts/gif.py draws.
// The clock is pinned so the timestamps in the GIF read like an afternoon.

use crate::dashboard::{Dashboard, Key};
use crate::sim::Scenario;
use anyhow::{Context, Result};
use chrono::{Local, TimeZone};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

const COLUMNS: u16 = 130;
const ROWS: u16 = 40;
const SECONDS: u32 = 28;
const FPS: u32 = 12;
const PRESSES: [(f64, Key); 4] = [
    (11.0, Key::Down),
    (11.6, Key::Down),
    (13.0, Key::Up),
    (13.6, Key::Up),
];

fn color(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "default".into(),
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn line_of(buffer: &Buffer) -> String {
    let rows: Vec<String> = (0..ROWS)
        .map(|y| {
            let cells: Vec<String> = (0..COLUMNS)
                .map(|x| {
                    let cell = &buffer[(x, y)];
                    format!(
                        "[{},{},{},{}]",
                        quoted(cell.symbol()),
                        quoted(&color(cell.fg)),
                        quoted(&color(cell.bg)),
                        cell.modifier.contains(Modifier::BOLD)
                    )
                })
                .collect();
            format!("[{}]", cells.join(","))
        })
        .collect();
    format!("[{}]", rows.join(","))
}

pub fn frames(path: &Path) -> Result<()> {
    let pinned = Local
        .with_ymd_and_hms(2026, 12, 9, 13, 35, 21)
        .single()
        .context("couldn't pin the clock")?;
    let mut dashboard = Dashboard::new(Box::new(Scenario::new()));
    dashboard.pin_clock(pinned.timestamp_millis());
    let mut buffer = Buffer::empty(Rect::new(0, 0, COLUMNS, ROWS));
    let file = File::create(path).with_context(|| format!("couldn't write {}", path.display()))?;
    let mut out = BufWriter::new(file);
    let mut presses = PRESSES.iter().peekable();
    let step = 1000.0 / FPS as f64;
    let mut now = 0.0;
    dashboard.view(&mut buffer, now);
    for index in 0..SECONDS * FPS {
        let target = index as f64 * step;
        while now < target {
            now += (target - now).min(33.0);
            while let Some((_, key)) = presses.next_if(|(at, _)| at * 1000.0 <= now) {
                dashboard.key(*key);
            }
            buffer.reset();
            dashboard.view(&mut buffer, now);
        }
        writeln!(out, "{}", line_of(&buffer))?;
    }
    out.flush()?;
    Ok(())
}
