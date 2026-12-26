//! Decision graph. A human answer grows an edge. The next matching node skips the question.
//! Explicitly enabled Jev decisions are tracked separately from rule reuse.

use anyhow::Result;
use rusqlite::{params, OptionalExtension};

use crate::facts::{DueRelation, Fit};
use crate::model::{State, Task};
use crate::reason;
use crate::store::Store;
use crate::util;

pub const GRAPH_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS graph_nodes (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  key TEXT NOT NULL,
  UNIQUE(kind, key)
);
CREATE TABLE IF NOT EXISTS graph_edges (
  id TEXT PRIMARY KEY,
  node_id TEXT NOT NULL,
  to_choice TEXT NOT NULL,
  reason_code TEXT,
  support INTEGER NOT NULL,
  active INTEGER NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS graph_hits (
  id TEXT PRIMARY KEY,
  node_id TEXT NOT NULL,
  to_choice TEXT NOT NULL,
  reason_code TEXT,
  created_at TEXT NOT NULL
);
"#;

#[derive(Debug, Clone)]
pub struct Situation {
    pub title: String,
    pub sender: Option<String>,
    pub source: String,
    pub kind: String,
    pub due: DueRelation,
    pub fit: Fit,
    pub flagged: bool,
    pub carried_count: i64,
    /// Keeps a situation node from matching a different day by accident.
    pub anchor: String,
}

impl Situation {
    pub fn from_task(t: &Task, kind: &str) -> Self {
        let anchor = t.plan_date.clone().unwrap_or_else(util::today);
        Self {
            title: t.title.clone(),
            sender: None,
            source: t.source.clone(),
            kind: kind.to_string(),
            due: crate::facts::due_relation(&anchor, t.due.as_deref()),
            fit: Fit::Unknown,
            flagged: false,
            carried_count: t.carried_count,
            anchor,
        }
    }

    pub fn mail(title: &str, sender: &str, anchor: &str) -> Self {
        Self {
            title: title.to_string(),
            sender: Some(sender.to_string()),
            source: "outlook".into(),
            kind: "mail".into(),
            due: DueRelation::None,
            fit: Fit::Unknown,
            flagged: false,
            carried_count: 0,
            anchor: anchor.to_string(),
        }
    }

    pub fn intake(title: &str, source: &str, anchor: &str) -> Self {
        Self {
            title: title.to_string(),
            sender: None,
            source: source.to_string(),
            kind: "mail".into(),
            due: DueRelation::None,
            fit: Fit::Unknown,
            flagged: false,
            carried_count: 0,
            anchor: anchor.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Learned {
    pub id: String,
    pub to_choice: String,
    pub reason_code: Option<String>,
}

fn title_key(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn situation_key(sit: &Situation) -> String {
    format!(
        "{}|sender:{}|due:{}|fit:{}|flag:{}|carried:{}|source:{}|day:{}",
        sit.kind,
        sit.sender.as_deref().unwrap_or(""),
        sit.due.as_str(),
        sit.fit.as_str(),
        sit.flagged as u8,
        sit.carried_count,
        sit.source,
        sit.anchor
    )
}

fn node_id(store: &Store, kind: &str, key: &str) -> Result<String> {
    let conn = store.connection();
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM graph_nodes WHERE kind=?1 AND key=?2",
            params![kind, key],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let id = ulid::Ulid::new().to_string();
    conn.execute(
        "INSERT INTO graph_nodes(id, kind, key) VALUES(?1,?2,?3)",
        params![id, kind, key],
    )?;
    Ok(id)
}

pub(crate) fn activate(
    store: &Store,
    node_id: &str,
    choice: &str,
    reason: Option<&str>,
) -> Result<String> {
    let conn = store.connection();
    let now = util::now();
    conn.execute(
        "DELETE FROM approved_rules WHERE node_id=?1 AND edge_id NOT IN (
                    SELECT id FROM graph_edges WHERE node_id=?1 AND to_choice=?2 AND active=1)",
        params![node_id, choice],
    )?;
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM graph_edges WHERE node_id=?1 AND to_choice=?2",
            params![node_id, choice],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        conn.execute(
            "UPDATE graph_edges SET active=0 WHERE node_id=?1 AND id<>?2",
            params![node_id, id],
        )?;
        conn.execute(
            "UPDATE graph_edges SET active=1, support=support+1, reason_code=?2, updated_at=?3 WHERE id=?1",
            params![id, reason, now],
        )?;
        return Ok(id);
    }
    conn.execute(
        "UPDATE graph_edges SET active=0 WHERE node_id=?1",
        params![node_id],
    )?;
    let id = ulid::Ulid::new().to_string();
    conn.execute(
        "INSERT INTO graph_edges(id, node_id, to_choice, reason_code, support, active, updated_at)
         VALUES(?1,?2,?3,?4,1,1,?5)",
        params![id, node_id, choice, reason, now],
    )?;
    Ok(id)
}

fn deactivate_all(store: &Store, node_id: &str) -> Result<()> {
    store.connection().execute(
        "UPDATE graph_edges SET active=0 WHERE node_id=?1",
        params![node_id],
    )?;
    Ok(())
}

fn note_sender(store: &Store, sender: &str, choice: &str, reason: Option<&str>) -> Result<()> {
    let key = sender.trim();
    if key.is_empty() {
        return Ok(());
    }
    if asks(store, "sender", key)? {
        return Ok(());
    }
    let node = node_id(store, "sender", key)?;
    let conn = store.connection();
    let hit = ulid::Ulid::new().to_string();
    conn.execute(
        "INSERT INTO graph_hits(id, node_id, to_choice, reason_code, created_at) VALUES(?1,?2,?3,?4,?5)",
        params![hit, node, choice, reason, util::now()],
    )?;
    let mut stmt = conn.prepare(
        "SELECT to_choice FROM graph_hits WHERE node_id=?1 ORDER BY created_at DESC, id DESC LIMIT 2",
    )?;
    let last: Vec<String> = stmt
        .query_map(params![node], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if last.len() == 2 && last[0] == last[1] {
        activate(store, &node, choice, reason)?;
    } else {
        deactivate_all(store, &node)?;
    }
    Ok(())
}

fn asks(store: &Store, kind: &str, key: &str) -> Result<bool> {
    Ok(active_edge(store, kind, key)?.is_some_and(|edge| edge.to_choice == "ask"))
}

/// A user's "always ask" choice survives ordinary decisions. Don't create
/// more specific rules that would silently bypass a paused matching rule.
/// A sender edge becomes active only after two answers in a row with the same choice.
pub fn record(store: &Store, sit: &Situation, choice: &str, reason: Option<&str>) -> Result<()> {
    if resolve(store, sit)?.is_some_and(|edge| edge.to_choice == "ask") {
        return Ok(());
    }
    let title = node_id(store, "title", &title_key(&sit.title))?;
    activate(store, &title, choice, reason)?;
    let key = situation_key(sit);
    if !asks(store, "situation", &key)? {
        let situation = node_id(store, "situation", &key)?;
        activate(store, &situation, choice, reason)?;
    }
    if let Some(sender) = &sit.sender {
        note_sender(store, sender, choice, reason)?;
    }
    Ok(())
}

pub(crate) fn active_edge(store: &Store, kind: &str, key: &str) -> Result<Option<Learned>> {
    let conn = store.connection();
    let node = conn
        .query_row(
            "SELECT id FROM graph_nodes WHERE kind=?1 AND key=?2",
            params![kind, key],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(node) = node else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT id, to_choice, reason_code FROM graph_edges WHERE node_id=?1 AND active=1",
    )?;
    let rows: Vec<Learned> = stmt
        .query_map(params![node], |r| {
            Ok(Learned {
                id: r.get(0)?,
                to_choice: r.get(1)?,
                reason_code: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    match rows.len() {
        0 => Ok(None),
        1 => Ok(Some(rows.into_iter().next().unwrap())),
        _ => Ok(None),
    }
}

/// Title, then situation, then sender. A split active set yields no decision.
pub fn resolve(store: &Store, sit: &Situation) -> Result<Option<Learned>> {
    if let Some(edge) = active_edge(store, "title", &title_key(&sit.title))? {
        return Ok(Some(edge));
    }
    if let Some(edge) = active_edge(store, "situation", &situation_key(sit))? {
        return Ok(Some(edge));
    }
    if let Some(sender) = &sit.sender {
        if let Some(edge) = active_edge(store, "sender", sender.trim())? {
            return Ok(Some(edge));
        }
    }
    Ok(None)
}

pub fn state_line(store: &Store, sit: &Situation) -> Result<String> {
    let mut line = format!(
        "title={} due={} fit={} carried={}",
        title_key(&sit.title),
        sit.due.as_str(),
        sit.fit.as_str(),
        sit.carried_count
    );
    if let Some(sender) = &sit.sender {
        if let Some(edge) = active_edge(store, "sender", sender.trim())? {
            line.push_str(&format!(" sender_edge={}", edge.to_choice));
        }
    }
    Ok(line)
}

pub fn order_node_key(a: &str, b: &str) -> String {
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    format!("{x}\n{y}")
}

pub fn record_order(store: &Store, first: &str, second: &str) -> Result<()> {
    if first == second || first.trim().is_empty() || second.trim().is_empty() {
        anyhow::bail!("2つの違うタイトルが必要です");
    }
    let node = node_id(store, "order", &order_node_key(first, second))?;
    activate(store, &node, first, None)?;
    Ok(())
}

const WORK_STEPS: &[(&str, &str, &str)] = &[
    ("capture:title_only", "fail", "title_only"),
    ("boards:toolbar", "strip", "toolbar"),
    ("github:credential", "gh", "gh_login"),
    ("devops:api_denied", "skip", "unauthorized"),
    ("capture:body", "hold_send", "local_only"),
    ("capture:other_app", "fail", "not_outlook_or_teams"),
    ("browse:language", "skip", "language_picker"),
];

/// The five work decisions already made. A later human or Jev answer replaces one.
pub fn seed_work_steps(store: &Store) -> Result<()> {
    for (key, choice, reason) in WORK_STEPS {
        if find_step(store, key)?.is_none() {
            remember_step(store, key, choice, Some(reason))?;
        }
    }
    Ok(())
}

pub fn remember_step(store: &Store, key: &str, choice: &str, reason: Option<&str>) -> Result<()> {
    let node = node_id(store, "step", key)?;
    activate(store, &node, choice, reason)?;
    Ok(())
}

pub fn find_step(store: &Store, key: &str) -> Result<Option<Learned>> {
    active_edge(store, "step", key)
}

/// Use an existing edge and keep a hit. Does not call Jev.
pub fn follow_step(store: &Store, key: &str) -> Result<Option<String>> {
    let Some(edge) = find_step(store, key)? else {
        return Ok(None);
    };
    let node = node_id(store, "step", key)?;
    let hit = ulid::Ulid::new().to_string();
    store.connection().execute(
        "INSERT INTO graph_hits(id, node_id, to_choice, reason_code, created_at) VALUES(?1,?2,?3,?4,?5)",
        params![hit, node, edge.to_choice, edge.reason_code, util::now()],
    )?;
    Ok(Some(edge.to_choice))
}

pub fn list_steps(store: &Store) -> Result<String> {
    let mut stmt = store.connection().prepare(
        "SELECT n.key, e.to_choice, e.reason_code
         FROM graph_nodes n
         JOIN graph_edges e ON e.node_id = n.id AND e.active = 1
         WHERE n.kind = 'step'
         ORDER BY n.key
         LIMIT 40",
    )?;
    let rows: Vec<(String, String, Option<String>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok("作業の枝はありません".into());
    }
    let mut out = String::new();
    for (key, choice, reason) in rows {
        let reason = reason.unwrap_or_default();
        out.push_str(&format!("{key}  {choice}  {reason}\n"));
    }
    Ok(out)
}

pub fn saved_first(store: &Store, a: &str, b: &str) -> Result<Option<String>> {
    let Some(edge) = active_edge(store, "order", &order_node_key(a, b))? else {
        return Ok(None);
    };
    if edge.to_choice == a || edge.to_choice == b {
        Ok(Some(edge.to_choice))
    } else {
        Ok(None)
    }
}

fn reason_text(edge: &Learned) -> Option<String> {
    edge.reason_code.as_deref().map(reason::reason_for_ledger)
}

#[derive(Clone, Copy)]
enum CarryBasis {
    RecordedDay,
    CurrentDay,
}

fn apply_task_choice(store: &Store, t: &Task, edge: &Learned, basis: CarryBasis) -> Result<bool> {
    let reason = reason_text(edge);
    let applied = match edge.to_choice.as_str() {
        "done" => {
            store.transition_silent(&t.id, State::Done, None, None)?;
            true
        }
        "not_done" => {
            let Some(r) = reason else { return Ok(false) };
            store.transition_silent(&t.id, State::NotDone, Some(&r), None)?;
            true
        }
        "drop" => {
            let Some(r) = reason else { return Ok(false) };
            store.transition_silent(&t.id, State::Dropped, Some(&r), None)?;
            true
        }
        "start" => {
            store.transition_silent(&t.id, State::InProgress, None, None)?;
            true
        }
        "carry" => {
            let Some(r) = reason else { return Ok(false) };
            let base = t.plan_date.clone().unwrap_or_else(util::today);
            let to = match basis {
                CarryBasis::RecordedDay => util::next_workday(&base)?,
                CarryBasis::CurrentDay => crate::work::carry::default_target(store, &base)?,
            };
            match store.carry_over_silent(&t.id, &r, &to, None) {
                Ok(_) => true,
                Err(e) if e.downcast_ref::<crate::store::CarryBlocked>().is_some() => false,
                Err(e) => return Err(e),
            }
        }
        _ => false,
    };
    if applied {
        store.mark_decided(&t.id, &edge.id)?;
    }
    Ok(applied)
}

/// A learned task completion is history, not permission to close another task.
pub(crate) fn can_reuse_automatic_task_choice(edge: &Learned) -> bool {
    !matches!(edge.to_choice.as_str(), "done" | "ask")
}

pub fn apply_known_tasks(store: &Store, date: &str) -> Result<usize> {
    store.write_atomic(|| {
        let protected = crate::commitment::protected_task_ids(store)?;
        let mut n = 0;
        for t in store.open_tasks_for_day(date)? {
            if !protected.contains(&t.id) {
                n += reuse_task(store, &t)?;
            }
        }
        Ok(n)
    })
}

// A single action must not close unrelated work merely because its date,
// source or sender matches. Only a deliberate edit can enable wider reuse.
fn permitted_match(store: &Store, edge: &Learned) -> Result<bool> {
    Ok(store.connection().query_row(
        "SELECT n.kind='title' OR EXISTS(SELECT 1 FROM approved_rules a WHERE a.node_id=n.id AND a.edge_id=e.id)
           FROM graph_edges e JOIN graph_nodes n ON n.id=e.node_id WHERE e.id=?1",
        [&edge.id],|r|r.get(0))?)
}

pub(crate) fn reuse_task(store: &Store, t: &Task) -> Result<usize> {
    if !t.state.is_open() {
        return Ok(0);
    }
    let sit = Situation::from_task(t, "close");
    let Some(edge) = resolve(store, &sit)? else {
        return Ok(0);
    };
    if !permitted_match(store, &edge)?
        || !can_reuse_automatic_task_choice(&edge)
        || (edge.to_choice == "start" && t.state == State::InProgress)
    {
        return Ok(0);
    }
    if !apply_task_choice(store, t, &edge, CarryBasis::CurrentDay)? {
        return Ok(0);
    }
    crate::learning::log(store, &edge.id, Some(&t.id), "reuse", None)?;
    Ok(1)
}

pub fn apply_known_candidates(store: &Store, date: &str) -> Result<usize> {
    let cands = store.open_candidates()?;
    let mut n = 0;
    for c in cands {
        n += apply_candidate_rule(store, &c, date)?;
    }
    Ok(n)
}

pub(crate) fn apply_candidate_rule(
    store: &Store,
    c: &crate::model::Candidate,
    date: &str,
) -> Result<usize> {
    store.write_atomic(|| {
        if crate::work::needs_review(store, c)? {
            return Ok(0);
        }
        let sit = Situation::intake(&c.title, &c.source, date);
        let Some(edge) = resolve(store, &sit)? else {
            return Ok(0);
        };
        if !permitted_match(store, &edge)? || store.get_candidate(&c.id)? != *c {
            return Ok(0);
        }
        match edge.to_choice.as_str() {
            "today" => {
                store.accept_candidate_silent(&c.id, Some(date))?;
            }
            "backlog" => {
                store.accept_candidate_silent(&c.id, None)?;
            }
            "shelve" => store.shelve_candidate_silent(&c.id)?,
            "reject" => store.reject_candidate_silent(&c.id)?,
            _ => return Ok(0),
        }
        crate::learning::log(store, &edge.id, Some(&c.id), "reuse", None)?;
        Ok(1)
    })
}

impl Store {
    /// Amend a decision as of its recorded day. This preserves the original
    /// ledger API for backdated corrections. Use revise_current_task to resume.
    pub fn revise_task(&self, id: &str, choice: &str, reason: Option<&str>) -> Result<Task> {
        self.revise_decision(id, choice, reason, None, CarryBasis::RecordedDay)
    }

    /// A live correction must not put work back into an intervening past day.
    pub fn revise_current_task(&self, id: &str, choice: &str, reason: Option<&str>) -> Result<Task> {
        self.revise_with_origin(id, choice, reason, None)
    }

    pub(crate) fn revise_with_origin(
        &self,
        id: &str,
        choice: &str,
        reason: Option<&str>,
        confidence: Option<f64>,
    ) -> Result<Task> {
        self.revise_decision(id, choice, reason, confidence, CarryBasis::CurrentDay)
    }

    fn revise_decision(
        &self,
        id: &str,
        choice: &str,
        reason: Option<&str>,
        confidence: Option<f64>,
        basis: CarryBasis,
    ) -> Result<Task> {
        if !matches!(choice, "done" | "not_done" | "carry" | "drop" | "start") {
            anyhow::bail!("選択肢が不正です: {choice}");
        }
        let code = match reason {
            Some(r) => Some(reason::canonical_code(r)?),
            None => None,
        };
        if matches!(choice, "not_done" | "carry" | "drop") && code.is_none() {
            anyhow::bail!("{choice} には理由が必須です");
        }
        self.write_atomic(|| {
            let t = self.get_task(id)?;
            if confidence.is_some()
                && (!t.state.is_open()
                    || crate::commitment::protected_task_ids(self)?.contains(&t.id))
            {
                anyhow::bail!("判断中にタスクの状態が変わりました");
            }
            let target = if t.state.is_open() {
                t.clone()
            } else {
                self.open_child(&t.id)?.unwrap_or(t.clone())
            };
            let mut sit = Situation::from_task(&target, "close");
            sit.title = t.title.clone();
            if let Some(existing) = resolve(self, &sit)? {
                anyhow::ensure!(
                    existing.to_choice != "ask",
                    "判断が変更されています。毎回確認を解除するには学習履歴から変更してください"
                );
            }
            record(self, &sit, choice, code.as_deref())?;
            let edge =
                resolve(self, &sit)?.ok_or_else(|| anyhow::anyhow!("枝が書けませんでした"))?;
            if target.state.is_open() && !apply_task_choice(self, &target, &edge, basis)? {
                anyhow::bail!("{choice} を適用できませんでした。判断は変更していません");
            }
            crate::learning::log(
                self,
                &edge.id,
                Some(&target.id),
                if confidence.is_some() { "jev" } else { "edit" },
                confidence,
            )?;
            self.get_task(&target.id)
        })
    }

    pub fn revise_candidate(&self, id: &str, choice: &str) -> Result<crate::model::Candidate> {
        anyhow::ensure!(
            matches!(choice, "today" | "backlog" | "shelve" | "reject"),
            "候補の判断が不正です"
        );
        self.write_atomic(|| {
            let c = self.get_candidate(id)?;
            let anchor = util::today();
            let sit = Situation::intake(&c.title, &c.source, &anchor);
            anyhow::ensure!(
                resolve(self, &sit)?.is_none_or(|e| e.to_choice != "ask"),
                "毎回確認を解除するには学習履歴から変更してください"
            );
            record(self, &sit, choice, None)?;
            if c.status == "open" {
                match choice {
                    "today" => {
                        self.accept_candidate_silent(&c.id, Some(&anchor))?;
                    }
                    "backlog" => {
                        self.accept_candidate_silent(&c.id, None)?;
                    }
                    "shelve" => self.shelve_candidate_silent(&c.id)?,
                    "reject" => self.reject_candidate_silent(&c.id)?,
                    _ => unreachable!(),
                }
            }
            let edge =
                resolve(self, &sit)?.ok_or_else(|| anyhow::anyhow!("判断を保存できません"))?;
            crate::learning::log(self, &edge.id, Some(&c.id), "edit", None)?;
            self.get_candidate(&c.id)
        })
    }
}
