//! Render functions. Pure — reads `App` state, writes to the frame, never
//! mutates and never blocks (tui-design skill: layout stays fixed, only
//! content changes).

use super::app::{App, DsSearch, Focus, Mode, RolloutAction, matching_sets};
use super::theme::{Theme, status_color, status_glyph};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, List, ListItem, Paragraph, Row, Table, Wrap,
};
use std::borrow::Cow;
use std::fmt::Display;
use std::time::{SystemTime, UNIX_EPOCH};

const MIN_WIDTH: u16 = 80;
const MIN_HEIGHT: u16 = 24;
/// Below this, the detail column is dropped so the targets list keeps a
/// usable width instead of both columns going illegibly narrow.
const DETAIL_BREAKPOINT: u16 = 100;

/// Every bordered panel goes through here, so rounded corners and the title
/// treatment stay consistent. `border` distinguishes the panel carrying the
/// selection from its supporting panels.
fn panel<'a>(theme: &Theme, title: impl Display, border: Color) -> Block<'a> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .title(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(theme.fg_emphasis)
                .add_modifier(Modifier::BOLD),
        ))
}

/// A label/value chip. Reverse-video on the value half binds the pair into
/// one unit at a glance — the reason a chip row scans faster than the same
/// numbers joined into a sentence. Reverse video also survives `NO_COLOR`,
/// so the grouping never depends on colour alone.
fn chip(label: &str, value: impl Display, color: Color) -> [Span<'static>; 2] {
    [
        Span::styled(format!(" {label} "), Style::default().fg(color)),
        Span::styled(
            format!(" {value} "),
            Style::default().fg(color).add_modifier(Modifier::REVERSED),
        ),
    ]
}

pub fn draw(f: &mut Frame, app: &mut App, theme: &Theme) {
    let area = f.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let msg = format!("terminal too small — need at least {MIN_WIDTH}x{MIN_HEIGHT}");
        f.render_widget(
            Paragraph::new(msg).style(Style::default().fg(theme.error)),
            area,
        );
        return;
    }

    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_header(f, app, theme, header);
    draw_body(f, app, theme, body);
    draw_footer(f, app, theme, footer);

    match &app.mode {
        Mode::Assign { .. } => draw_assign_modal(f, app, theme, area),
        Mode::Help => draw_help_modal(f, theme, area),
        Mode::TagInput { cid, input } => {
            draw_prompt(f, theme, area, &format!("tag {cid} with"), input, None)
        }
        Mode::Search { input, error } => draw_prompt(
            f,
            theme,
            area,
            "filter (text or FIQL)",
            input,
            error.as_deref(),
        ),
        Mode::ConfirmCancel { cid, aid } => draw_confirm(
            f,
            theme,
            area,
            &format!("cancel action {aid} on {cid}? (y/n)"),
        ),
        Mode::ConfirmForce { cid, aid } => draw_confirm(
            f,
            theme,
            area,
            &format!("force action {aid} on {cid}? (y/n)"),
        ),
        Mode::ConfirmDeleteRollout { id, name } => draw_confirm(
            f,
            theme,
            area,
            &format!("delete rollout {id} ({name}) and cancel its in-flight updates? (y/n)"),
        ),
        Mode::Remark {
            action,
            id,
            name,
            input,
        } => {
            // 58 columns fit between the prompt's corners, less the padding.
            let title = name_rollout(action.verb(), *id, name, " · optional remark", 56);
            draw_prompt(f, theme, area, &title, input, None);
        }
        Mode::ConfirmRollout {
            action, id, name, ..
        } => {
            let consequence = match action {
                RolloutAction::Stop => " and cancel its in-flight updates? (y/n)",
                RolloutAction::Deny => "? it can never be started (y/n)",
                _ => "? (y/n)",
            };
            let max = usize::from(area.width) - 2;
            let text = name_rollout(action.verb(), *id, name, consequence, max);
            draw_confirm(f, theme, area, &text);
        }
        Mode::ConfirmDeleteDs { id, label } => draw_confirm(
            f,
            theme,
            area,
            &format!("delete distribution set {id} ({label})? cannot be undone (y/n)"),
        ),
        Mode::Normal => {}
    }
}

fn draw_header(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let spinner = if app.loading { "⠋ " } else { "" };
    let mut spans = vec![
        Span::styled(
            " raptor ",
            Style::default()
                .fg(theme.fg_emphasis)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(spinner, Style::default().fg(theme.accent)),
    ];
    if let Some(s) = app.stats.as_ref() {
        let by = &s.targets_by_status;
        let errors = by.get("error").copied().unwrap_or(0);
        spans.extend(chip("targets", s.total_targets, theme.accent));
        spans.extend(chip(
            "in sync",
            by.get("in_sync").copied().unwrap_or(0),
            theme.success,
        ));
        spans.extend(chip(
            "pending",
            by.get("pending").copied().unwrap_or(0),
            theme.warning,
        ));
        // A zero error count shouldn't shout in red alongside the real ones.
        spans.extend(chip(
            "error",
            errors,
            if errors > 0 {
                theme.error
            } else {
                theme.fg_muted
            },
        ));
    }
    if let Some((source, err)) = app.errors.iter().next() {
        spans.push(Span::styled(
            format!(" ⚠ stale · {source}: {err}"),
            Style::default().fg(theme.error),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_body(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    if area.width < DETAIL_BREAKPOINT {
        draw_left_column(f, app, theme, area);
        return;
    }
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area);
    draw_left_column(f, app, theme, left);
    draw_detail(f, app, theme, right);
}

fn draw_left_column(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let [targets_area, rollouts_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(5)]).areas(area);
    draw_targets(f, app, theme, targets_area);
    draw_rollouts(f, app, theme, rollouts_area);
}

fn draw_targets(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let rows: Vec<Row> = app
        .targets
        .iter()
        .map(|t| {
            let color = status_color(theme, &t.update_status);
            let ds = t
                .assigned_ds
                .as_ref()
                .map(|d| format!("{}:{}", d.name, d.version))
                .unwrap_or_else(|| "-".into());
            let mut ds = vec![Span::styled(ds, Style::default().fg(theme.fg_muted))];
            if let Some(m) = &t.version_mismatch {
                ds.push(Span::styled(
                    format!("  ≠ reports {}", m.reported),
                    Style::default().fg(theme.warning),
                ));
            }
            Row::new(vec![
                Cell::from(status_glyph(&t.update_status)).style(Style::default().fg(color)),
                Cell::from(t.controller_id.clone()).style(Style::default().fg(theme.fg)),
                Cell::from(t.update_status.replace('_', " ")).style(Style::default().fg(color)),
                Cell::from(Line::from(ds)),
            ])
        })
        .collect();
    // A `Table` (rather than a `List` of pre-padded strings) is what keeps
    // the columns aligned: it truncates an over-long controller ID to its
    // column instead of letting that row shove the rest to the right.
    // ponytail: truncation is silent — no ellipsis marks a clipped ID. Add a
    // `…` if operators start mistaking a clipped ID for the whole thing; `y`
    // yanks the full value in the meantime.
    let widths = [
        Constraint::Length(1),
        Constraint::Min(14),
        Constraint::Length(11),
        Constraint::Min(10),
    ];
    let loaded = app.targets.len();
    let count = part_of(loaded, app.targets_total).unwrap_or_else(|| loaded.to_string());
    let title = match &app.query {
        Some(q) => format!("Targets ({count}) · q={q}"),
        None => format!("Targets ({count})"),
    };
    let table = Table::new(rows, widths)
        .header(
            Row::new(vec!["", "target", "status", "distribution set"]).style(
                Style::default()
                    .fg(theme.fg_muted)
                    .add_modifier(Modifier::BOLD),
            ),
        )
        .block(panel(
            theme,
            title,
            focus_border(app, theme, Focus::Targets),
        ))
        .row_highlight_style(theme.selection.add_modifier(Modifier::BOLD));
    f.render_stateful_widget(table, area, &mut app.table);
}

/// `200 of 250`, if there is more than what is loaded.
fn part_of(loaded: usize, total: u64) -> Option<String> {
    (total > loaded as u64).then(|| format!("{loaded} of {total}"))
}

/// DESIGN.md: the panel holding the selection gets the accent border.
fn focus_border(app: &App, theme: &Theme, panel: Focus) -> Color {
    if app.focus == panel {
        theme.accent
    } else {
        theme.fg_muted
    }
}

fn draw_rollouts(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let items: Vec<ListItem> = app
        .rollouts
        .iter()
        .map(|r| {
            let glyph = match r.status.as_str() {
                "running" => "▶",
                "paused" => "‖",
                "finished" => "✓",
                "stopping" | "stopped" => "✕",
                "waiting_for_approval" => "?",
                _ => "○",
            };
            let s = &r.total_targets_per_status;
            let done = s.finished + s.error;
            // A dynamic rollout's total keeps moving, so the marker explains
            // why its "3/4" never settles at "4/4".
            let dynamic = if r.dynamic { " ∞" } else { "" };
            Line::from(format!(
                "{glyph} {} {}{dynamic} — {}/{} · {} err",
                r.name, r.status, done, r.total_targets, s.error
            ))
            .into()
        })
        .collect();
    let title = match part_of(app.rollouts.len(), app.rollouts_total) {
        Some(count) => format!("Rollouts ({count})"),
        None => "Rollouts".into(),
    };
    let list = List::new(items).block(panel(
        theme,
        title,
        focus_border(app, theme, Focus::Rollouts),
    ));
    // Unfocused, the selection is not drawn: it is not what the keys act on.
    if app.focus == Focus::Rollouts {
        let list = list.highlight_style(theme.selection.add_modifier(Modifier::BOLD));
        f.render_stateful_widget(list, area, &mut app.rollout_list);
    } else {
        f.render_widget(list, area);
    }
}

fn draw_detail(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let Some(t) = app.selected_target() else {
        f.render_widget(panel(theme, "(no targets)", theme.fg_muted), area);
        return;
    };

    let assigned = t
        .assigned_ds
        .as_ref()
        .map(|d| format!("{}:{}", d.name, d.version))
        .unwrap_or_else(|| "-".into());
    let installed = t
        .installed_ds
        .as_ref()
        .map(|d| format!("{}:{}", d.name, d.version))
        .unwrap_or_else(|| "-".into());
    let tags = if t.tags.is_empty() {
        "-".into()
    } else {
        t.tags
            .iter()
            .map(|tg| tg.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled("status    ", Style::default().fg(theme.fg_muted)),
            Span::styled(
                t.update_status.replace('_', " "),
                Style::default().fg(status_color(theme, &t.update_status)),
            ),
        ]),
        Line::from(format!("installed {installed}")),
        Line::from(format!("assigned  {assigned}")),
        Line::from(format!(
            "address   {}",
            t.address.clone().unwrap_or_else(|| "-".into())
        )),
        Line::from(format!("tags      {tags}")),
    ];
    if let Some(m) = &t.version_mismatch {
        lines.push(Line::from(vec![
            Span::styled("version   ", Style::default().fg(theme.fg_muted)),
            Span::styled(
                format!("≠ reports {}, installed set is {}", m.reported, m.expected),
                Style::default().fg(theme.warning),
            ),
        ]));
    }
    // Lines plus the two border rows.
    let [summary, history_area] = Layout::vertical([
        Constraint::Length(lines.len() as u16 + 2),
        Constraint::Min(0),
    ])
    .areas(area);
    let block = panel(theme, &t.controller_id, theme.accent);
    f.render_widget(Paragraph::new(lines).block(block), summary);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let mut hist_lines: Vec<Line> = Vec::new();
    if let Some(a) = app.detail_actions.first() {
        hist_lines.push(Line::from(vec![Span::styled(
            format!("Action {} · {} · {}", a.id, a.force_type, a.detail_status),
            Style::default()
                .fg(theme.fg_emphasis)
                .add_modifier(Modifier::BOLD),
        )]));
    }
    for s in app.detail_history.iter().rev().take(20) {
        hist_lines.push(Line::from(vec![
            Span::styled(
                format!("{:>8}  ", ago(s.reported_at, now_ms)),
                Style::default().fg(theme.fg_muted),
            ),
            Span::styled(
                format!("{:<12}", s.status_type),
                Style::default().fg(theme.info),
            ),
            Span::styled(
                s.code.map(|c| format!("[{c}] ")).unwrap_or_default(),
                Style::default().fg(theme.fg_muted),
            ),
            Span::raw(s.messages.join("; ")),
        ]));
    }
    if hist_lines.is_empty() {
        hist_lines.push(Line::from(Span::styled(
            "no actions",
            Style::default().fg(theme.fg_muted),
        )));
    }
    let hist_block = panel(theme, "History", theme.fg_muted);
    f.render_widget(Paragraph::new(hist_lines).block(hist_block), history_area);
}

/// Age of an epoch-millis timestamp, e.g. `42s ago`. A future time (clock
/// skew between server and operator) reads as `now`.
fn ago(ms: i64, now_ms: i64) -> String {
    let secs = (now_ms - ms) / 1000;
    match secs {
        ..=0 => "now".into(),
        1..60 => format!("{secs}s ago"),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86_400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

/// The keys that work in the current mode, not just in Normal.
fn hints(app: &App) -> Cow<'static, str> {
    let text = match &app.mode {
        Mode::Normal if app.focus == Focus::Rollouts => {
            let actions = app
                .selected_rollout()
                .map_or(&[][..], |r| RolloutAction::allowed(&r.status));
            let actions: String = actions.iter().map(|a| format!("{} ", a.hint())).collect();
            return format!("{actions}[Del] delete [↑↓] move [r]efresh [Tab] [?]help [q]uit")
                .into();
        }
        Mode::Normal => {
            "[q]uit [/]search [a]ssign [c]ancel [f]orce [t]ag [y]ank [r]efresh [Tab] [?]help"
        }
        Mode::Search { .. } | Mode::TagInput { .. } | Mode::Remark { .. } => {
            "[Enter] apply  [Esc] cancel"
        }
        Mode::Assign { .. } => {
            "[↑↓] move  [Tab] action type  [Enter] assign  [Del] delete set  [Esc] cancel"
        }
        Mode::ConfirmCancel { .. }
        | Mode::ConfirmForce { .. }
        | Mode::ConfirmDeleteDs { .. }
        | Mode::ConfirmDeleteRollout { .. }
        | Mode::ConfirmRollout { .. } => "[y] confirm  [n/Esc] back out",
        Mode::Help => "any key closes",
    };
    text.into()
}

/// The status message leads so a narrow terminal clips the hints, not it.
fn draw_footer(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let mut spans = Vec::new();
    if let Some((msg, _)) = &app.status {
        spans.push(Span::styled(
            format!("{msg}  "),
            Style::default().fg(theme.fg),
        ));
    }
    spans.push(Span::styled(
        hints(app),
        Style::default().fg(theme.fg_muted),
    ));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

/// Shortens `s` to `max` columns by cutting its middle: controller IDs often
/// share a prefix and differ only at the end.
fn shorten(s: &str, max: usize) -> String {
    if Span::raw(s).width() <= max {
        return s.into();
    }
    let mut chars: Vec<char> = s.chars().collect();
    while !chars.is_empty() && Span::raw(chars.iter().collect::<String>()).width() >= max {
        chars.remove(chars.len() / 2);
    }
    chars.insert(chars.len().div_ceil(2), '…');
    chars.into_iter().collect()
}

/// `{verb} rollout {id} ({name}){tail}` within `max` columns: a long name gives
/// way, so the tail is always on screen.
fn name_rollout(verb: &str, id: i64, name: &str, tail: &str, max: usize) -> String {
    let fixed = Span::raw(format!("{verb} rollout {id} (){tail}")).width();
    let name = shorten(name, max.saturating_sub(fixed));
    format!("{verb} rollout {id} ({name}){tail}")
}

fn draw_assign_modal(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let Mode::Assign {
        cid,
        action_type,
        filter,
        items,
        total,
        search,
        list,
    } = &mut app.mode
    else {
        return;
    };
    let rect = centered(area, 60, 16);
    f.render_widget(Clear, rect);
    let rows: Vec<ListItem> = matching_sets(items, filter)
        .iter()
        .map(|d| ListItem::new(format!("{} {}:{}", d.id, d.name, d.version)))
        .collect();
    // Enter assigns at once, so the title must always show the whole type:
    // the target gives way. 4 = the two corners and the title's padding.
    let fixed = Span::raw(format!("assign to  · {action_type}")).width() + 4;
    let cid = shorten(cid, usize::from(rect.width).saturating_sub(fixed));
    // First, so a long filter can't push it off.
    let state = match search {
        DsSearch::Edited(_) | DsSearch::Sent => Some("searching…".into()),
        DsSearch::Failed => Some("search failed".into()),
        DsSearch::Done => part_of(items.len(), *total),
    };
    let state = state.map_or(String::new(), |s| format!("{s} · "));
    let filter = if filter.is_empty() {
        format!(" {state}type to filter ")
    } else {
        format!(" {state}filter: {filter} ")
    };
    let block = panel(
        theme,
        format!("assign to {cid} · {action_type}"),
        theme.accent,
    )
    .title_bottom(Span::styled(filter, Style::default().fg(theme.fg)));
    f.render_stateful_widget(
        List::new(rows)
            .block(block)
            .highlight_style(theme.selection),
        rect,
        list,
    );
}

fn draw_help_modal(f: &mut Frame, theme: &Theme, area: Rect) {
    let rect = centered(area, 50, 19);
    f.render_widget(Clear, rect);
    let lines = [
        "↑↓ / j k   move selection",
        "g / G      first / last",
        "/          filter targets (text or FIQL)",
        "a          assign a distribution set",
        "Tab        in the assign list: next action type",
        "t          tag the selected target",
        "y          copy controller ID to the clipboard",
        "c          cancel the active action",
        "f          force the active action",
        "Tab        switch between targets and rollouts",
        "Del        delete the highlighted set / rollout",
        "s p u x    rollout: start, pause, resume, stop",
        "a d        rollout: approve, deny",
        "r          refresh now",
        "q          quit",
        "",
        "press any key to close",
    ]
    .join("\n");
    let block = panel(theme, "help", theme.accent);
    f.render_widget(Paragraph::new(lines).block(block), rect);
}

/// `error` says why the server refused `input`; it gets three wrapped lines.
fn draw_prompt(
    f: &mut Frame,
    theme: &Theme,
    area: Rect,
    title: &str,
    input: &str,
    error: Option<&str>,
) {
    let rect = centered(area, 60, if error.is_some() { 6 } else { 3 });
    f.render_widget(Clear, rect);
    let block = panel(theme, title, theme.accent);
    let [input_area, error_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(block.inner(rect));
    f.render_widget(block, rect);
    let line = Line::from(format!("{input}_"));
    // Text wider than the prompt scrolls, so what is being typed stays visible.
    let hidden = line.width().saturating_sub(input_area.width.into());
    let hidden = u16::try_from(hidden).unwrap_or(u16::MAX);
    f.render_widget(Paragraph::new(line).scroll((0, hidden)), input_area);
    if let Some(error) = error {
        f.render_widget(
            Paragraph::new(error)
                .style(Style::default().fg(theme.error))
                .wrap(Wrap { trim: true }),
            error_area,
        );
    }
}

fn draw_confirm(f: &mut Frame, theme: &Theme, area: Rect, text: &str) {
    let width = u16::try_from(Line::from(text).width()).unwrap_or(u16::MAX);
    let rect = centered(area, width.saturating_add(4).max(30), 3);
    f.render_widget(Clear, rect);
    // Untitled — the question is the content, so it gets no panel() title.
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.warning));
    f.render_widget(Paragraph::new(text).block(block), rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Client;
    use crate::config::Resolved;
    use crate::tui::actions::handle_key;
    use crate::tui::app::Msg;
    use crate::tui::handle_event;
    use raptor_api_types::{PagedList, TargetRest};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn target(controller_id: &str, update_status: &str) -> TargetRest {
        serde_json::from_value(serde_json::json!({
            "controllerId": controller_id,
            "name": controller_id,
            "description": null,
            "updateStatus": update_status,
            "securityToken": "t",
            "createdAt": 0,
            "lastModifiedAt": 0,
            "address": null,
            "ipAddress": null,
            "lastControllerRequestAt": null,
            "pollStatus": null,
        }))
        .unwrap()
    }

    fn test_app() -> App {
        test_app_at("http://127.0.0.1:1".into())
    }

    fn test_app_at(url: String) -> App {
        app_at(url).0
    }

    fn app_at(url: String) -> (App, tokio::sync::mpsc::UnboundedReceiver<Msg>) {
        let cfg = Resolved {
            url,
            user: "u".into(),
            pass: "p".into(),
            token: None,
        };
        App::new(Client::new(&cfg), 0)
    }

    /// A list reply with nothing past its rows.
    fn page<T>(rows: Vec<T>) -> PagedList<T> {
        let total = rows.len() as u64;
        PagedList::new(rows, total)
    }

    fn ds(id: i64, name: &str) -> raptor_api_types::DsRest {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "version": "1.0", "type": "os",
            "description": null, "requiredMigrationStep": false,
            "complete": true, "deleted": false,
            "createdAt": 0, "lastModifiedAt": 0, "modules": [],
        }))
        .unwrap()
    }

    fn key(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    /// A refresh that drops the chosen target while the assign prompt is open
    /// used to move the selection to row 0, and Enter assigned the set to
    /// whichever target landed there.
    #[tokio::test]
    async fn assign_goes_to_the_target_chosen_when_the_prompt_opened() {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(
            0,
            Ok(page(vec![target("a", "error"), target("b", "error")])),
        ));
        app.select_last();
        app.handle_msg(Msg::DsList("b".into(), Ok(page(vec![ds(7, "fw")]))));

        // `b` recovered and fell out of an `updateStatus==error` filter.
        app.fetch_targets();
        let generation = app.targets_gen();
        app.handle_msg(Msg::Targets(
            generation,
            Ok(page(vec![target("a", "error")])),
        ));
        assert_eq!(app.selected_cid().as_deref(), Some("a"));

        handle_key(&mut app, key(crossterm::event::KeyCode::Enter));
        let (status, _) = app.status.as_ref().unwrap();
        assert!(status.ends_with("to b…"), "{status}");
    }

    /// Opens the picker, presses Tab `tabs` times then Enter, and returns the
    /// JSON body the server receives.
    async fn assigned_body(tabs: usize) -> serde_json::Value {
        use crossterm::event::KeyCode;
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let mut conn = BufReader::new(listener.accept().unwrap().0);
            let (mut line, mut len) = (String::new(), 0);
            while conn.read_line(&mut line).unwrap() > 2 {
                if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; len];
            conn.read_exact(&mut body).unwrap();
            conn.get_mut()
                .write_all(b"HTTP/1.1 500 x\r\ncontent-length: 0\r\n\r\n")
                .unwrap();
            tx.send(serde_json::from_slice(&body).unwrap()).unwrap();
        });

        let mut app = test_app_at(url);
        app.handle_msg(Msg::DsList("a".into(), Ok(page(vec![ds(7, "fw")]))));
        for _ in 0..tabs {
            handle_key(&mut app, key(KeyCode::Tab));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        tokio::time::timeout(std::time::Duration::from_secs(10), rx)
            .await
            .expect("no request sent")
            .unwrap()
    }

    #[tokio::test]
    async fn assign_sends_the_chosen_action_type() {
        for (tabs, want) in ["forced", "soft", "downloadonly", "forced"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                assigned_body(tabs).await,
                serde_json::json!({"id": 7, "type": want}),
                "after {tabs} Tabs"
            );
        }
    }

    /// Enter assigns at once, so target and type must both be on screen; a long
    /// controller ID or filter gives way, never the type.
    #[tokio::test]
    async fn assign_picker_names_target_and_type_at_the_minimum_size() {
        use crossterm::event::KeyCode;
        let mut app = test_app();
        app.handle_msg(Msg::DsList("dev-1".into(), Ok(page(vec![ds(7, "fw")]))));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" assign to dev-1 · forced "), "{s}");
        assert!(s.contains("[Tab] action type"), "{s}");
        assert!(s.contains("[Esc] cancel"), "hints are clipped: {s}");

        let long = format!("plant-{}-000123", "x".repeat(80));
        app.mode = Mode::Normal;
        app.handle_msg(Msg::DsList(long, Ok(page(vec![ds(7, "fw")]))));
        for c in "f".repeat(70).chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        for want in ["forced", "soft", "downloadonly"] {
            let s = screen(&mut app, 80, 24);
            assert!(s.contains(" assign to plant-x"), "{s}");
            assert!(s.contains(&format!("-000123 · {want} ")), "{s}");
            assert!(s.contains("filter: fff"), "Tab must keep the filter: {s}");
            handle_key(&mut app, key(KeyCode::Tab));
        }
    }

    /// The last choice is not remembered: a reopened picker is `forced` again.
    #[tokio::test]
    async fn assign_picker_reopens_on_forced() {
        use crossterm::event::KeyCode;
        let mut app = test_app();
        app.handle_msg(Msg::DsList("a".into(), Ok(page(vec![ds(7, "fw")]))));
        handle_key(&mut app, key(KeyCode::Tab));
        assert!(screen(&mut app, 80, 24).contains("assign to a · soft"));
        handle_key(&mut app, key(KeyCode::Esc));
        app.handle_msg(Msg::DsList("a".into(), Ok(page(vec![ds(7, "fw")]))));
        assert!(screen(&mut app, 80, 24).contains("assign to a · forced"));
    }

    #[tokio::test]
    async fn help_fits_at_the_minimum_size() {
        let mut app = test_app();
        app.mode = Mode::Help;
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("in the assign list: next action type"), "{s}");
        assert!(s.contains("rollout: start, pause, resume, stop"), "{s}");
        assert!(s.contains("press any key to close"), "{s}");
    }

    #[test]
    fn shorten_cuts_the_middle_to_display_width() {
        assert_eq!(shorten("dev-1", 5), "dev-1");
        assert_eq!(shorten("abcdefgh", 5), "ab…gh");
        assert!(Span::raw(shorten(&"设".repeat(40), 31)).width() <= 31);
    }

    fn rollout(id: i64, name: &str) -> raptor_api_types::RolloutRest {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "description": null, "distributionSetId": 5,
            "targetFilterQuery": "name==*", "status": "running", "type": "forced",
            "totalTargets": 1, "createdAt": 0, "lastModifiedAt": 0,
        }))
        .unwrap()
    }

    fn app_with_rollouts(rollouts: Vec<raptor_api_types::RolloutRest>) -> App {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "in_sync")]))));
        app.handle_msg(Msg::Rollouts(0, Ok(page(rollouts))));
        app
    }

    #[tokio::test]
    async fn tab_moves_focus_and_target_keys_wait_for_it() {
        use crate::tui::app::Focus;
        use crossterm::event::KeyCode;
        let mut app = app_with_rollouts(vec![rollout(1, "r1")]);
        handle_key(&mut app, key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Rollouts);
        handle_key(&mut app, key(KeyCode::Char('a')));
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.status.is_none(), "`a` must not load sets for a target");
        handle_key(&mut app, key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Targets);
    }

    #[tokio::test]
    async fn delete_on_rollouts_confirms_the_selected_one() {
        use crossterm::event::KeyCode;
        let mut app = app_with_rollouts(vec![rollout(1, "r1"), rollout(2, "r2")]);
        handle_key(&mut app, key(KeyCode::Tab));
        handle_key(&mut app, key(KeyCode::Char('j')));
        handle_key(&mut app, key(KeyCode::Delete));
        assert!(
            matches!(&app.mode, Mode::ConfirmDeleteRollout { id: 2, name } if name == "r2"),
            "Del must confirm the selected rollout"
        );
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.status.is_none(), "backing out sends nothing");
    }

    /// A new rollout listed first must not shift the selection onto it, or
    /// Del would delete a rollout the operator never chose.
    #[tokio::test]
    async fn rollout_selection_follows_its_id_across_a_refresh() {
        use crossterm::event::KeyCode;
        let mut app = app_with_rollouts(vec![rollout(1, "r1"), rollout(2, "r2")]);
        handle_key(&mut app, key(KeyCode::Tab));
        handle_key(&mut app, key(KeyCode::Char('G')));
        app.handle_msg(Msg::Rollouts(
            0,
            Ok(page(vec![
                rollout(3, "r3"),
                rollout(1, "r1"),
                rollout(2, "r2"),
            ])),
        ));
        assert_eq!(app.selected_rollout().map(|r| r.id), Some(2));
    }

    fn rollout_in(id: i64, status: &str) -> raptor_api_types::RolloutRest {
        let mut r = rollout(id, &format!("r{id}"));
        r.status = status.into();
        r
    }

    /// An app against `target_server` with rollouts focused and `r2`, in
    /// `status`, selected.
    fn app_on_rollout(
        status: &str,
    ) -> (
        App,
        tokio::sync::mpsc::UnboundedReceiver<Msg>,
        std::sync::mpsc::Receiver<String>,
    ) {
        let (url, paths) = target_server();
        let (mut app, msgs) = app_at(url);
        app.handle_msg(Msg::Rollouts(
            0,
            Ok(page(vec![rollout_in(1, "running"), rollout_in(2, status)])),
        ));
        app.toggle_focus();
        app.select_rollout(1);
        (app, msgs, paths)
    }

    /// Sends each char as a key; `\n` is Enter and `\x1b` is Esc.
    fn type_keys(app: &mut App, keys: &str) {
        use crossterm::event::KeyCode;
        for c in keys.chars() {
            handle_key(
                app,
                key(match c {
                    '\n' => KeyCode::Enter,
                    '\x1b' => KeyCode::Esc,
                    c => KeyCode::Char(c),
                }),
            );
        }
    }

    /// The one request the keys sent, once it has been answered.
    async fn rollout_request(
        msgs: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>,
        paths: &std::sync::mpsc::Receiver<String>,
    ) -> String {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(10), msgs.recv())
            .await
            .expect("no request sent");
        assert!(matches!(msg, Some(Msg::RolloutDone(2, ..))));
        let paths: Vec<_> = paths.try_iter().collect();
        assert_eq!(paths.len(), 1, "{paths:?}");
        paths[0].clone()
    }

    fn requests_in_flight() -> usize {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    }

    #[tokio::test]
    async fn each_state_offers_exactly_its_actions() {
        const HINTS: [(char, &str); 6] = [
            ('a', "[a]pprove"),
            ('d', "[d]eny"),
            ('s', "[s]tart"),
            ('p', "[p]ause"),
            ('u', "[u] resume"),
            ('x', "[x] stop"),
        ];
        for (status, allowed) in [
            ("waiting_for_approval", "ad"),
            ("ready", "s"),
            ("running", "px"),
            ("paused", "ux"),
            ("approval_denied", ""),
            ("stopping", ""),
            ("stopped", ""),
            ("finished", ""),
        ] {
            for (c, hint) in HINTS {
                let (mut app, _msgs, _paths) = app_on_rollout(status);
                let before = requests_in_flight();
                let s = screen(&mut app, 80, 24);
                assert_eq!(s.contains(hint), allowed.contains(c), "{status} {c}: {s}");
                assert!(s.contains("[q]uit"), "hints are clipped: {s}");

                type_keys(&mut app, &c.to_string());
                let acted = !matches!(app.mode, Mode::Normal) || requests_in_flight() > before;
                assert_eq!(acted, allowed.contains(c), "{status} {c}");
            }
        }
    }

    #[tokio::test]
    async fn rollout_actions_send_their_request() {
        for (status, keys, want) in [
            ("ready", "sy", "start"),
            ("running", "p", "pause"),
            ("running", "xy", "stop"),
            ("paused", "u", "resume"),
            ("paused", "xy", "stop"),
            ("waiting_for_approval", "a\n", "approve"),
            (
                "waiting_for_approval",
                "aok by ops\n",
                "approve?remark=ok%20by%20ops",
            ),
            ("waiting_for_approval", "d \ny", "deny"),
            ("waiting_for_approval", "dbad\ny", "deny?remark=bad"),
        ] {
            let (mut app, mut msgs, paths) = app_on_rollout(status);
            type_keys(&mut app, keys);
            assert!(matches!(app.mode, Mode::Normal), "{status} {keys:?}");
            let path = rollout_request(&mut msgs, &paths).await;
            assert_eq!(path, format!("/rest/v1/rollouts/2/{want}"));
        }
    }

    #[tokio::test]
    async fn backing_out_of_a_rollout_action_sends_nothing() {
        for (status, keys) in [
            ("ready", "sn"),
            ("running", "x\x1b"),
            ("waiting_for_approval", "aok\x1b"),
            ("waiting_for_approval", "dbad\x1b"),
            ("waiting_for_approval", "dbad\nn"),
        ] {
            let (mut app, _msgs, _paths) = app_on_rollout(status);
            let prompt = &keys[..1];
            type_keys(&mut app, prompt);
            let s = screen(&mut app, 80, 24);
            assert!(s.contains("rollout 2 (r2)"), "the prompt names it: {s}");
            type_keys(&mut app, &keys[1..]);
            assert!(matches!(app.mode, Mode::Normal), "{status} {keys:?}");
            assert_eq!(requests_in_flight(), 0, "{status} {keys:?}");
            assert!(app.status.is_none());
        }
    }

    /// A refresh that drops the rollout puts another one under the cursor; the
    /// action still goes to the one chosen.
    #[tokio::test]
    async fn rollout_action_ignores_a_selection_that_moved() {
        for (status, open, confirm, want) in [
            ("ready", "s", "y", "start"),
            ("running", "p", "", "pause"),
            ("running", "x", "y", "stop"),
            ("waiting_for_approval", "a", "ok\n", "approve?remark=ok"),
            ("waiting_for_approval", "d", "\ny", "deny"),
        ] {
            let (mut app, mut msgs, paths) = app_on_rollout(status);
            type_keys(&mut app, open);
            app.handle_msg(Msg::Rollouts(
                0,
                Ok(page(vec![rollout_in(3, status), rollout_in(4, status)])),
            ));
            assert_eq!(app.selected_rollout().map(|r| r.id), Some(4));
            type_keys(&mut app, confirm);
            let path = rollout_request(&mut msgs, &paths).await;
            assert_eq!(path, format!("/rest/v1/rollouts/2/{want}"));
        }
    }

    /// The server has the last word when the state changed meanwhile; its error
    /// shows, and the rollouts are fetched again so the footer catches up.
    #[tokio::test]
    async fn refused_rollout_action_shows_the_error_and_refetches() {
        let (mut app, mut msgs, paths) = app_on_rollout("running");
        let refusal = "cannot pause rollout in status stopped (HTTP 400)";
        app.handle_msg(Msg::RolloutDone(
            2,
            RolloutAction::Pause,
            Err(anyhow::anyhow!(refusal)),
        ));
        assert!(screen(&mut app, 80, 24).contains(refusal));
        assert_eq!(requests_in_flight(), 1);
        let msg = tokio::time::timeout(std::time::Duration::from_secs(10), msgs.recv())
            .await
            .expect("no refetch");
        assert!(matches!(msg, Some(Msg::Rollouts(..))));
        let paths: Vec<_> = paths.try_iter().collect();
        assert_eq!(paths, ["/rest/v1/rollouts?sort=id%3ADESC&limit=50"]);
    }

    /// Ctrl+P is not `p`, and Ctrl+Y does not answer a prompt.
    #[tokio::test]
    async fn chords_do_not_act_on_a_rollout() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        for (status, plain) in [("running", "p"), ("paused", "u")] {
            for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
                let (mut app, _msgs, _paths) = app_on_rollout(status);
                let before = requests_in_flight();
                for c in "adspux".chars() {
                    handle_key(&mut app, KeyEvent::new(KeyCode::Char(c), modifiers));
                }
                assert!(matches!(app.mode, Mode::Normal), "{status} {modifiers}");
                assert_eq!(requests_in_flight(), before, "{status} {modifiers}");
                assert!(app.status.is_none(), "{status} {modifiers}");

                type_keys(&mut app, "x");
                handle_key(&mut app, KeyEvent::new(KeyCode::Char('y'), modifiers));
                assert!(matches!(app.mode, Mode::ConfirmRollout { .. }));
                assert_eq!(requests_in_flight(), before, "{status} {modifiers}");

                type_keys(&mut app, "n");
                type_keys(&mut app, plain);
                assert_eq!(requests_in_flight(), before + 1, "{status} {plain}");
            }
        }

        let (mut app, _msgs, _paths) = app_on_rollout("running");
        app.select_rollout(0);
        let shift = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
        handle_key(&mut app, shift('G'));
        assert_eq!(app.selected_rollout().map(|r| r.id), Some(2));
        handle_key(&mut app, shift('?'));
        assert!(matches!(app.mode, Mode::Help));
    }

    #[tokio::test]
    async fn repeated_rollout_action_sends_one_request_until_it_fails() {
        let (mut app, mut msgs, paths) = app_on_rollout("running");
        type_keys(&mut app, "pp");
        assert_eq!(requests_in_flight(), 1);
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("pausing rollout 2 (r2)…"), "{s}");

        // Another rollout, or another action on this one, is no repeat.
        type_keys(&mut app, "x");
        assert!(matches!(app.mode, Mode::ConfirmRollout { id: 2, .. }));
        type_keys(&mut app, "nkp");
        assert_eq!(requests_in_flight(), 2);

        // The stub answers 404. Refetched rows aren't needed to try again.
        let mut replies = Vec::new();
        for _ in 0..2 {
            let msg = tokio::time::timeout(std::time::Duration::from_secs(10), msgs.recv())
                .await
                .expect("no reply")
                .unwrap();
            assert!(matches!(msg, Msg::RolloutDone(_, _, Err(_))));
            replies.push(msg);
        }
        for msg in replies {
            app.handle_msg(msg);
        }
        let sent = paths.try_iter().filter(|p| p.ends_with("/2/pause")).count();
        assert_eq!(sent, 1);
        let before = requests_in_flight();
        type_keys(&mut app, "jp");
        assert_eq!(requests_in_flight(), before + 1);
    }

    /// Every mode with a text input.
    fn text_modes() -> [Mode; 4] {
        [
            Mode::Search {
                input: String::new(),
                error: None,
            },
            Mode::TagInput {
                cid: "dev-1".into(),
                input: String::new(),
            },
            Mode::Remark {
                action: RolloutAction::Approve,
                id: 2,
                name: "r2".into(),
                input: String::new(),
            },
            Mode::Assign {
                cid: "dev-1".into(),
                action_type: "forced",
                filter: String::new(),
                items: vec![ds(1, "app"), ds(2, "xyq")],
                total: 2,
                search: DsSearch::Done,
                list: ratatui::widgets::ListState::default().with_selected(Some(1)),
            },
        ]
    }

    fn typed(mode: &Mode) -> &str {
        match mode {
            Mode::Search { input, .. }
            | Mode::TagInput { input, .. }
            | Mode::Remark { input, .. } => input,
            Mode::Assign { filter, .. } => filter,
            _ => panic!("the input closed"),
        }
    }

    #[tokio::test]
    async fn multi_line_paste_lands_in_the_open_input() {
        use crossterm::event::Event;
        for mode in text_modes() {
            let mut app = test_app();
            app.mode = mode;
            assert!(handle_event(&mut app, Event::Paste("x\r\ny\t\n".into())));
            assert!(handle_event(&mut app, Event::Paste("q\n".into())));
            assert_eq!(typed(&app.mode), "xyq");
            assert!(!app.should_quit);
            assert_eq!(requests_in_flight(), 0);
            // Enter must act on the row the pasted filter left on top.
            if let Mode::Assign { list, .. } = &app.mode {
                assert_eq!(list.selected(), Some(0));
            }
        }
    }

    #[tokio::test]
    async fn paste_without_an_input_does_nothing() {
        use crossterm::event::Event;
        let (mut app, _msgs, _paths) = app_on_rollout("running");
        for focus in [Focus::Rollouts, Focus::Targets] {
            app.focus = focus;
            handle_event(&mut app, Event::Paste("/xpq\ny".into()));
            assert!(matches!(app.mode, Mode::Normal));
        }
        app.mode = Mode::ConfirmCancel {
            cid: "dev-1".into(),
            aid: 1,
        };
        handle_event(&mut app, Event::Paste("y".into()));
        assert!(matches!(app.mode, Mode::ConfirmCancel { .. }));
        app.mode = Mode::Help;
        handle_event(&mut app, Event::Paste("q".into()));
        assert!(matches!(app.mode, Mode::Help));
        assert!(!app.should_quit);
        assert_eq!(requests_in_flight(), 0);
    }

    #[tokio::test]
    async fn chords_are_not_typed_into_inputs() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        for mode in text_modes() {
            let mut app = test_app();
            app.mode = mode;
            for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
                handle_key(&mut app, KeyEvent::new(KeyCode::Char('x'), modifiers));
            }
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT),
            );
            assert_eq!(typed(&app.mode), "Z");
        }
    }

    /// Between an action's reply and the refetched list the old state is still
    /// on screen; a repeat there would only be refused.
    #[tokio::test]
    async fn repeated_rollout_action_waits_for_the_refetched_list() {
        let (mut app, _msgs, _paths) = app_on_rollout("running");
        app.fetch_rollouts();
        let before_action = app.rollouts_gen();
        type_keys(&mut app, "p");
        app.handle_msg(Msg::RolloutDone(
            2,
            RolloutAction::Pause,
            Ok("paused rollout 2 (r2)".into()),
        ));
        let refetch = app.rollouts_gen();
        let in_flight = requests_in_flight();
        let running = || {
            Ok(page(vec![
                rollout_in(1, "running"),
                rollout_in(2, "running"),
            ]))
        };

        type_keys(&mut app, "p");
        app.handle_msg(Msg::Rollouts(before_action, running()));
        type_keys(&mut app, "p");
        app.handle_msg(Msg::Rollouts(refetch, Err(anyhow::anyhow!("boom"))));
        type_keys(&mut app, "p");
        assert_eq!(requests_in_flight(), in_flight);
        assert!(screen(&mut app, 80, 24).contains("paused rollout 2 (r2)"));

        // Someone resumed it meanwhile, so pausing again is a new action.
        app.handle_msg(Msg::Rollouts(refetch + 1, running()));
        type_keys(&mut app, "p");
        assert_eq!(requests_in_flight(), in_flight + 1);
    }

    /// A reply older than the list shown is dropped, but one that is merely not
    /// the latest is not, or refreshes faster than the server would starve it.
    #[tokio::test]
    async fn older_rollouts_reply_is_dropped() {
        let mut app = test_app();
        for _ in 0..3 {
            app.fetch_rollouts();
        }
        let latest = app.rollouts_gen();
        let status = |app: &App| app.rollouts[0].status.clone();

        app.handle_msg(Msg::Rollouts(
            latest - 1,
            Ok(page(vec![rollout_in(1, "paused")])),
        ));
        assert_eq!(status(&app), "paused", "the latest is still out");
        app.handle_msg(Msg::Rollouts(
            latest - 2,
            Ok(page(vec![rollout_in(1, "running")])),
        ));
        app.handle_msg(Msg::Rollouts(latest - 2, Err(anyhow::anyhow!("boom"))));
        assert_eq!(status(&app), "paused");
        assert!(app.errors.is_empty());
        app.handle_msg(Msg::Rollouts(
            latest,
            Ok(page(vec![rollout_in(1, "stopped")])),
        ));
        assert_eq!(status(&app), "stopped");
    }

    #[tokio::test]
    async fn rollout_prompts_fit_a_long_name_and_remark_at_the_minimum_size() {
        let name = format!("gateway-{}-eu1", "x".repeat(60));
        for (keys, status, tail) in [
            (
                "x",
                "running",
                "-eu1) and cancel its in-flight updates? (y/n)",
            ),
            (
                "d\n",
                "waiting_for_approval",
                "-eu1)? it can never be started (y/n)",
            ),
            ("a", "waiting_for_approval", "-eu1) · optional remark"),
        ] {
            let mut app = test_app();
            let mut r = rollout(2, &name);
            r.status = status.into();
            app.handle_msg(Msg::Rollouts(0, Ok(page(vec![r]))));
            app.toggle_focus();
            type_keys(&mut app, keys);
            let s = screen(&mut app, 80, 24);
            assert!(s.contains("rollout 2 (gate") && s.contains(tail), "{s}");
            if keys == "a" {
                type_keys(&mut app, &format!("{}the end", "y".repeat(80)));
                let s = screen(&mut app, 80, 24);
                assert!(s.contains("the end_"), "{s}");
            }
        }
    }

    #[tokio::test]
    async fn waiting_for_approval_has_its_own_glyph() {
        let mut app = app_with_rollouts(vec![
            rollout_in(1, "waiting_for_approval"),
            rollout_in(2, "ready"),
        ]);
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("? r1 waiting_for_approval"), "{s}");
        assert!(s.contains("○ r2 ready"), "{s}");
    }

    /// Del in the picker asks first, about the set highlighted after the filter,
    /// and `n` backs out without a request.
    #[tokio::test]
    async fn delete_in_the_picker_confirms_the_highlighted_set() {
        use crossterm::event::KeyCode;
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "in_sync")]))));
        app.handle_msg(Msg::DsList(
            "a".into(),
            Ok(page(vec![ds(7, "fw"), ds(9, "app")])),
        ));
        handle_key(&mut app, key(KeyCode::Char('p')));
        handle_key(&mut app, key(KeyCode::Delete));
        assert!(
            matches!(&app.mode, Mode::ConfirmDeleteDs { id: 9, label } if label == "app:1.0"),
            "Del must confirm the highlighted set"
        );
        handle_key(&mut app, key(KeyCode::Char('n')));
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.status.is_none(), "backing out sends nothing");
    }

    #[tokio::test]
    async fn superseded_targets_reply_is_dropped() {
        let mut app = test_app();
        app.fetch_targets();
        app.fetch_targets();
        let stale = app.targets_gen() - 1;
        app.handle_msg(Msg::Targets(
            stale,
            Ok(page(vec![target("unfiltered", "in_sync")])),
        ));
        assert!(app.targets.is_empty());
        assert!(app.loading, "the current request is still out");
    }

    /// Serves `/targets` as raptor does: a filter it can't parse is a 400. Each
    /// request's path goes to the returned receiver.
    fn target_server() -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let mut conn = BufReader::new(conn.unwrap());
                let (mut request, mut line) = (String::new(), String::new());
                conn.read_line(&mut request).unwrap();
                while conn.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let path = request.split(' ').nth(1).unwrap().to_string();
                let ok = |rows: Vec<TargetRest>| {
                    let n = rows.len();
                    (
                        "200 OK",
                        serde_json::json!({"content": rows, "total": n, "size": n}),
                    )
                };
                let (status, body) = match path.strip_prefix("/rest/v1/targets?") {
                    None => ("404 Not Found", serde_json::json!({})),
                    Some(q) if !q.contains("q=") => ok(vec![
                        target("dev-001", "in_sync"),
                        target("dev-042", "in_sync"),
                    ]),
                    Some(q) if !q.contains("%3D%3D") || q.contains("%3D%3D&") => (
                        "400 Bad Request",
                        serde_json::json!({
                            "exceptionClass": "x", "errorCode": "x",
                            "message": "invalid FIQL query",
                        }),
                    ),
                    Some(_) => ok(vec![target("dev-042", "in_sync")]),
                };
                let body = body.to_string();
                // Before the reply, so whoever has the reply can read the path.
                let _ = tx.send(path);
                write!(
                    conn.get_mut(),
                    "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (url, rx)
    }

    /// Types `text` into the filter prompt and presses Enter.
    fn search(app: &mut App, text: &str) {
        use crossterm::event::KeyCode;
        handle_key(app, key(KeyCode::Char('/')));
        for c in text.chars() {
            handle_key(app, key(KeyCode::Char(c)));
        }
        handle_key(app, key(KeyCode::Enter));
    }

    /// Lists every target, applies `text` as the filter and waits for the
    /// reply. Returns the app and the path of the filtered request.
    async fn searched(text: &str) -> (App, String) {
        async fn settle(app: &mut App, msgs: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>) {
            while app.loading {
                let msg = tokio::time::timeout(std::time::Duration::from_secs(10), msgs.recv())
                    .await
                    .expect("no reply")
                    .unwrap();
                app.handle_msg(msg);
            }
        }
        let (url, paths) = target_server();
        let (mut app, mut msgs) = app_at(url);
        app.fetch_targets();
        settle(&mut app, &mut msgs).await;
        search(&mut app, text);
        settle(&mut app, &mut msgs).await;
        let path = paths.try_iter().filter(|p| p.contains("q=")).last();
        (app, path.expect("no filtered request"))
    }

    /// The title used to name a filter the server had refused, above rows it
    /// never matched (#276).
    #[tokio::test]
    async fn rejected_filter_keeps_title_and_rows_and_shows_the_error() {
        let (mut app, _) = searched("name==").await;
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("dev-001"), "{s}");
        assert!(s.contains(" Targets (2) ─"), "title names a filter: {s}");
        assert!(s.contains("name==_"), "the prompt keeps the text: {s}");
        assert!(s.contains("invalid FIQL query (HTTP 400)"), "{s}");
    }

    #[tokio::test]
    async fn plain_text_filter_finds_the_target() {
        let (mut app, _) = searched("dev-042").await;
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" Targets (1) · q=dev-042 "), "{s}");
        assert!(!s.contains("dev-001"), "{s}");
    }

    #[tokio::test]
    async fn fiql_filter_is_sent_unchanged() {
        let (mut app, path) = searched("name==dev*;updateStatus=in=(error)").await;
        assert!(
            path.contains("?q=name%3D%3Ddev%2A%3BupdateStatus%3Din%3D%28error%29&"),
            "{path}"
        );
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("q=name==dev*;updateStatus=in=(error) "), "{s}");
    }

    fn reply(app: &mut App, generation: u64, r: anyhow::Result<Vec<TargetRest>>) {
        app.handle_msg(Msg::Targets(generation, r.map(page)));
    }

    /// Replies to an older filter, good or bad, change nothing once a newer one
    /// is out; until that one answers, the title keeps naming what is shown.
    #[tokio::test]
    async fn late_replies_to_an_older_filter_are_dropped() {
        let mut app = test_app();
        reply(&mut app, 0, Ok(vec![target("a", "in_sync")]));
        search(&mut app, "older");
        let older = app.targets_gen();
        search(&mut app, "newer");
        let newer = app.targets_gen();

        reply(&mut app, older, Ok(vec![target("old", "in_sync")]));
        reply(&mut app, older, Err(anyhow::anyhow!("boom")));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" Targets (1) ─") && s.contains("● a "), "{s}");
        assert!(matches!(app.mode, Mode::Normal), "{s}");

        reply(&mut app, newer, Ok(vec![target("new", "in_sync")]));
        reply(&mut app, older, Ok(vec![target("old", "in_sync")]));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("· q=newer ") && s.contains("● new "), "{s}");
    }

    /// `r` or an auto-refresh supersedes the filter's own request, so the
    /// refresh has to carry the filter.
    #[tokio::test]
    async fn refresh_keeps_a_filter_still_in_flight() {
        let mut app = test_app();
        search(&mut app, "dev");
        app.refresh_all();
        let generation = app.targets_gen();
        reply(&mut app, generation, Ok(vec![target("dev-1", "in_sync")]));
        assert!(screen(&mut app, 80, 24).contains("· q=dev "));

        // Rejected while another prompt is up: that prompt stays, and the
        // filter that matches the rows stays with them.
        search(&mut app, "name==");
        handle_key(&mut app, key(crossterm::event::KeyCode::Char('t')));
        let generation = app.targets_gen();
        reply(&mut app, generation, Err(anyhow::anyhow!("boom")));
        assert!(matches!(app.mode, Mode::TagInput { .. }));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("filter name==: boom"), "{s}");
        assert!(s.contains("· q=dev "), "{s}");
    }

    /// No panic below the size gate, nor between it and the detail breakpoint.
    #[tokio::test]
    async fn renders_at_awkward_sizes() {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "in_sync")]))));
        let theme = Theme::detect();
        for (w, h) in [(10, 3), (90, 24), (200, 60)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| draw(f, &mut app, &theme)).unwrap();
        }
    }

    fn screen(app: &mut App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let theme = Theme::detect();
        terminal.draw(|f| draw(f, app, &theme)).unwrap();
        let buf = terminal.backend().buffer();
        (0..h).map(|y| row_text(buf, y) + "\n").collect()
    }

    /// A device-reported status code shows beside its history entry (#216).
    #[tokio::test]
    async fn history_shows_the_status_code() {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "error")]))));
        app.detail_history = vec![
            serde_json::from_value(serde_json::json!({
                "id": 1, "type": "closed", "messages": ["flash failed"],
                "reportedAt": 0, "code": 1234,
            }))
            .unwrap(),
        ];
        let text = screen(&mut app, 200, 60);
        assert!(text.contains("[1234] flash failed"), "{text}");
    }

    /// A device reporting another version than its installed set shows it in
    /// the list and the detail pane (#219); a matching one shows nothing.
    #[tokio::test]
    async fn version_mismatch_shows_in_list_and_detail() {
        let mut app = test_app();
        let mut t = target("a", "in_sync");
        t.version_mismatch = Some(raptor_api_types::VersionMismatch {
            reported: "1.0".into(),
            expected: "2.0".into(),
        });
        app.handle_msg(Msg::Targets(0, Ok(page(vec![t, target("b", "in_sync")]))));
        let text = screen(&mut app, 200, 60);
        assert!(
            text.contains("≠ reports 1.0, installed set is 2.0"),
            "{text}"
        );
        assert_eq!(text.matches("≠ reports 1.0").count(), 2, "{text}");
    }

    /// The rollouts panel shows three rows at 80x24; selecting past them must
    /// scroll, so the rollout `Del` would delete is on screen.
    #[tokio::test]
    async fn rollouts_panel_scrolls_to_the_selection_at_the_minimum_size() {
        use crossterm::event::KeyCode;
        let rollouts = (1..=5).map(|i| rollout(i, &format!("roll{i}"))).collect();
        let mut app = app_with_rollouts(rollouts);
        handle_key(&mut app, key(KeyCode::Tab));
        handle_key(&mut app, key(KeyCode::Char('G')));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("roll5"), "{s}");
        assert!(s.contains("[Del] delete"), "{s}");
        handle_key(&mut app, key(KeyCode::Delete));
        assert!(screen(&mut app, 80, 24).contains("delete rollout 5 (roll5)"));
    }

    /// The picker shows ~14 rows; moving past them used to select a row
    /// that was never drawn.
    #[tokio::test]
    async fn assign_picker_scrolls_to_the_selection() {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "in_sync")]))));
        let sets = (0..30).map(|i| ds(i, &format!("set{i:02}"))).collect();
        app.handle_msg(Msg::DsList("a".into(), Ok(page(sets))));
        for _ in 0..25 {
            handle_key(&mut app, key(crossterm::event::KeyCode::Down));
        }
        assert!(screen(&mut app, 120, 40).contains("set25"));
    }

    fn targets(ids: std::ops::RangeInclusive<u32>) -> Vec<TargetRest> {
        ids.map(|i| target(&format!("dev-{i:03}"), "in_sync"))
            .collect()
    }

    /// The next request `target_server` got.
    async fn next_path(
        msgs: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>,
        paths: &std::sync::mpsc::Receiver<String>,
    ) -> String {
        tokio::time::timeout(std::time::Duration::from_secs(10), msgs.recv())
            .await
            .expect("no request sent");
        paths.try_recv().expect("no request recorded")
    }

    /// The last targets request `target_server` got, once all are answered.
    async fn targets_path(paths: &std::sync::mpsc::Receiver<String>) -> String {
        let answered = async {
            while requests_in_flight() > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), answered)
            .await
            .expect("a request hangs");
        let sent = paths.try_iter().filter(|p| p.contains("/targets?"));
        sent.last().expect("no targets request")
    }

    /// An app holding the first 200 of 250 targets.
    fn app_on_first_page() -> (
        App,
        tokio::sync::mpsc::UnboundedReceiver<Msg>,
        std::sync::mpsc::Receiver<String>,
    ) {
        let (url, paths) = target_server();
        let (mut app, msgs) = app_at(url);
        app.handle_msg(Msg::Targets(0, Ok(PagedList::new(targets(1..=200), 250))));
        (app, msgs, paths)
    }

    /// Only the first 200 targets were ever listed, without a hint of the rest
    /// (#278).
    #[tokio::test]
    async fn reaching_the_last_loaded_target_loads_more() {
        let (mut app, _msgs, paths) = app_on_first_page();
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" Targets (200 of 250) ─"), "{s}");

        type_keys(&mut app, "G");
        assert!(app.loading);
        let in_flight = requests_in_flight();
        type_keys(&mut app, "jjG");
        assert_eq!(requests_in_flight(), in_flight, "one request per page");
        screen(&mut app, 80, 24);
        let offset = app.table.offset();

        app.handle_msg(Msg::Targets(app.targets_gen(), Ok(page(targets(1..=250)))));
        assert_eq!(app.selected_cid().as_deref(), Some("dev-200"));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" Targets (250) ─"), "{s}");
        assert_eq!(app.table.offset(), offset, "the list scrolled: {s}");
        type_keys(&mut app, "j");
        assert_eq!(app.selected_cid().as_deref(), Some("dev-201"));
        type_keys(&mut app, "G");
        assert_eq!(app.selected_cid().as_deref(), Some("dev-250"));
        assert!(!app.loading, "there are no more to load");

        assert_eq!(
            targets_path(&paths).await,
            "/rest/v1/targets?sort=controllerId%3AASC&limit=400"
        );
    }

    #[tokio::test]
    async fn refresh_keeps_the_targets_loaded_so_far() {
        let (mut app, _msgs, paths) = app_on_first_page();
        type_keys(&mut app, "G");
        app.handle_msg(Msg::Targets(app.targets_gen(), Ok(page(targets(1..=250)))));
        targets_path(&paths).await;
        app.fetch_targets();
        let path = targets_path(&paths).await;
        assert!(path.ends_with("&limit=400"), "{path}");

        // A refused filter keeps the rows, so it must keep their number too.
        search(&mut app, "name==");
        let path = targets_path(&paths).await;
        assert!(path.ends_with("&limit=200"), "{path}");
        reply_err(&mut app);
        app.fetch_targets();
        let path = targets_path(&paths).await;
        assert!(path.ends_with("&limit=400"), "{path}");

        // An accepted one starts from one page again.
        app.mode = Mode::Normal;
        search(&mut app, "dev");
        let generation = app.targets_gen();
        reply(&mut app, generation, Ok(targets(1..=200)));
        app.fetch_targets();
        let path = targets_path(&paths).await;
        assert!(path.ends_with("&limit=200"), "{path}");
    }

    fn reply_err(app: &mut App) {
        let generation = app.targets_gen();
        reply(app, generation, Err(anyhow::anyhow!("boom")));
    }

    /// A page that failed to load is asked for again.
    #[tokio::test]
    async fn failed_load_of_more_targets_can_be_repeated() {
        let (mut app, _msgs, _paths) = app_on_first_page();
        type_keys(&mut app, "G");
        reply_err(&mut app);
        assert_eq!(app.targets.len(), 200);
        type_keys(&mut app, "j");
        assert!(app.loading);
    }

    /// Requested newest first, with a hint that there are older ones (#278).
    #[tokio::test]
    async fn rollouts_are_newest_first_and_show_the_total() {
        let (url, paths) = target_server();
        let (mut app, mut msgs) = app_at(url);
        app.fetch_rollouts();
        let path = next_path(&mut msgs, &paths).await;
        assert_eq!(path, "/rest/v1/rollouts?sort=id%3ADESC&limit=50");

        let newest = (11..=60).rev().map(|i| rollout(i, &format!("roll{i}")));
        app.handle_msg(Msg::Rollouts(1, Ok(PagedList::new(newest.collect(), 60))));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" Rollouts (50 of 60) ─"), "{s}");
        assert!(s.contains("roll60"), "{s}");
    }

    fn ds_v(id: i64, version: &str) -> raptor_api_types::DsRest {
        let mut d = ds(id, "fw");
        d.version = version.into();
        d
    }

    /// An open picker showing the newest 200 of 210 sets, `fw:1.11` and up.
    fn app_in_picker() -> (
        App,
        tokio::sync::mpsc::UnboundedReceiver<Msg>,
        std::sync::mpsc::Receiver<String>,
    ) {
        let (url, paths) = target_server();
        let (mut app, msgs) = app_at(url);
        let sets = (11..=210).rev().map(|i| ds_v(i, &format!("1.{i}")));
        let sets = PagedList::new(sets.collect(), 210);
        app.handle_msg(Msg::DsList("dev-1".into(), Ok(sets)));
        (app, msgs, paths)
    }

    /// Makes the filter old enough to send, and ticks.
    fn let_filter_settle(app: &mut App) {
        if let Mode::Assign { search, .. } = &mut app.mode
            && let DsSearch::Edited(at) = search
        {
            *at -= std::time::Duration::from_secs(1);
        }
        app.tick();
    }

    /// A set outside the loaded page could not be found, and a version never
    /// (#278).
    #[tokio::test]
    async fn picker_finds_an_unloaded_set_by_version() {
        use crossterm::event::{Event, KeyCode};
        let (mut app, mut msgs, paths) = app_in_picker();
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" 200 of 210 · type to filter "), "{s}");
        assert!(s.contains("210 fw:1.210"), "{s}");

        type_keys(&mut app, "1.");
        handle_event(&mut app, Event::Paste("7\n".into()));
        app.tick();
        assert_eq!(requests_in_flight(), 0, "sent before the typing stopped");
        let_filter_settle(&mut app);
        app.tick();
        assert_eq!(requests_in_flight(), 1, "one request per edit");
        assert!(screen(&mut app, 80, 24).contains(" searching… · filter: 1.7 "));
        let path = next_path(&mut msgs, &paths).await;
        assert_eq!(
            path,
            "/rest/v1/distributionsets?q=name%3D%3D%27%2A1.7%2A%27%2Cversion%3D%3D%27%2A1.7%2A%27\
             &sort=id%3ADESC&limit=200"
        );

        app.handle_msg(Msg::DsSearch(
            app.ds_search_gen(),
            Ok(page(vec![ds_v(7, "1.7")])),
        ));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains("7 fw:1.7 "), "{s}");
        assert!(s.contains("╰ filter: 1.7 "), "{s}");
        handle_key(&mut app, key(KeyCode::Enter));
        let (status, _) = app.status.as_ref().unwrap();
        assert_eq!(status, "assigning fw:1.7 to dev-1…");
    }

    /// Only the reply to the filter on screen counts, and only in the picker
    /// that asked for it.
    #[tokio::test]
    async fn late_picker_replies_are_dropped() {
        use crossterm::event::KeyCode;
        let shown = |app: &App| match &app.mode {
            Mode::Assign { items, .. } => items.len(),
            _ => panic!("the picker closed"),
        };
        let one = || Ok(page(vec![ds_v(7, "1.7")]));
        let (mut app, _msgs, _paths) = app_in_picker();
        type_keys(&mut app, "1");
        let_filter_settle(&mut app);
        let first = app.ds_search_gen();

        // Typing on already makes the earlier reply stale.
        type_keys(&mut app, ".");
        app.handle_msg(Msg::DsSearch(first, one()));
        let_filter_settle(&mut app);
        app.handle_msg(Msg::DsSearch(first, one()));
        app.handle_msg(Msg::DsSearch(first, Err(anyhow::anyhow!("boom"))));
        assert_eq!(shown(&app), 200);
        assert!(screen(&mut app, 80, 24).contains("searching…"));

        let second = app.ds_search_gen();
        handle_key(&mut app, key(KeyCode::Esc));
        app.handle_msg(Msg::DsSearch(second, one()));
        assert!(matches!(app.mode, Mode::Normal), "it must not reopen");
        let sets = vec![ds(1, "a"), ds(2, "b")];
        app.handle_msg(Msg::DsList("dev-2".into(), Ok(page(sets))));
        app.handle_msg(Msg::DsSearch(second, one()));
        assert_eq!(shown(&app), 2);
    }

    /// Enter assigns at once, so a reply must not put another set under it.
    #[tokio::test]
    async fn picker_reply_keeps_the_highlighted_set() {
        use crossterm::event::KeyCode;
        let (mut app, _msgs, _paths) = app_in_picker();
        type_keys(&mut app, "1.2");
        handle_key(&mut app, key(KeyCode::Down));
        assert!(matches!(&app.mode, Mode::Assign { list, .. } if list.selected() == Some(1)));
        let_filter_settle(&mut app);
        let sets = [211, 210, 209, 208].map(|i| ds_v(i, &format!("1.{i}")));
        app.handle_msg(Msg::DsSearch(app.ds_search_gen(), Ok(page(sets.into()))));
        handle_key(&mut app, key(KeyCode::Enter));
        let (status, _) = app.status.as_ref().unwrap();
        assert_eq!(status, "assigning fw:1.209 to dev-1…");
    }

    /// After a failed search the rows are only those loaded earlier; the
    /// picker must not pass them off as all there is.
    #[tokio::test]
    async fn failed_picker_search_says_so() {
        let (mut app, _msgs, _paths) = app_in_picker();
        type_keys(&mut app, "1.7");
        let_filter_settle(&mut app);
        let r = Err(anyhow::anyhow!("boom"));
        app.handle_msg(Msg::DsSearch(app.ds_search_gen(), r));
        let s = screen(&mut app, 80, 24);
        assert!(s.contains(" search failed · filter: 1.7 "), "{s}");
        assert!(s.contains("distribution sets: boom"), "{s}");
    }

    #[test]
    fn ages_read_as_relative_time() {
        let now = 10_000_000;
        assert_eq!(ago(now + 5_000, now), "now");
        assert_eq!(ago(now - 42_000, now), "42s ago");
        assert_eq!(ago(now - 3 * 3_600_000, now), "3h ago");
    }

    #[tokio::test]
    async fn detail_failure_for_another_target_is_not_an_error() {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "in_sync")]))));
        app.handle_msg(Msg::Detail("gone".into(), Err(anyhow::anyhow!("boom"))));
        assert!(app.errors.is_empty());
    }

    #[tokio::test]
    async fn esc_does_not_quit_and_footer_follows_the_mode() {
        let mut app = test_app();
        app.handle_msg(Msg::Targets(0, Ok(page(vec![target("a", "in_sync")]))));
        handle_key(&mut app, key(crossterm::event::KeyCode::Esc));
        assert!(!app.should_quit);
        handle_key(&mut app, key(crossterm::event::KeyCode::Char('/')));
        assert!(screen(&mut app, 120, 40).contains("[Enter] apply"));
    }

    fn row_text(buf: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    /// The reason the targets panel is a `Table` and not a `List` of padded
    /// strings: a controller ID wider than its column used to push that row's
    /// remaining cells right, breaking alignment for that row only.
    #[tokio::test]
    async fn long_controller_id_does_not_shift_the_status_column() {
        let mut app = test_app();
        app.targets = vec![
            target("short", "in_sync"),
            target("a-controller-id-far-wider-than-its-column", "error"),
        ];

        let mut terminal = Terminal::new(TestBackend::new(50, 6)).unwrap();
        let theme = Theme::detect();
        terminal
            .draw(|f| draw_targets(f, &mut app, &theme, f.area()))
            .unwrap();
        let buf = terminal.backend().buffer();

        // Row 0 is the top border, row 1 the header, rows 2-3 the targets.
        let short_row = row_text(buf, 2);
        let long_row = row_text(buf, 3);
        assert_eq!(
            short_row.find("in sync").expect("formatted status"),
            long_row.find("error").expect("error status"),
            "status column moved:\n{short_row}\n{long_row}"
        );
        assert!(
            !long_row.contains("far-wider-than-its-column"),
            "over-long ID should be truncated to its column: {long_row}"
        );
    }

    #[test]
    fn confirm_sizes_to_display_width() {
        // 40 wide chars: 80 columns, 120 bytes.
        let text = "设".repeat(40);
        let mut terminal = Terminal::new(TestBackend::new(200, 5)).unwrap();
        let theme = Theme::detect();
        terminal
            .draw(|f| draw_confirm(f, &theme, f.area(), &text))
            .unwrap();
        let top = row_text(terminal.backend().buffer(), 1);
        assert_eq!(top.trim().chars().count(), 84, "{top}");
    }
}
