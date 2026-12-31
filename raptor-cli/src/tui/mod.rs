//! Terminal setup/teardown and the event loop. `ratatui::init`/`restore`
//! handle raw mode, the alternate screen, and a panic hook that restores the
//! terminal even if a render panics. They don't know about bracketed paste, so
//! [`init`]/[`restore`] here wrap them; use these.

mod actions;
mod app;
mod osc52;
mod panels;
mod theme;

use crate::client::Client;
use anyhow::Result;
use app::{App, Msg};
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEventKind,
    KeyModifiers,
};
use crossterm::execute;
use futures_util::StreamExt;
use std::time::Duration;
use theme::Theme;

/// Cadence for time-driven state (status-message expiry, the auto-refresh
/// timer). Nothing is drawn on this clock alone — a tick only redraws
/// because it may have changed state.
const TICK: Duration = Duration::from_millis(250);

pub async fn run(client: Client, refresh_secs: u64) -> Result<()> {
    let mut terminal = init();
    let theme = Theme::detect();
    let (mut app, mut rx) = App::new(client, refresh_secs);
    app.refresh_all();

    let result = event_loop(&mut terminal, &mut app, &mut rx, &theme).await;
    restore();
    result
}

/// With bracketed paste on, a paste arrives as one event and not as keys that
/// would run as commands.
fn init() -> ratatui::DefaultTerminal {
    let terminal = ratatui::init();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        disable_paste();
        hook(info);
    }));
    // Not fatal: without it a paste arrives as keys, as in any terminal that
    // doesn't support the mode.
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    terminal
}

fn restore() {
    disable_paste();
    ratatui::restore();
}

/// Ignores a failure, so the rest of the terminal still gets restored.
fn disable_paste() {
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
}

/// Event-driven: the loop blocks until a keypress, a completed request, or a
/// tick actually happens, then redraws once. Nothing repaints on an idle
/// screen, and a keypress is handled the moment it arrives rather than at the
/// next poll boundary.
async fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>,
    theme: &Theme,
) -> Result<()> {
    let mut events = EventStream::new();
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);

    terminal.draw(|f| panels::draw(f, app, theme))?;
    loop {
        tokio::select! {
            // Closing the window, an SSH drop or `kill` would otherwise end
            // the process without restoring the terminal.
            _ = &mut shutdown => return Ok(()),
            Some(msg) = rx.recv() => app.handle_msg(msg),
            _ = ticker.tick() => app.tick(),
            event = events.next() => match event {
                Some(Ok(event)) => {
                    if !handle_event(app, event) {
                        continue;
                    }
                }
                Some(Err(e)) => return Err(e.into()),
                None => return Ok(()),
            },
        }

        if app.should_quit {
            return Ok(());
        }
        terminal.draw(|f| panels::draw(f, app, theme))?;
    }
}

/// Applies a terminal event and returns whether to redraw.
fn handle_event(app: &mut App, event: Event) -> bool {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                app.should_quit = true;
            } else {
                actions::handle_key(app, key);
            }
        }
        Event::Paste(text) => actions::handle_paste(app, &text),
        // A resize needs no state change, just the redraw.
        Event::Resize(..) => {}
        // Key releases, mouse, focus: nothing to draw.
        _ => return false,
    }
    true
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut hup), Ok(mut int), Ok(mut quit)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
        signal(SignalKind::interrupt()),
        signal(SignalKind::quit()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = hup.recv() => {}
        _ = int.recv() => {}
        _ = quit.recv() => {}
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    std::future::pending().await
}
