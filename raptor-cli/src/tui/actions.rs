//! Keybindings and the mutations they trigger (assign / cancel / force /
//! tag / delete a set / control a rollout), including the inline confirmation
//! state machine for the actions that need one (tui-design skill §3, "Dialogs
//! & Confirmation").

use super::app::{App, Focus, Mode, Msg, RolloutAction};
use super::osc52;
use crate::api;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use raptor_api_types::DsAssignment;

pub fn handle_key(app: &mut App, key: KeyEvent) {
    // A chord is a command in the operator's fingers, not text.
    if matches!(key.code, KeyCode::Char(_)) && is_chord(key) && text_input(&mut app.mode).is_some()
    {
        return;
    }
    match &mut app.mode {
        Mode::Normal => handle_normal(app, key),
        Mode::Search { .. } => handle_search(app, key),
        Mode::Assign { .. } => handle_assign(app, key),
        Mode::TagInput { .. } => handle_tag_input(app, key),
        Mode::Remark { .. } => handle_remark(app, key),
        Mode::ConfirmCancel { .. }
        | Mode::ConfirmForce { .. }
        | Mode::ConfirmDeleteDs { .. }
        | Mode::ConfirmDeleteRollout { .. }
        | Mode::ConfirmRollout { .. } => handle_confirm(app, key),
        Mode::Help => app.mode = Mode::Normal,
    }
}

/// Puts pasted text in the open input, or drops it if there is none. Newlines
/// and other control characters are left out: the inputs are single-line.
pub fn handle_paste(app: &mut App, text: &str) {
    let Some(input) = text_input(&mut app.mode) else {
        return;
    };
    input.extend(text.chars().filter(|c| !c.is_control()));
    if let Mode::Assign { list, .. } = &mut app.mode {
        list.select_first();
    }
}

/// The text being typed in this mode, if it takes any.
fn text_input(mode: &mut Mode) -> Option<&mut String> {
    match mode {
        Mode::Search { input, .. } | Mode::TagInput { input, .. } | Mode::Remark { input, .. } => {
            Some(input)
        }
        Mode::Assign { filter, .. } => Some(filter),
        Mode::Normal
        | Mode::ConfirmCancel { .. }
        | Mode::ConfirmForce { .. }
        | Mode::ConfirmDeleteDs { .. }
        | Mode::ConfirmDeleteRollout { .. }
        | Mode::ConfirmRollout { .. }
        | Mode::Help => None,
    }
}

fn is_chord(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

fn handle_normal(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Char('q') => app.should_quit = true,
        KeyCode::Char('r') => app.refresh_all(),
        KeyCode::Char('?') => app.mode = Mode::Help,
        KeyCode::Tab => app.toggle_focus(),
        _ => match app.focus {
            Focus::Targets => handle_targets(app, key),
            Focus::Rollouts => handle_rollouts(app, key),
        },
    }
}

fn handle_rollouts(app: &mut App, key: KeyEvent) {
    let row = app.rollout_list.selected();
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => app.select_rollout(row.map_or(0, |i| i + 1)),
        KeyCode::Up | KeyCode::Char('k') => app.select_rollout(row.unwrap_or(0).saturating_sub(1)),
        KeyCode::Char('g') => app.select_rollout(0),
        KeyCode::Char('G') => app.select_rollout(usize::MAX),
        KeyCode::Delete => match app.selected_rollout() {
            Some(r) => {
                app.mode = Mode::ConfirmDeleteRollout {
                    id: r.id,
                    name: r.name.clone(),
                }
            }
            None => app.set_status("no rollout selected"),
        },
        KeyCode::Char(c) if !is_chord(key) => act_on_rollout(app, c),
        _ => {}
    }
}

/// Does nothing for a key the rollout's state doesn't allow, or a repeat of an
/// action whose result isn't on screen yet.
fn act_on_rollout(app: &mut App, c: char) {
    let Some(r) = app.selected_rollout() else {
        return;
    };
    let allowed = RolloutAction::allowed(&r.status);
    let Some(&action) = allowed.iter().find(|a| a.key() == c) else {
        return;
    };
    let (id, name) = (r.id, r.name.clone());
    if app.rollout_action_pending(id, action) {
        return;
    }
    match action {
        RolloutAction::Approve | RolloutAction::Deny => {
            app.mode = Mode::Remark {
                action,
                id,
                name,
                input: String::new(),
            }
        }
        RolloutAction::Start | RolloutAction::Stop => {
            app.mode = Mode::ConfirmRollout {
                action,
                id,
                name,
                remark: String::new(),
            }
        }
        // No prompt: pausing has to be quick, and each undoes the other.
        RolloutAction::Pause | RolloutAction::Resume => {
            spawn_rollout_action(app, action, id, name, String::new());
        }
    }
}

fn handle_targets(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => app.select_next(),
        KeyCode::Up | KeyCode::Char('k') => app.select_prev(),
        KeyCode::Char('g') => app.select_first(),
        KeyCode::Char('G') => app.select_last(),
        KeyCode::Char('y') => yank_selected(app),
        KeyCode::Char('/') => {
            app.mode = Mode::Search {
                input: String::new(),
                error: None,
            }
        }
        KeyCode::Char('a') => {
            if let Some(cid) = app.selected_cid() {
                app.set_status("loading distribution sets…");
                app.fetch_ds_list(cid);
            }
        }
        KeyCode::Char('t') => {
            if let Some(cid) = app.selected_cid() {
                app.mode = Mode::TagInput {
                    cid,
                    input: String::new(),
                };
            }
        }
        KeyCode::Char('c') => match pending_action(app) {
            Some((cid, aid)) => app.mode = Mode::ConfirmCancel { cid, aid },
            None => app.set_status("no active action to cancel"),
        },
        KeyCode::Char('f') => match pending_action(app) {
            Some((cid, aid)) => app.mode = Mode::ConfirmForce { cid, aid },
            None => app.set_status("no active action to force"),
        },
        _ => {}
    }
}

fn pending_action(app: &App) -> Option<(String, i64)> {
    let aid = app
        .detail_actions
        .iter()
        .find(|a| a.status == "pending")?
        .id;
    Some((app.selected_cid()?, aid))
}

/// `y` confirms, `n`/`Esc` cancel, anything else is swallowed so a stray key
/// neither fires nor silently dismisses the prompt.
fn handle_confirm(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Char('y') if !is_chord(key) => {
            match std::mem::replace(&mut app.mode, Mode::Normal) {
                Mode::ConfirmCancel { cid, aid } => spawn_cancel(app, cid, aid),
                Mode::ConfirmForce { cid, aid } => spawn_force(app, cid, aid),
                Mode::ConfirmDeleteDs { id, label } => spawn_delete_ds(app, id, label),
                Mode::ConfirmDeleteRollout { id, name } => spawn_delete_rollout(app, id, name),
                Mode::ConfirmRollout {
                    action,
                    id,
                    name,
                    remark,
                } => spawn_rollout_action(app, action, id, name, remark),
                _ => {}
            }
        }
        KeyCode::Char('n') | KeyCode::Esc => app.mode = Mode::Normal,
        _ => {}
    }
}

/// Yanks the controller ID — the one string an operator retypes constantly,
/// into `raptorctl target show`, a `q=` filter, or a ticket.
fn yank_selected(app: &mut App) {
    let Some(cid) = app.selected_cid() else {
        return;
    };
    match osc52::copy(&cid) {
        Ok(()) => app.set_status(format!("copied {cid}")),
        Err(e) => app.set_status(format!("copy failed: {e}")),
    }
}

fn handle_search(app: &mut App, key: KeyEvent) {
    let Mode::Search { input, .. } = &mut app.mode else {
        return;
    };
    match key.code {
        KeyCode::Esc => app.mode = Mode::Normal,
        KeyCode::Enter => {
            let input = std::mem::take(input);
            app.mode = Mode::Normal;
            app.search(input);
        }
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char(c) => input.push(c),
        _ => {}
    }
}

fn handle_tag_input(app: &mut App, key: KeyEvent) {
    let Mode::TagInput { cid, input } = &mut app.mode else {
        return;
    };
    match key.code {
        KeyCode::Esc => app.mode = Mode::Normal,
        KeyCode::Enter => {
            let (cid, tag) = (cid.clone(), input.clone());
            app.mode = Mode::Normal;
            if !tag.is_empty() {
                spawn_tag(app, cid, tag);
            }
        }
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char(c) => input.push(c),
        _ => {}
    }
}

fn handle_remark(app: &mut App, key: KeyEvent) {
    let Mode::Remark {
        action,
        id,
        name,
        input,
    } = &mut app.mode
    else {
        return;
    };
    match key.code {
        KeyCode::Esc => app.mode = Mode::Normal,
        KeyCode::Enter => {
            let (action, id) = (*action, *id);
            let (name, remark) = (std::mem::take(name), std::mem::take(input));
            // Denying is terminal, so it asks once more; approving only
            // releases the rollout to `ready`.
            if action == RolloutAction::Deny {
                app.mode = Mode::ConfirmRollout {
                    action,
                    id,
                    name,
                    remark,
                };
            } else {
                app.mode = Mode::Normal;
                spawn_rollout_action(app, action, id, name, remark);
            }
        }
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char(c) => input.push(c),
        _ => {}
    }
}

fn handle_assign(app: &mut App, key: KeyEvent) {
    let Mode::Assign {
        cid,
        action_type,
        filter,
        items,
        list,
    } = &mut app.mode
    else {
        return;
    };
    let filtered: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, d)| {
            filter.is_empty() || d.name.to_lowercase().contains(&filter.to_lowercase())
        })
        .map(|(i, _)| i)
        .collect();
    match key.code {
        KeyCode::Esc => app.mode = Mode::Normal,
        KeyCode::Down => {
            let next = list.selected().map_or(0, |i| i + 1);
            list.select(Some(next.min(filtered.len().saturating_sub(1))));
        }
        KeyCode::Up => list.select(Some(list.selected().unwrap_or(0).saturating_sub(1))),
        KeyCode::Backspace => {
            filter.pop();
            list.select_first();
        }
        KeyCode::Char(c) => {
            filter.push(c);
            list.select_first();
        }
        // `timeforced` needs a date, which the picker can't take.
        KeyCode::Tab => {
            *action_type = match *action_type {
                "forced" => "soft",
                "soft" => "downloadonly",
                _ => "forced",
            };
        }
        // Letters filter, so delete gets a key that can't be typed into it.
        KeyCode::Delete => {
            if let Some(&idx) = list.selected().and_then(|i| filtered.get(i)) {
                let ds = &items[idx];
                app.mode = Mode::ConfirmDeleteDs {
                    id: ds.id,
                    label: format!("{}:{}", ds.name, ds.version),
                };
            }
        }
        KeyCode::Enter => {
            if let Some(&idx) = list.selected().and_then(|i| filtered.get(i)) {
                let ds = &items[idx];
                let (cid, ds_id, action_type) = (cid.clone(), ds.id, *action_type);
                let label = format!("{}:{}", ds.name, ds.version);
                app.mode = Mode::Normal;
                app.set_status(format!("assigning {label} to {cid}…"));
                spawn_assign(app, cid, ds_id, action_type);
            }
        }
        _ => {}
    }
}

fn spawn_assign(app: &App, cid: String, ds_id: i64, action_type: &str) {
    let client = app.client.clone();
    let body = DsAssignment {
        id: ds_id,
        assign_type: Some(action_type.into()),
        forcetime: None,
        maintenance_window: None,
        external_ref: None,
    };
    app.spawn(
        async move {
            let res = api::actions::assign(&client, &cid, &body).await?;
            Ok(format!(
                "assigned {} (already assigned {})",
                res.assigned, res.already_assigned
            ))
        },
        Msg::Done,
    );
}

fn spawn_cancel(app: &App, cid: String, action_id: i64) {
    let client = app.client.clone();
    app.spawn(
        async move {
            api::actions::cancel(&client, &cid, action_id, false).await?;
            Ok(format!("cancelled action {action_id} on {cid}"))
        },
        Msg::Done,
    );
}

fn spawn_force(app: &App, cid: String, action_id: i64) {
    let client = app.client.clone();
    app.spawn(
        async move {
            api::actions::force(&client, &cid, action_id).await?;
            Ok(format!("forced action {action_id} on {cid}"))
        },
        Msg::Done,
    );
}

fn spawn_delete_ds(app: &App, id: i64, label: String) {
    let client = app.client.clone();
    app.spawn(
        async move {
            api::distribution_sets::delete(&client, id).await?;
            Ok(format!("deleted distribution set {id} ({label})"))
        },
        Msg::Done,
    );
}

fn spawn_delete_rollout(app: &App, id: i64, name: String) {
    let client = app.client.clone();
    app.spawn(
        async move {
            api::rollouts::delete(&client, id).await?;
            Ok(format!("deleted rollout {id} ({name})"))
        },
        Msg::Done,
    );
}

/// An empty `remark` is left out, as in the console.
fn spawn_rollout_action(
    app: &mut App,
    action: RolloutAction,
    id: i64,
    name: String,
    remark: String,
) {
    app.begin_rollout_action(id, action);
    app.set_status(format!("{} rollout {id} ({name})…", action.doing()));
    let client = app.client.clone();
    app.spawn(
        async move {
            match action {
                RolloutAction::Approve | RolloutAction::Deny => {
                    let remark = Some(remark.trim()).filter(|r| !r.is_empty());
                    let approve = action == RolloutAction::Approve;
                    api::rollouts::decide(&client, id, approve, remark).await?;
                }
                _ => api::rollouts::lifecycle(&client, id, action.verb()).await?,
            }
            Ok(format!("{} rollout {id} ({name})", action.done()))
        },
        move |r| Msg::RolloutDone(id, action, r),
    );
}

fn spawn_tag(app: &App, cid: String, tag: String) {
    let client = app.client.clone();
    app.spawn(
        async move {
            let id = api::tags::find_id(&client, api::tags::Kind::Target, &tag).await?;
            api::tags::assign(&client, api::tags::Kind::Target, id, &cid).await?;
            Ok(format!("tagged {cid} with {tag}"))
        },
        Msg::Done,
    );
}
