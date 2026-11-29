//! unitdeck: the systemd services of your Linux servers, in a terminal.
//!
//! One loop: terminal keys, the host worker's events and a clock tick go into
//! the app state, and the state is drawn (docs/architecture.md).

mod app;
mod config;
mod systemd;
mod transport;
mod ui;
mod worker;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::event::{Event as TermEvent, EventStream, KeyEventKind};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc;

use crate::app::App;
use crate::config::{Cli, Config};
use crate::transport::Transport;
use crate::worker::{Command, Event};

const TICK: Duration = Duration::from_millis(250);

#[tokio::main]
async fn main() -> ExitCode {
    match start().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("unitdeck: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn start() -> Result<()> {
    let (path, host) = match config::parse_args(std::env::args().skip(1))? {
        Cli::Help => {
            print!("{}", config::USAGE);
            return Ok(());
        }
        Cli::Version => {
            println!("unitdeck {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Cli::PrintConfigPath => {
            let path = config::default_path().context("no home folder to keep the hosts file in")?;
            println!("{}", path.display());
            return Ok(());
        }
        Cli::Run { config, host } => (config, host),
    };
    let path = match path {
        Some(path) => path,
        None => config::default_path().context("no home folder to keep the hosts file in; pass --config PATH")?,
    };
    let config = Config::load(&path)?;
    let host = config.pick(host.as_deref())?.name.clone();

    // Events are bounded: a chatty journal waits for the screen, not memory.
    let (events_tx, events) = mpsc::channel(1024);
    let commands = worker::spawn(Transport::for_host(&host), Duration::from_secs(config.refresh_seconds), events_tx);
    let app = App::new(&host, Instant::now());

    let mut terminal = ratatui::init();
    let result = run(&mut terminal, app, commands, events).await;
    ratatui::restore();
    result
}

async fn run(
    terminal: &mut DefaultTerminal,
    mut app: App,
    commands: mpsc::UnboundedSender<Command>,
    mut events: mpsc::Receiver<Event>,
) -> Result<()> {
    let mut keys = EventStream::new();
    let mut tick = tokio::time::interval(TICK);
    let send = |list: Vec<Command>| {
        for command in list {
            let _ = commands.send(command);
        }
    };
    loop {
        terminal.draw(|frame| ui::draw(frame, &mut app))?;
        tokio::select! {
            key = keys.next() => match key {
                // Windows reports releases too; only presses count.
                Some(Ok(TermEvent::Key(key))) if key.kind == KeyEventKind::Press => send(app.on_key(key)),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e).context("reading the terminal"),
                None => return Ok(()),
            },
            Some(event) = events.recv() => {
                send(app.on_event(event));
                // Draw once for a burst, such as the journal's first 200 lines.
                while let Ok(event) = events.try_recv() {
                    send(app.on_event(event));
                }
            }
            _ = tick.tick() => send(app.on_tick(Instant::now())),
        }
        if app.quit {
            return Ok(());
        }
    }
}
