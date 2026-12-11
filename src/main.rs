mod canvas;
mod dashboard;
mod live;
mod motion;
mod record;
mod sim;
mod source;
mod update;

use anyhow::Result;
use clap::{Parser, Subcommand};
use dashboard::{Action, Dashboard, Key};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const FPS: u64 = 30;

#[derive(Parser, Debug)]
#[command(
    name = "ram",
    version,
    about = "See which app is eating your memory, as it happens",
    long_about = "See which app is eating your memory, as it happens.\n\n\
                  Shows this machine's memory, sampled every second.",
    after_help = "Keys: ↑/↓ or k/j select, Enter inspects an app's processes, Esc goes back or quits,\n      x kills the selected app or process (asks first; SIGTERM, then SIGKILL),\n      r replays the demo, q quits.\n\n\
      The other row groups apps that don't fit in the panel. On macOS, system shows wired memory.\n\n\
      Ardia tab titles appear in the inspector when the ardia CLI is on PATH."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Replay a scripted scenario on an 18 GB machine instead
    #[arg(long)]
    demo: bool,

    /// Write the demo's frames as JSON lines for scripts/gif.py, then exit
    #[arg(long, value_name = "FILE", hide = true)]
    record: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Upgrade ram to the latest release, the same way it was installed
    Update,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Update) = cli.command {
        return update::run();
    }
    if let Some(path) = cli.record {
        return record::frames(&path);
    }
    let source: Box<dyn source::Source> = if cli.demo {
        Box::new(sim::Scenario::new())
    } else {
        match live::Live::new() {
            Ok(live) => Box::new(live),
            Err(error) => {
                eprintln!("ram: {error:#}");
                std::process::exit(1);
            }
        }
    };
    let mut dashboard = Dashboard::new(source);
    if let Some(newer) = update::spawn_check() {
        dashboard.watch_updates(newer);
    }
    run(dashboard)
}

fn run(mut dashboard: Dashboard) -> Result<()> {
    let mut terminal = ratatui::init();
    let started = Instant::now();
    let frame = Duration::from_millis(1000 / FPS);
    let result = (|| -> Result<()> {
        loop {
            let drawn = Instant::now();
            let now = started.elapsed().as_secs_f64() * 1000.0;
            terminal.draw(|f| dashboard.view(f.buffer_mut(), now))?;
            let deadline = drawn + frame;
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                if !event::poll(left)? {
                    break;
                }
                let Event::Key(press) = event::read()? else {
                    continue;
                };
                if press.kind == KeyEventKind::Release {
                    continue;
                }
                let key = match press.code {
                    KeyCode::Char('c') if press.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(());
                    }
                    KeyCode::Up => Key::Up,
                    KeyCode::Down => Key::Down,
                    KeyCode::Enter => Key::Enter,
                    KeyCode::Right => Key::Right,
                    KeyCode::Backspace => Key::Backspace,
                    KeyCode::Left => Key::Left,
                    KeyCode::Esc => Key::Escape,
                    KeyCode::Char(character) => Key::Char(character),
                    _ => continue,
                };
                if let Action::Quit = dashboard.key(key) {
                    return Ok(());
                }
            }
        }
    })();
    ratatui::restore();
    result
}
