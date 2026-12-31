//! TUI application state and the async result channel. Every network call
//! runs on a spawned tokio task; the draw loop only ever reads state that
//! task results have already written via [`Msg`] — it never awaits a
//! request itself (tui-design skill: "async everything").

use crate::api;
use crate::client::Client;
use anyhow::{Result, anyhow};
use raptor_api_types::{
    ActionRest, ActionStatusRest, DsRest, RolloutRest, SystemStatistics, TargetRest,
};
use ratatui::widgets::{ListState, TableState};
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// A hung server must surface as an error, not an endless spinner with a new
/// stuck request piling up on every refresh tick.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

pub enum Msg {
    /// Tagged with the request generation: an auto-refresh still in flight
    /// when a new filter is applied must not overwrite the filtered result.
    Targets(u64, Result<Vec<TargetRest>>),
    Detail(String, Result<(Vec<ActionRest>, Vec<ActionStatusRest>)>),
    /// Tagged like `Targets`: a list requested before an action must not
    /// replace the one fetched after it.
    Rollouts(u64, Result<Vec<RolloutRest>>),
    Stats(Result<SystemStatistics>),
    DsList(String, Result<Vec<DsRest>>),
    Done(Result<String>),
    /// `Done` for an action on the rollout with this id.
    RolloutDone(i64, RolloutAction, Result<String>),
}

/// Which left-column panel the movement and `Del` keys act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Targets,
    Rollouts,
}

/// What the operator can do to a rollout besides deleting it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RolloutAction {
    Approve,
    Deny,
    Start,
    Pause,
    Resume,
    Stop,
}

impl RolloutAction {
    /// The console's rules (`raptor-ui/src/pages/rollout_detail.rs`). The
    /// server also stops rollouts that never ran; neither client offers that.
    pub fn allowed(status: &str) -> &'static [Self] {
        match status {
            "waiting_for_approval" => &[Self::Approve, Self::Deny],
            "ready" => &[Self::Start],
            "running" => &[Self::Pause, Self::Stop],
            "paused" => &[Self::Resume, Self::Stop],
            _ => &[],
        }
    }

    /// Pause and resume have separate keys: with a toggle, a refresh just
    /// before the keypress could turn one into the other.
    pub fn key(self) -> char {
        match self {
            Self::Approve => 'a',
            Self::Deny => 'd',
            Self::Start => 's',
            Self::Pause => 'p',
            Self::Resume => 'u',
            Self::Stop => 'x',
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Approve => "[a]pprove",
            Self::Deny => "[d]eny",
            Self::Start => "[s]tart",
            Self::Pause => "[p]ause",
            Self::Resume => "[u] resume",
            Self::Stop => "[x] stop",
        }
    }

    /// The word in prompts, and the endpoint's last path segment.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Deny => "deny",
            Self::Start => "start",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Stop => "stop",
        }
    }

    /// The status while the request is out.
    pub fn doing(self) -> &'static str {
        match self {
            Self::Approve => "approving",
            Self::Deny => "denying",
            Self::Start => "starting",
            Self::Pause => "pausing",
            Self::Resume => "resuming",
            // `stopping` is what a stop the server accepted reads.
            Self::Stop => "requesting stop of",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Deny => "denied",
            Self::Start => "started",
            Self::Pause => "paused",
            Self::Resume => "resumed",
            // It stays `stopping` until its devices acknowledge the cancel.
            Self::Stop => "stopping",
        }
    }
}

/// Modes that act on a target or rollout carry its ID, captured when the mode
/// opened: a refresh while the prompt is up can drop or reorder rows, and the
/// action must still land on the one the operator chose.
pub enum Mode {
    Normal,
    Search {
        input: String,
        /// Why the server refused `input`, when the prompt reopened on it.
        error: Option<String>,
    },
    Assign {
        cid: String,
        /// Wire name of the action type Enter sends.
        action_type: &'static str,
        filter: String,
        items: Vec<DsRest>,
        /// Indexes the filtered list; kept across frames for its scroll offset.
        list: ListState,
    },
    TagInput {
        cid: String,
        input: String,
    },
    ConfirmCancel {
        cid: String,
        aid: i64,
    },
    ConfirmForce {
        cid: String,
        aid: i64,
    },
    /// `label` is `name:version`, captured with the id so the prompt names
    /// the set the operator highlighted.
    ConfirmDeleteDs {
        id: i64,
        label: String,
    },
    ConfirmDeleteRollout {
        id: i64,
        name: String,
    },
    /// Optional remark for an approve or deny.
    Remark {
        action: RolloutAction,
        id: i64,
        name: String,
        input: String,
    },
    ConfirmRollout {
        action: RolloutAction,
        id: i64,
        name: String,
        remark: String,
    },
    Help,
}

pub struct App {
    pub client: Arc<Client>,
    pub tx: UnboundedSender<Msg>,

    pub targets: Vec<TargetRest>,
    /// Kept across frames: it holds the scroll offset as well as the selection.
    pub table: TableState,
    /// The filter `targets` was fetched with, as typed.
    pub query: Option<String>,
    /// A filter whose reply is still out (empty clears it). It becomes `query`
    /// only with its rows, so the title never names a filter they don't match.
    pending_query: Option<String>,
    targets_gen: u64,

    pub detail_actions: Vec<ActionRest>,
    pub detail_history: Vec<ActionStatusRest>,
    pub rollouts: Vec<RolloutRest>,
    /// Kept across frames for the scroll offset, like `table`.
    pub rollout_list: ListState,
    rollouts_gen: u64,
    /// The request the last handled rollouts reply answered.
    rollouts_seen: u64,
    /// Actions whose repeats are ignored: `None` until the reply, then the
    /// rollouts request that will show the result.
    rollout_actions: HashMap<(i64, RolloutAction), Option<u64>>,
    pub stats: Option<SystemStatistics>,

    pub focus: Focus,
    pub mode: Mode,
    pub status: Option<(String, Instant)>,
    /// Latest failure per fetch, until that fetch next succeeds — a transient
    /// status line would expire and leave stale data looking current.
    pub errors: BTreeMap<&'static str, String>,
    pub loading: bool,
    pub should_quit: bool,

    pub refresh: Duration,
    pub last_refresh: Instant,
}

impl App {
    pub fn new(client: Client, refresh_secs: u64) -> (Self, UnboundedReceiver<Msg>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = Self {
            client: Arc::new(client),
            tx,
            targets: Vec::new(),
            table: TableState::default(),
            query: None,
            pending_query: None,
            targets_gen: 0,
            detail_actions: Vec::new(),
            detail_history: Vec::new(),
            rollouts: Vec::new(),
            rollout_list: ListState::default(),
            rollouts_gen: 0,
            rollouts_seen: 0,
            rollout_actions: HashMap::new(),
            stats: None,
            focus: Focus::Targets,
            mode: Mode::Normal,
            status: None,
            errors: BTreeMap::new(),
            loading: false,
            should_quit: false,
            refresh: Duration::from_secs(refresh_secs),
            last_refresh: Instant::now() - Duration::from_secs(3600),
        };
        (app, rx)
    }

    pub fn selected_target(&self) -> Option<&TargetRest> {
        self.table.selected().and_then(|i| self.targets.get(i))
    }

    #[cfg(test)]
    pub fn targets_gen(&self) -> u64 {
        self.targets_gen
    }

    #[cfg(test)]
    pub fn rollouts_gen(&self) -> u64 {
        self.rollouts_gen
    }

    pub fn selected_cid(&self) -> Option<String> {
        self.selected_target().map(|t| t.controller_id.clone())
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    pub fn tick(&mut self) {
        if let Some((_, at)) = &self.status
            && at.elapsed() > Duration::from_secs(4)
        {
            self.status = None;
        }
        let due = self.refresh > Duration::ZERO && self.last_refresh.elapsed() >= self.refresh;
        // Skip while the last refresh is still out; the timeout bounds the wait.
        if due && !self.loading {
            self.refresh_all();
        }
    }

    pub fn refresh_all(&mut self) {
        self.last_refresh = Instant::now();
        self.fetch_targets();
        self.fetch_rollouts();
        self.fetch_stats();
        if let Some(cid) = self.selected_cid() {
            self.fetch_detail(cid);
        }
    }

    /// Runs `fut` off the loop under [`REQUEST_TIMEOUT`] and posts its result
    /// back through `wrap`. A send error means the UI is gone; nothing to do.
    pub fn spawn<T, F>(&self, fut: F, wrap: impl FnOnce(Result<T>) -> Msg + Send + 'static)
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = tokio::time::timeout(REQUEST_TIMEOUT, fut)
                .await
                .unwrap_or_else(|_| Err(anyhow!("timed out after {}s", REQUEST_TIMEOUT.as_secs())));
            let _ = tx.send(wrap(r));
        });
    }

    pub fn search(&mut self, input: String) {
        self.pending_query = Some(input);
        self.fetch_targets();
    }

    /// Sends the pending filter if there is one, so a refresh that supersedes
    /// its request doesn't lose it.
    pub fn fetch_targets(&mut self) {
        self.loading = true;
        self.targets_gen += 1;
        let generation = self.targets_gen;
        let client = self.client.clone();
        let args = api::ListArgs {
            q: self
                .pending_query
                .as_ref()
                .or(self.query.as_ref())
                .and_then(|text| target_fiql(text)),
            sort: None,
            limit: Some(200),
            offset: None,
        };
        self.spawn(
            async move { Ok(api::targets::list(&client, &args).await?.content) },
            move |r| Msg::Targets(generation, r),
        );
    }

    pub fn fetch_rollouts(&mut self) {
        self.rollouts_gen += 1;
        let generation = self.rollouts_gen;
        let client = self.client.clone();
        self.spawn(
            async move { api::rollouts::list(&client).await },
            move |r| Msg::Rollouts(generation, r),
        );
    }

    pub fn fetch_stats(&self) {
        let client = self.client.clone();
        self.spawn(
            async move { api::system::statistics(&client).await },
            Msg::Stats,
        );
    }

    pub fn fetch_detail(&self, cid: String) {
        let client = self.client.clone();
        let tag = cid.clone();
        self.spawn(
            async move {
                let actions =
                    api::actions::list_for_target(&client, &cid, &api::ListArgs::default())
                        .await?
                        .content;
                let history = if let Some(a) = actions.first() {
                    api::actions::status_history(&client, &cid, a.id).await?
                } else {
                    Vec::new()
                };
                Ok((actions, history))
            },
            move |r| Msg::Detail(tag, r),
        );
    }

    pub fn fetch_ds_list(&self, cid: String) {
        let client = self.client.clone();
        let args = api::ListArgs {
            limit: Some(200),
            ..Default::default()
        };
        self.spawn(
            async move { Ok(api::distribution_sets::list(&client, &args).await?.content) },
            move |r| Msg::DsList(cid, r),
        );
    }

    fn record<T>(&mut self, source: &'static str, r: Result<T>) -> Option<T> {
        match r {
            Ok(v) => {
                self.errors.remove(source);
                Some(v)
            }
            Err(e) => {
                self.errors.insert(source, e.to_string());
                None
            }
        }
    }

    pub fn handle_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Targets(generation, _) if generation != self.targets_gen => {}
            Msg::Targets(_, r) => {
                self.loading = false;
                match (self.pending_query.take(), r) {
                    // The rows on screen still match `query`, so not stale.
                    (Some(input), Err(e)) => self.reject_search(input, e.to_string()),
                    (pending, r) => {
                        if let Some(rows) = self.record("targets", r) {
                            if let Some(input) = pending {
                                self.query = (!input.trim().is_empty()).then_some(input);
                            }
                            self.set_targets(rows);
                        }
                    }
                }
            }
            // A reply for a row already moved off must not set or clear the error.
            Msg::Detail(cid, _) if self.selected_cid().as_ref() != Some(&cid) => {}
            Msg::Detail(_, r) => {
                if let Some((actions, history)) = self.record("detail", r) {
                    self.detail_actions = actions;
                    self.detail_history = history;
                }
            }
            // Unlike targets, any reply newer than the last is taken: waiting
            // for the latest would starve the list when refreshes outpace the
            // server.
            Msg::Rollouts(generation, _) if generation < self.rollouts_seen => {}
            Msg::Rollouts(generation, r) => {
                self.rollouts_seen = generation;
                if let Some(r) = self.record("rollouts", r) {
                    self.rollout_actions
                        .retain(|_, refetch| refetch.is_none_or(|g| generation < g));
                    self.set_rollouts(r);
                }
            }
            Msg::Stats(r) => {
                if let Some(s) = self.record("stats", r) {
                    self.stats = Some(s);
                }
            }
            Msg::DsList(cid, Ok(items)) => {
                // The operator may have opened another prompt meanwhile.
                if matches!(self.mode, Mode::Normal) {
                    self.mode = Mode::Assign {
                        cid,
                        action_type: "forced",
                        filter: String::new(),
                        items,
                        list: ListState::default().with_selected(Some(0)),
                    };
                }
            }
            Msg::DsList(_, Err(e)) => self.set_status(format!("distribution sets: {e}")),
            Msg::Done(Ok(msg)) => {
                self.set_status(msg);
                self.refresh_all();
            }
            Msg::Done(Err(e)) => {
                self.set_status(format!("error: {e}"));
                // A refusal often means the rollout's state moved on, and the
                // footer offers actions by state.
                self.fetch_rollouts();
            }
            Msg::RolloutDone(id, action, r) => {
                let ok = r.is_ok();
                self.handle_msg(Msg::Done(r));
                if ok {
                    // Until that refetch lands, the old state still offers it.
                    self.rollout_actions
                        .insert((id, action), Some(self.rollouts_gen));
                } else {
                    self.rollout_actions.remove(&(id, action));
                }
            }
        }
    }

    pub fn begin_rollout_action(&mut self, id: i64, action: RolloutAction) {
        self.rollout_actions.insert((id, action), None);
    }

    /// Whether `action` was sent and its result is not on screen yet.
    pub fn rollout_action_pending(&self, id: i64, action: RolloutAction) -> bool {
        self.rollout_actions.contains_key(&(id, action))
    }

    fn reject_search(&mut self, input: String, error: String) {
        // The operator may have opened another prompt meanwhile.
        if matches!(self.mode, Mode::Normal) {
            self.mode = Mode::Search {
                input,
                error: Some(error),
            };
        } else {
            self.set_status(format!("filter {input}: {error}"));
        }
    }

    /// Keeps the selection on the same target across a refresh; if it is
    /// gone, stays on the same row rather than jumping to the top.
    fn set_targets(&mut self, rows: Vec<TargetRest>) {
        let before = self.selected_cid();
        let row = self.table.selected().unwrap_or(0);
        self.targets = rows;
        let row = before
            .as_ref()
            .and_then(|cid| self.targets.iter().position(|t| &t.controller_id == cid))
            .unwrap_or(row);
        self.select(row);
        if self.selected_cid() != before {
            self.on_selection_changed();
        }
    }

    pub fn selected_rollout(&self) -> Option<&RolloutRest> {
        self.rollout_list
            .selected()
            .and_then(|i| self.rollouts.get(i))
    }

    /// Keeps the selection on the same rollout by id, as `set_targets` does,
    /// so `Del` never lands on a rollout that moved under the cursor.
    fn set_rollouts(&mut self, rows: Vec<RolloutRest>) {
        let before = self.selected_rollout().map(|r| r.id);
        let row = self.rollout_list.selected().unwrap_or(0);
        self.rollouts = rows;
        let row = before
            .and_then(|id| self.rollouts.iter().position(|r| r.id == id))
            .unwrap_or(row);
        self.select_rollout(row);
    }

    pub fn select_rollout(&mut self, row: usize) {
        let row = (!self.rollouts.is_empty()).then(|| row.min(self.rollouts.len() - 1));
        self.rollout_list.select(row);
    }

    pub fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            Focus::Targets => Focus::Rollouts,
            Focus::Rollouts => Focus::Targets,
        };
    }

    fn select(&mut self, row: usize) {
        let row = (!self.targets.is_empty()).then(|| row.min(self.targets.len() - 1));
        self.table.select(row);
    }

    pub fn select_next(&mut self) {
        self.move_to(self.table.selected().map_or(0, |i| i + 1));
    }

    pub fn select_prev(&mut self) {
        self.move_to(self.table.selected().unwrap_or(0).saturating_sub(1));
    }

    pub fn select_first(&mut self) {
        self.move_to(0);
    }

    pub fn select_last(&mut self) {
        self.move_to(usize::MAX);
    }

    fn move_to(&mut self, row: usize) {
        let before = self.table.selected();
        self.select(row);
        if self.table.selected() != before {
            self.on_selection_changed();
        }
    }

    fn on_selection_changed(&mut self) {
        self.detail_actions.clear();
        self.detail_history.clear();
        if let Some(cid) = self.selected_cid() {
            self.fetch_detail(cid);
        }
    }
}

/// The FIQL for what was typed in the filter prompt. Text without a FIQL
/// operator is a contains match on name and controller ID, as in the console;
/// it is quoted so that spaces and FIQL punctuation don't end the value.
fn target_fiql(text: &str) -> Option<String> {
    // `==`, `!=` or `=word=`. An unknown word counts too: the server names the
    // error, where a contains match would just find nothing.
    let has_operator = text.contains("!=")
        || text.match_indices('=').any(|(i, _)| {
            text[i + 1..]
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .starts_with('=')
        });
    if has_operator {
        return Some(text.into());
    }
    let term = text.trim().replace('\\', r"\\").replace('\'', r"\'");
    (!term.is_empty()).then(|| format!("name=='*{term}*',controllerId=='*{term}*'"))
}

#[cfg(test)]
mod tests {
    use super::target_fiql;

    #[test]
    fn plain_text_becomes_a_contains_match_and_fiql_is_kept() {
        assert_eq!(
            target_fiql(" dev-042 ").as_deref(),
            Some("name=='*dev-042*',controllerId=='*dev-042*'")
        );
        assert_eq!(
            target_fiql(r"a, b's\c=d").as_deref(),
            Some(r"name=='*a, b\'s\\c=d*',controllerId=='*a, b\'s\\c=d*'")
        );
        for fiql in [
            "name==a*",
            "tag!=beta",
            "group=in=(a,b)",
            "name=zz=1",
            "name==",
        ] {
            assert_eq!(target_fiql(fiql).as_deref(), Some(fiql));
        }
        assert_eq!(target_fiql("  "), None);
    }
}
