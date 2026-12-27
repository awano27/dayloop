use std::fmt;

use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::model::{Candidate, Day, Event, State, Task};
use crate::paths;
use crate::util::now;

/// A task carried this many times cannot be carried again without a resolution.
pub const MAX_CARRY: i64 = 3;
/// Candidates older than this are shown first and flagged.
pub const CANDIDATE_STALE_DAYS: i64 = 7;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS reminder_delivery(
  commitment_id TEXT NOT NULL, next_check TEXT NOT NULL,
  delivered_at TEXT, snooze_until TEXT,
  PRIMARY KEY(commitment_id, next_check)
);
CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'manual',
  source_ref TEXT,
  due TEXT,
  estimate_min INTEGER,
  plan_date TEXT,
  state TEXT NOT NULL,
  state_reason TEXT,
  carried_count INTEGER NOT NULL DEFAULT 0,
  evidence TEXT,
  created_at TEXT NOT NULL,
  closed_at TEXT,
  carried_from TEXT,
  proposed_state TEXT,
  proposed_reason_code TEXT,
  proposal_confidence REAL,
  state_note TEXT,
  decided_by TEXT
);
CREATE INDEX IF NOT EXISTS idx_tasks_plan_date ON tasks(plan_date);
CREATE TABLE IF NOT EXISTS days (
  date TEXT PRIMARY KEY,
  plan_confirmed_at TEXT,
  closed_at TEXT,
  retro_note TEXT
);
CREATE TABLE IF NOT EXISTS candidates (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  source TEXT NOT NULL,
  source_ref TEXT,
  created_at TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open',
  task_id TEXT
);
CREATE TABLE IF NOT EXISTS rejected_refs (
  source_ref TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS events (
  entry_id TEXT PRIMARY KEY,
  date TEXT NOT NULL,
  start TEXT NOT NULL,
  end TEXT NOT NULL,
  subject TEXT NOT NULL,
  location TEXT,
  organizer TEXT,
  is_organizer INTEGER NOT NULL DEFAULT 0,
  source TEXT NOT NULL,
  synced_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_date ON events(date);
CREATE TRIGGER IF NOT EXISTS prevent_open_task_on_closed_day_insert
BEFORE INSERT ON tasks
WHEN NEW.plan_date IS NOT NULL AND NEW.state IN ('planned','in_progress')
 AND EXISTS (SELECT 1 FROM days WHERE date=NEW.plan_date AND closed_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'day is closed'); END;
CREATE TRIGGER IF NOT EXISTS prevent_open_task_on_closed_day_update
BEFORE UPDATE OF plan_date,state ON tasks
WHEN NEW.plan_date IS NOT NULL AND NEW.state IN ('planned','in_progress')
 AND EXISTS (SELECT 1 FROM days WHERE date=NEW.plan_date AND closed_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'day is closed'); END;
"#;

const TASK_COLS: &str = "id,title,source,source_ref,due,estimate_min,plan_date,state,state_reason,carried_count,evidence,created_at,closed_at,carried_from,proposed_state,proposed_reason_code,proposal_confidence,state_note,decided_by";

#[derive(Debug)]
pub struct CarryBlocked {
    pub task: Task,
}

impl fmt::Display for CarryBlocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "「{}」は既に {} 回持ち越されています。分割・取り下げ・期限変更のどれかを選んでください",
            self.task.title, self.task.carried_count
        )
    }
}

impl std::error::Error for CarryBlocked {}

fn row_to_task(r: &Row) -> rusqlite::Result<Task> {
    let st: String = r.get("state")?;
    Ok(Task {
        id: r.get("id")?,
        title: r.get("title")?,
        source: r.get("source")?,
        source_ref: r.get("source_ref")?,
        due: r.get("due")?,
        estimate_min: r.get("estimate_min")?,
        plan_date: r.get("plan_date")?,
        state: State::parse(&st).unwrap_or(State::Planned),
        state_reason: r.get("state_reason")?,
        carried_count: r.get("carried_count")?,
        evidence: r.get("evidence")?,
        created_at: r.get("created_at")?,
        closed_at: r.get("closed_at")?,
        carried_from: r.get("carried_from")?,
        proposed_state: r.get("proposed_state")?,
        proposed_reason_code: r.get("proposed_reason_code")?,
        proposal_confidence: r.get("proposal_confidence")?,
        state_note: r.get("state_note")?,
        decided_by: r.get("decided_by")?,
    })
}

fn row_to_candidate(r: &Row) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        id: r.get("id")?,
        title: r.get("title")?,
        source: r.get("source")?,
        source_ref: r.get("source_ref")?,
        created_at: r.get("created_at")?,
        status: r.get("status")?,
    })
}

fn new_id() -> String {
    ulid::Ulid::new().to_string()
}

fn ensure_date_open(conn: &Connection, date: &str) -> Result<()> {
    let closed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM days WHERE date=?1 AND closed_at IS NOT NULL)",
        params![date],
        |r| r.get(0),
    )?;
    if closed {
        bail!("{date} はクローズ済みです。未完了の作業は追加できません");
    }
    Ok(())
}

pub struct Store {
    conn: Connection,
}

/// Historical closure and current unanswered items are independent facts.
pub struct DayCloseStatus {
    pub closed: bool,
    pub already_closed: bool,
    pub closed_at: Option<String>,
    pub open: Vec<Task>,
    pub commitment_questions: Vec<serde_json::Value>,
    pub evaluated_at: String,
}

impl DayCloseStatus {
    pub fn pending_count(&self) -> usize {
        self.open.len() + self.commitment_questions.len()
    }
}

#[derive(Debug)]
pub struct PlanConfirmationBlocked {
    pub message: String,
    pub pending_count: usize,
}

impl fmt::Display for PlanConfirmationBlocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PlanConfirmationBlocked {}

impl Store {
    pub fn open() -> Result<Store> {
        std::fs::create_dir_all(paths::data_dir())?;
        std::fs::create_dir_all(paths::days_dir())?;
        let conn = Connection::open(paths::db_path())?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let tx = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > 3 {
            bail!("この台帳には新しいバージョンの Dayloop が必要です（形式 {version}）");
        }
        tx.execute_batch(SCHEMA)?;
        migrate(&tx)?;
        tx.commit()?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        let store = Store { conn };
        crate::graph::seed_work_steps(&store)?;
        Ok(store)
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    fn transaction<T>(&self, behavior: rusqlite::TransactionBehavior, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, behavior)?;
        match f() {
            Ok(value) => {
                tx.commit()?;
                Ok(value)
            }
            Err(error) => {
                tx.rollback()?;
                Err(error)
            }
        }
    }

    /// Acquire the writer lock before reading, or join an existing transaction
    /// with a savepoint so a failed operation does not leave partial writes.
    pub(crate) fn write_atomic<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.conn.is_autocommit() {
            return self.transaction(rusqlite::TransactionBehavior::Immediate, f);
        }
        self.conn.execute_batch("SAVEPOINT store_write")?;
        match f() {
            Ok(value) => {
                self.conn.execute_batch("RELEASE store_write")?;
                Ok(value)
            }
            Err(error) => {
                self.conn.execute_batch("ROLLBACK TO store_write; RELEASE store_write")?;
                Err(error)
            }
        }
    }

    /// Keep displayed content and its revision in the same SQLite snapshot;
    /// release the read transaction before waiting for a person's answer.
    pub(crate) fn read_snapshot<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.transaction(rusqlite::TransactionBehavior::Deferred, f)
    }

    /// Serialize a journal's open-day check and filesystem write with closure,
    /// including in WAL mode where a read snapshot does not block writers.
    pub(crate) fn journal_refresh<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.transaction(rusqlite::TransactionBehavior::Immediate, f)
    }

    fn query_tasks(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(sql)?;
        let rows = st.query_map(p, row_to_task)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---------- days ----------

    pub fn ensure_day(&self, date: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO days(date) VALUES(?1)",
            params![date],
        )?;
        Ok(())
    }

    pub fn get_day(&self, date: &str) -> Result<Option<Day>> {
        Ok(self
            .conn
            .query_row(
                "SELECT date,plan_confirmed_at,closed_at,retro_note FROM days WHERE date=?1",
                params![date],
                |r| {
                    Ok(Day {
                        date: r.get(0)?,
                        plan_confirmed_at: r.get(1)?,
                        closed_at: r.get(2)?,
                        retro_note: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Content revision, not a security credential. Hash the full snapshot with
    /// fixed FNV-1a 128-bit constants so it is stable across process restarts.
    pub fn plan_revision(&self, date: &str) -> Result<String> {
        crate::util::parse_date(date)?;
        let tasks = self.query_tasks(&format!("SELECT {TASK_COLS} FROM tasks ORDER BY id"), &[])?;
        let mut candidates = self.open_candidates()?;
        candidates.sort_by(|a, b| a.id.cmp(&b.id));
        let mut events = self.events_for_day(date)?;
        events.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
        let mut statement = self.conn.prepare("SELECT date,closed_at FROM days WHERE closed_at IS NOT NULL ORDER BY date")?;
        let closed_days = statement.query_map([], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let state = serde_json::json!({"date":date,"tasks":tasks,"candidates":candidates,"events":events,
            "closed_days":closed_days,"ordered_plan":crate::order::day_tasks(self,date)?,
            "commitments":crate::commitment::plan_state(self)?,
            "work":crate::work::plan_state(self)?});
        let encoded = format!("dayloop-plan-v1\0{state}");
        let hash = encoded.bytes().fold(0x6c62272e07bb014262b821756295c58du128,
            |hash, byte| (hash ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013b));
        Ok(format!("v1:{hash:032x}"))
    }

    /// Invariant 5 plus live commitment/proposal and displayed-content guards.
    /// The writer lock covers validation and the timestamp write together.
    pub fn confirm_plan(&self, date: &str, expected_revision: Option<&str>) -> Result<()> {
        crate::util::parse_date(date)?;
        self.transaction(rusqlite::TransactionBehavior::Immediate, || {
            ensure_date_open(&self.conn, date)?;
            for d in self.unclosed_days_before(date)? {
                let open = self.open_tasks_for_day(&d)?;
                if !open.is_empty() {
                    bail!(PlanConfirmationBlocked { message:format!("{d} が未確定です。先にその日を閉じてください"),pending_count:open.len() });
                }
            }
            let cutoff = crate::commitment::day_cutoff(date)?;
            let pending = crate::commitment::due_count(self, &cutoff)?;
            if pending > 0 {
                bail!(PlanConfirmationBlocked { message:format!("未回答の約束・変更確認が {pending} 件あります。回答後に計画を再表示してください"),pending_count:pending });
            }
            let revision = self.plan_revision(date)?;
            if expected_revision != Some(revision.as_str()) {
                bail!(PlanConfirmationBlocked { message:"予定の内容が変わったか、表示時の plan_revision がありません。計画を再表示してから確定してください".into(),pending_count:1 });
            }
            self.ensure_day(date)?;
            self.conn.execute("UPDATE days SET plan_confirmed_at=?2 WHERE date=?1", params![date, now()])?;
            crate::work::brief::capture_plan(self,date)?;
            Ok(())
        })
    }

    fn close_state(&self, date: &str) -> Result<DayCloseStatus> {
        let evaluated_at = crate::commitment::day_cutoff(date)?;
        let closed_at = self.get_day(date)?.and_then(|day| day.closed_at);
        Ok(DayCloseStatus {
            closed:closed_at.is_some(), already_closed:closed_at.is_some(), closed_at,
            open:crate::order::day_tasks(self,date)?.into_iter().filter(|task| task.state.is_open()).collect(),
            commitment_questions:crate::commitment::due_questions(self, &evaluated_at)?, evaluated_at,
        })
    }

    pub fn day_close_status(&self, date: &str) -> Result<DayCloseStatus> {
        self.read_snapshot(|| self.close_state(date))
    }

    /// Shared CLI/MCP closure decision. Later confirmations never change a
    /// historical closed_at, and they remain visible even when closed=true.
    pub fn close_day_status(&self, date: &str) -> Result<DayCloseStatus> {
        self.close_day_with(date, || Ok(()))
    }

    /// Application closure includes the final journal. A write failure leaves
    /// the day open so the same close operation can be retried.
    pub fn close_day_with_journal(&self, date: &str) -> Result<DayCloseStatus> {
        self.close_day_with(date, || {
            crate::markdown::export(self, date)?;
            Ok(())
        })
    }

    fn close_day_with(&self, date: &str, write_journal: impl FnOnce() -> Result<()>) -> Result<DayCloseStatus> {
        self.transaction(rusqlite::TransactionBehavior::Immediate, || {
            let mut status = self.close_state(date)?;
            if !status.closed && status.pending_count() == 0 {
                self.ensure_day(date)?;
                let closed_at = now();
                self.conn.execute("UPDATE days SET closed_at=?2 WHERE date=?1 AND closed_at IS NULL",params![date,closed_at])?;
                status.closed = true;
                status.closed_at = Some(closed_at);
                write_journal()?;
            }
            Ok(status)
        })
    }

    /// Compatibility for internal callers interested only in historical closure.
    /// Rituals and MCP use close_day_with_journal to also write the final journal
    /// and expose current confirmations.
    pub fn close_day(&self, date: &str) -> Result<std::result::Result<(), Vec<Task>>> {
        let status = self.close_day_status(date)?;
        if status.closed {
            Ok(Ok(()))
        } else if !status.open.is_empty() {
            Ok(Err(status.open))
        } else {
            bail!("未確認の約束があります。確認事項を確認してから日を閉じてください");
        }
    }

    pub fn set_retro(&self, date: &str, note: &str) -> Result<()> {
        self.ensure_day(date)?;
        self.conn.execute(
            "UPDATE days SET retro_note=?2 WHERE date=?1",
            params![date, note],
        )?;
        Ok(())
    }

    /// Invariant 5: dates before `date` that had tasks but were never closed.
    pub fn unclosed_days_before(&self, date: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT DISTINCT t.plan_date FROM tasks t
             LEFT JOIN days d ON d.date = t.plan_date
             WHERE t.plan_date IS NOT NULL AND t.plan_date < ?1 AND d.closed_at IS NULL
             ORDER BY t.plan_date",
        )?;
        let rows = st.query_map(params![date], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---------- tasks ----------

    pub fn get_task(&self, idish: &str) -> Result<Task> {
        let up = idish.trim().to_uppercase();
        if up.is_empty() {
            bail!("タスク ID を指定してください");
        }
        let v = self.query_tasks(
            &format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?1 OR id LIKE ?2 OR id LIKE ?3 ORDER BY created_at"),
            &[&up, &format!("{up}%"), &format!("%{up}")],
        )?;
        match v.len() {
            0 => bail!("タスクが見つかりません: {idish}"),
            1 => Ok(v.into_iter().next().unwrap()),
            n => bail!("{idish} に一致するタスクが {n} 件あります。ID をもう少し長く指定してください"),
        }
    }

    pub fn tasks_for_day(&self, date: &str) -> Result<Vec<Task>> {
        self.query_tasks(
            &format!("SELECT {TASK_COLS} FROM tasks WHERE plan_date=?1 ORDER BY created_at"),
            &[&date],
        )
    }

    pub fn open_tasks_for_day(&self, date: &str) -> Result<Vec<Task>> {
        self.query_tasks(
            &format!(
                "SELECT {TASK_COLS} FROM tasks WHERE plan_date=?1 AND state IN ('planned','in_progress') ORDER BY created_at"
            ),
            &[&date],
        )
    }

    pub fn has_tasks(&self) -> Result<bool> {
        Ok(self.conn.query_row("SELECT EXISTS(SELECT 1 FROM tasks)", [], |r| r.get(0))?)
    }

    pub fn backlog(&self) -> Result<Vec<Task>> {
        self.query_tasks(
            &format!("SELECT {TASK_COLS} FROM tasks WHERE state='backlog' ORDER BY due IS NULL, due, created_at"),
            &[],
        )
    }

    pub(crate) fn active_tasks(&self) -> Result<Vec<Task>> {
        self.query_tasks(
            &format!("SELECT {TASK_COLS} FROM tasks WHERE state IN ('planned','in_progress','backlog') ORDER BY plan_date,created_at,id"),
            &[],
        )
    }

    // Completion is an event, independent of the planned date. The caller
    // applies the local date boundary after parsing the stored offset.
    pub(crate) fn report_tasks(&self) -> Result<Vec<Task>> {
        self.query_tasks(
            &format!("SELECT {TASK_COLS} FROM tasks WHERE state IN ('done','not_done','planned','in_progress','backlog') ORDER BY plan_date,created_at,id"),
            &[],
        )
    }

    pub fn tasks_in_range(&self, from: &str, to: &str) -> Result<Vec<Task>> {
        self.query_tasks(
            &format!(
                "SELECT {TASK_COLS} FROM tasks WHERE plan_date >= ?1 AND plan_date <= ?2 ORDER BY plan_date, created_at"
            ),
            &[&from, &to],
        )
    }

    /// Invariant 3: open tasks that have hit the carry limit.
    pub fn blocked_carry_tasks(&self) -> Result<Vec<Task>> {
        let waiting = crate::commitment::blocked_task_ids(self)?;
        let mut tasks = self.query_tasks(
            &format!(
                "SELECT {TASK_COLS} FROM tasks WHERE state IN ('planned','in_progress','backlog') AND carried_count >= ?1 ORDER BY carried_count DESC, created_at"
            ),
            &[&MAX_CARRY],
        )?;
        tasks.retain(|t| !waiting.contains(&t.id));
        Ok(tasks)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_task(
        &self,
        title: &str,
        due: Option<&str>,
        estimate_min: Option<i64>,
        source: &str,
        source_ref: Option<&str>,
        plan_date: Option<&str>,
    ) -> Result<Task> {
        let title = title.trim();
        if title.is_empty() {
            bail!("タイトルが空です");
        }
        if estimate_min.is_some_and(|m| m <= 0) {
            bail!("見積は1分以上で指定してください");
        }
        let id = new_id();
        let state = if plan_date.is_some() {
            State::Planned
        } else {
            State::Backlog
        };
        self.write_atomic(|| {
            if let Some(d) = plan_date {
                self.ensure_day(d)?;
                ensure_date_open(&self.conn, d)?;
            }
            self.conn.execute(
                "INSERT INTO tasks(id,title,source,source_ref,due,estimate_min,plan_date,state,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![id, title, source, source_ref, due, estimate_min, plan_date, state.as_str(), now()],
            )?;
            self.get_task(&id)
        })
    }

    /// Replanning uses the latest remaining estimate, including partial work.
    /// Require the value and state that the person actually saw.
    pub fn adjust_estimate(
        &self,
        id: &str,
        estimate: i64,
        expected: Option<i64>,
        state: &str,
    ) -> Result<Task> {
        if estimate <= 0 {
            bail!("見積は1分以上で指定してください");
        }
        self.write_atomic(|| {
            let t = self.get_task(id)?;
            if t.state.is_terminal() || t.state.as_str() != state || t.estimate_min != expected {
                bail!("仕事の状態か見積が変わりました。再表示してください");
            }
            if let Some(d) = t.plan_date.as_deref() {
                ensure_date_open(&self.conn, d)?;
            }
            self.conn.execute(
                "UPDATE tasks SET estimate_min=?2 WHERE id=?1",
                params![t.id, estimate],
            )?;
            crate::work::resume::estimate_changed(self,&t.id,estimate)?;
            self.get_task(&t.id)
        })
    }

    /// Apply a Markdown edit atomically after validating every referenced row.
    pub fn apply_markdown_import(&self, date: &str, completed_ids: &[String], additions: &[String]) -> Result<(usize, usize)> {
        if additions.iter().any(|title| title.trim().is_empty()) {
            bail!("Markdown の新規タスクに空のタイトルがあります");
        }
        let tx = self.conn.unchecked_transaction()?;
        // Acquire SQLite's writer lock before validating, so close_day cannot race the import.
        tx.execute("INSERT OR IGNORE INTO days(date) VALUES(?1)", params![date])?;
        ensure_date_open(&tx, date)?;

        let mut completed = Vec::new();
        let blocked = crate::commitment::blocked_task_ids(self)?;
        for id in completed_ids {
            let task = self.get_task(id)?;
            if task.plan_date.as_deref() != Some(date) {
                bail!("Markdown のタスク {} は {date} のタスクではありません", task.id);
            }
            if !task.state.is_open() { continue; }
            crate::work::jobs::ensure_free(self,&task.id)?;
            if blocked.contains(&task.id) { bail!("「{}」は相手待ちです。先に約束を確認してください", task.title); }
            crate::work::dependency::ensure_ready(self,&task.id)?;
            if !completed.iter().any(|existing: &Task| existing.id == task.id) {
                completed.push(task);
            }
        }
        for task in &completed {
            crate::work::timing::stop(&tx,&task.id,"markdown")?;
            let changed = tx.execute(
                "UPDATE tasks SET state='done', closed_at=?2, evidence='markdown'
                 WHERE id=?1 AND state IN ('planned','in_progress') AND plan_date=?3",
                params![task.id, now(), date],
            )?;
            if changed != 1 { bail!("タスクが同時に変更されました。再読み込みしてください"); }
        }
        for title in additions {
            let id = new_id();
            tx.execute(
                "INSERT INTO tasks(id,title,source,plan_date,state,created_at)
                 VALUES(?1,?2,'manual',?3,'planned',?4)",
                params![id, title.trim(), date, now()],
            )?;
        }
        for task in &completed {
            crate::graph::record(self, &crate::graph::Situation::from_task(task, "close"), "done", None)?;
        }
        tx.commit()?;
        Ok((completed.len(), additions.len()))
    }

    /// Move a backlog (or planned) task onto a date.
    pub fn schedule(&self, id: &str, date: &str) -> Result<Task> {
        self.write_atomic(||self.schedule_in(id,date))
    }

    /// Starting a backlog item must not leave it scheduled when a guard
    /// rejects the transition (e.g. the person has to resume a paused task).
    pub fn start(&self,id:&str,date:Option<&str>)->Result<Task> {
        self.write_atomic(|| {
            let t=self.get_task(id)?;
            if t.state==State::InProgress && crate::work::timing::running_id(&self.conn)?.as_ref()!=Some(&t.id) {
                bail!("進行中ですが計測は停止中です。「計測を再開」または work_timing の版を使って work_clock で再開してください");
            }
            if t.plan_date.is_none() {
                self.schedule_in(&t.id,&crate::util::resolve_date(date)?)?;
            }
            self.transition(&t.id,State::InProgress,None,None)
        })
    }

    fn schedule_in(&self,id:&str,date:&str)->Result<Task> {
        crate::util::parse_date(date)?;
        let t = self.get_task(id)?;
        if t.state.is_terminal() {
            bail!("「{}」は既に {} です", t.title, t.state.label_ja());
        }
        if t.plan_date.as_deref().is_some_and(|from| from != date)
            && matches!(t.state, State::Planned | State::InProgress)
        {
            bail!("日付をまたぐ移動には理由と履歴が必要です。carry_over を使ってください");
        }
        let state = if t.state == State::InProgress {
            State::InProgress
        } else {
            State::Planned
        };
        let tx=&self.conn;
        tx.execute("INSERT OR IGNORE INTO days(date) VALUES(?1)", params![date])?;
        ensure_date_open(tx, date)?;
        if crate::commitment::blocked_task_ids(self)?.contains(&t.id) {
            bail!("相手待ちのため予定に入れられません。先に約束を確認してください");
        }
        let changed = tx.execute(
            "UPDATE tasks SET plan_date=?2, state=?3 WHERE id=?1 AND state=?4 AND plan_date IS ?5",
            params![t.id, date, state.as_str(), t.state.as_str(), t.plan_date],
        )?;
        if changed != 1 { bail!("タスクが同時に変更されました。再読み込みしてください"); }
        crate::work::resume::schedule_changed(self,&t.id,date)?;
        self.get_task(&t.id)
    }

    /// Invariant 2: not_done / dropped require a reason. Carry goes through carry_over.
    /// A human call grows the decision graph. Graph replay uses [`Self::transition_silent`].
    pub fn transition(
        &self,
        id: &str,
        to: State,
        reason: Option<&str>,
        evidence: Option<&str>,
    ) -> Result<Task> {
        self.transition_in(id, to, reason, evidence, true)
    }

    pub(crate) fn transition_silent(
        &self,
        id: &str,
        to: State,
        reason: Option<&str>,
        evidence: Option<&str>,
    ) -> Result<Task> {
        self.transition_in(id, to, reason, evidence, false)
    }

    fn transition_in(
        &self,
        id: &str,
        to: State,
        reason: Option<&str>,
        evidence: Option<&str>,
        learn: bool,
    ) -> Result<Task> {
        self.write_atomic(|| {
            let t = self.get_task(id)?;
            if t.state.is_terminal() {
                bail!("「{}」は既に {} です", t.title, t.state.label_ja());
            }
            crate::work::jobs::ensure_free(self,&t.id)?;
            if to == State::Carried {
                bail!("持ち越しは carry を使ってください");
            }
            if to == State::Waiting {
                bail!("相手待ちの継続は continue_waiting を使ってください");
            }
            if matches!(to, State::Done | State::InProgress)
                && crate::commitment::blocked_task_ids(self)?.contains(&t.id)
            {
                bail!("「{}」は相手待ちです。先に返答または決着を記録してください", t.title);
            }
            if to.needs_reason() && reason.map(|r| r.trim().is_empty()).unwrap_or(true) {
                bail!("{} には理由が必須です", to.label_ja());
            }
            let stored_reason = match reason {
                Some(r) if !r.trim().is_empty() => Some(crate::reason::reason_for_ledger(
                    &crate::reason::canonical_code(r)?,
                )),
                _ => None,
            };
            if to == State::InProgress && t.plan_date.is_none() {
                bail!("未計画のタスクは先に予定へ入れてください（plan か start --date）");
            }
            if to==State::InProgress && crate::work::resume::paused(self,&t.id)? {
                bail!("中断中です。再開メモから同じ仕事を再開してください");
            }
            if matches!(to,State::InProgress|State::Done){
                crate::work::dependency::ensure_ready(self,&t.id)?;
            }
            let closed = if to.is_terminal() { Some(now()) } else { None };
            if to == State::InProgress && learn && t.state != State::InProgress {
                crate::work::timing::begin(self,&t,"start")?;
            } else if to != State::InProgress {
                let stop_kind=match to {
                    State::Done if learn=>"done",
                    State::Done=>"automatic",
                    State::Planned=>"interrupt",
                    _=>"other",
                };
                crate::work::timing::stop(&self.conn,&t.id,stop_kind)?;
            }
            self.conn.execute(
                "UPDATE tasks SET state=?2, state_reason=?3, evidence=COALESCE(?4, evidence), closed_at=?5 WHERE id=?1",
                params![t.id, to.as_str(), stored_reason, evidence, closed],
            )?;
            if learn {
                if let Some(choice) = choice_of(to) {
                    let code = reason.and_then(|r| crate::reason::canonical_code(r).ok());
                    crate::graph::record(self, &crate::graph::Situation::from_task(&t, "close"), choice, code.as_deref())?;
                }
            }
            self.get_task(&t.id)
        })
    }

    /// Take back a mistaken completion while its day is still open. The learned
    /// "done" choice stays: it is never applied automatically, and the task is
    /// still expected to finish.
    pub fn reopen(&self, id: &str) -> Result<Task> {
        self.write_atomic(|| {
            let t = self.get_task(id)?;
            if t.state != State::Done {
                bail!("「{}」は{}です。完了した仕事だけ元に戻せます", t.title, t.state.label_ja());
            }
            if let Some(date) = &t.plan_date {
                if self.get_day(date)?.is_some_and(|d| d.closed_at.is_some()) {
                    bail!("{date} の日誌は確定済みのため、完了を取り消せません");
                }
            }
            crate::work::ensure_unsubmitted(self, &t.id)?;
            let started = crate::work::timing::undo_finish(self, &t)?;
            let to = match (&t.plan_date, started) {
                (None, _) => State::Backlog,
                (_, true) => State::InProgress,
                (_, false) => State::Planned,
            };
            self.conn.execute(
                "UPDATE tasks SET state=?2, state_reason=NULL, evidence=NULL, closed_at=NULL,
                 decided_by=CASE WHEN decided_by LIKE 'observe:%' THEN NULL ELSE decided_by END WHERE id=?1",
                params![t.id, to.as_str()],
            )?;
            if let Some(source) = t.source_ref.as_deref().filter(|s| !s.trim().is_empty()) {
                crate::work::distrust_source(self, source)?;
            }
            crate::work::dependency::pause_blocked(self)?;
            self.get_task(&t.id)
        })
    }

    /// Preserve a closed day's decision, but keep a single linked unscheduled
    /// successor. A reply releases it without touching that day's history.
    pub fn continue_waiting(&self, id: &str, expected: &[serde_json::Value]) -> Result<Task> {
        self.write_atomic(|| {
            let t = self.get_task(id)?;
            if !t.state.is_open() { bail!("未確定のタスクだけ相手待ちを継続できます"); }
            crate::work::jobs::ensure_free(self,&t.id)?;
            let links = crate::commitment::blockers(self)?.remove(&t.id).unwrap_or_default();
            if links.is_empty() || links != expected {
                bail!("相手待ちの内容が変わりました。再表示してください");
            }
            let date = t.plan_date.as_deref().ok_or_else(|| anyhow::anyhow!("予定日がありません"))?;
            ensure_date_open(&self.conn, date)?;
            let child = new_id();
            let reason = crate::commitment::wait_summary(&links);
            crate::work::timing::stop(&self.conn,&t.id,"wait")?;
            self.conn.execute(
                "UPDATE tasks SET state='waiting', state_reason=?2, closed_at=?3 WHERE id=?1",
                params![t.id, reason, now()],
            )?;
            self.conn.execute(
                "INSERT INTO tasks(id,title,source,source_ref,due,estimate_min,state,carried_count,created_at,carried_from)
                 VALUES(?1,?2,?3,?4,?5,?6,'backlog',?7,?8,?9)",
                params![child, t.title, t.source, t.source_ref, t.due, t.estimate_min, t.carried_count, now(), t.id],
            )?;
            crate::work::resume::forward(self,&t.id,&child)?;
            self.get_task(&child)
        })
    }

    /// Carry to `to_date`. Returns the new task. Errors with CarryBlocked at the limit
    /// unless a rescheduled due date is given (which resets the counter).
    pub fn carry_over(
        &self,
        id: &str,
        reason: &str,
        to_date: &str,
        reschedule_due: Option<&str>,
    ) -> Result<Task> {
        self.carry_in(id, reason, to_date, reschedule_due, true)
    }

    pub(crate) fn carry_over_silent(
        &self,
        id: &str,
        reason: &str,
        to_date: &str,
        reschedule_due: Option<&str>,
    ) -> Result<Task> {
        self.carry_in(id, reason, to_date, reschedule_due, false)
    }

    fn carry_in(
        &self,
        id: &str,
        reason: &str,
        to_date: &str,
        reschedule_due: Option<&str>,
        learn: bool,
    ) -> Result<Task> {
        self.write_atomic(|| {
            let t = self.get_task(id)?;
            if !t.state.is_open() && t.state != State::Backlog {
                bail!("「{}」は既に {} です", t.title, t.state.label_ja());
            }
            crate::util::parse_date(to_date)?;
            if let Some(from) = &t.plan_date {
                ensure_date_open(&self.conn, from)?;
                if to_date <= from.as_str() { bail!("元の予定日より後の日を選んでください"); }
            }
            if crate::work::calendar::view(self, to_date)?["off"] == true {
                bail!("{to_date} は休業日です。別の勤務日を選んでください");
            }
            let code = crate::reason::canonical_code(reason)?;
            let ledger = crate::reason::reason_for_ledger(&code);
            let mut count = t.carried_count;
            let mut due = t.due.clone();
            if let Some(d) = reschedule_due {
                crate::util::parse_date(d)?;
                if t.due.as_deref() == Some(d) { bail!("期限を変える場合は別の日を指定してください"); }
                due = Some(d.to_string());
                count = 0;
            }
            if count >= MAX_CARRY {
                return Err(CarryBlocked { task: t }.into());
            }
            let new_id = new_id();
            crate::work::timing::stop(&self.conn,&t.id,"carry")?;
            self.conn.execute("INSERT OR IGNORE INTO days(date) VALUES(?1)", params![to_date])?;
            ensure_date_open(&self.conn, to_date)?;
            let changed = self.conn.execute(
                "UPDATE tasks SET state='carried', state_reason=?2, closed_at=?3
                 WHERE id=?1 AND state=?4 AND carried_count=?5",
                params![t.id, ledger, now(), t.state.as_str(), t.carried_count],
            )?;
            if changed != 1 { bail!("タスクが同時に変更されました。再読み込みしてください"); }
            self.conn.execute(
                "INSERT INTO tasks(id,title,source,source_ref,due,estimate_min,plan_date,state,carried_count,created_at,carried_from)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,'planned',?8,?9,?10)",
                params![
                    new_id,
                    t.title,
                    t.source,
                    t.source_ref,
                    due,
                    t.estimate_min,
                    to_date,
                    count + 1,
                    now(),
                    t.id
                ],
            )?;
            if learn {
                crate::graph::record(
                    self,
                    &crate::graph::Situation::from_task(&t, "close"),
                    "carry",
                    Some(&code),
                )?;
            }
            crate::work::resume::forward(self,&t.id,&new_id)?;
            crate::work::jobs::forward(self,&t.id,&new_id)?;
            self.get_task(&new_id)
        })
    }

    pub(crate) fn mark_decided(&self, id: &str, edge_id: &str) -> Result<()> {
        let t = self.get_task(id)?;
        self.conn.execute(
            "UPDATE tasks SET decided_by=?2 WHERE id=?1",
            params![t.id, format!("graph:{edge_id}")],
        )?;
        Ok(())
    }

    pub(crate) fn mark_observed(&self, id: &str, source_ref: &str) -> Result<()> {
        let marker = format!("observe:{source_ref}");
        self.conn.execute(
            "UPDATE tasks SET decided_by=?2, evidence=?3 WHERE id=?1",
            params![id, marker, marker],
        )?;
        Ok(())
    }

    /// The still-open task created by carrying `parent_id`, if one exists.
    pub(crate) fn open_child(&self, parent_id: &str) -> Result<Option<Task>> {
        let parent = self.get_task(parent_id)?;
        let v = self.query_tasks(
            &format!(
                "SELECT {TASK_COLS} FROM tasks WHERE carried_from=?1 AND state IN ('planned','in_progress') ORDER BY created_at DESC"
            ),
            &[&parent.id],
        )?;
        Ok(v.into_iter().next())
    }

    /// Record a suggestion. The task stays open until [`Self::commit_proposal`].
    pub fn set_proposal(
        &self,
        id: &str,
        state: State,
        reason: Option<&str>,
        confidence: Option<f64>,
    ) -> Result<Task> {
        let t = self.get_task(id)?;
        let code = match reason {
            Some(r) if !r.trim().is_empty() => Some(crate::reason::canonical_code(r)?),
            _ => None,
        };
        self.conn.execute(
            "UPDATE tasks SET proposed_state=?2, proposed_reason_code=?3, proposal_confidence=?4 WHERE id=?1",
            params![t.id, state.as_str(), code, confidence],
        )?;
        self.get_task(&t.id)
    }

    /// Turn a stored proposal into a silent ledger move, then clear the proposal columns.
    pub fn commit_proposal(&self, id: &str) -> Result<Task> {
        let t = self.get_task(id)?;
        let Some(proposed) = t.proposed_state.clone() else {
            bail!("提案がありません");
        };
        let Some(to) = State::parse(&proposed) else {
            bail!("未知の提案状態: {proposed}");
        };
        let reason = t.proposed_reason_code.clone();
        if to == State::Carried {
            let base = t.plan_date.clone().unwrap_or_else(crate::util::today);
            let dest = crate::work::carry::default_target(self, &base)?;
            let r = reason.unwrap_or_else(|| "待ち".to_string());
            self.carry_over_silent(&t.id, &r, &dest, None)?;
        } else {
            self.transition_silent(&t.id, to, reason.as_deref(), None)?;
        }
        self.conn.execute(
            "UPDATE tasks SET proposed_state=NULL, proposed_reason_code=NULL, proposal_confidence=NULL WHERE id=?1",
            params![t.id],
        )?;
        self.get_task(&t.id)
    }

    /// Split into new tasks on `to_date`; the original is dropped with a split reason.
    pub fn split(&self, id: &str, titles: &[String], reason: &str, to_date: &str) -> Result<Vec<Task>> {
        let t = self.get_task(id)?;
        if t.state.is_terminal() {
            bail!("「{}」は既に {} です", t.title, t.state.label_ja());
        }
        let titles: Vec<&str> = titles.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if titles.len() < 2 {
            bail!("分割先は 2 つ以上指定してください");
        }
        if reason.trim().is_empty() {
            bail!("分割理由を指定してください");
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("INSERT OR IGNORE INTO days(date) VALUES(?1)", params![to_date])?;
        ensure_date_open(&tx, to_date)?;
        crate::work::jobs::ensure_free(self,&t.id)?;
        crate::work::timing::stop(&tx,&t.id,"split")?;
        let changed = tx.execute(
            "UPDATE tasks SET state='dropped', state_reason=?2, closed_at=?3
             WHERE id=?1 AND state=?4 AND plan_date IS ?5",
            params![t.id, format!("分割: {}", reason.trim()), now(), t.state.as_str(), t.plan_date],
        )?;
        if changed != 1 { bail!("タスクが同時に変更されました。再読み込みしてください"); }
        let mut ids = Vec::new();
        for title in titles {
            let nid = new_id();
            tx.execute(
                "INSERT INTO tasks(id,title,source,source_ref,due,estimate_min,plan_date,state,carried_count,created_at,carried_from)
                 VALUES(?1,?2,?3,?4,?5,NULL,?6,'planned',0,?7,?8)",
                params![nid, title, t.source, t.source_ref, t.due, to_date, now(), t.id],
            )?;
            ids.push(nid);
        }
        tx.commit()?;
        ids.iter().map(|i| self.get_task(i)).collect()
    }

    // ---------- candidates ----------

    /// Returns None when the source_ref was already rejected or already exists.
    pub fn add_candidate(&self, title: &str, source: &str, source_ref: Option<&str>) -> Result<Option<Candidate>> {
        self.write_atomic(|| self.add_candidate_in(title, source, source_ref))
    }

    fn add_candidate_in(&self, title: &str, source: &str, source_ref: Option<&str>) -> Result<Option<Candidate>> {
        let title = title.trim();
        if title.is_empty() {
            bail!("タイトルが空です");
        }
        if let Some(r) = source_ref {
            let rejected: Option<String> = self
                .conn
                .query_row("SELECT source_ref FROM rejected_refs WHERE source_ref=?1", params![r], |x| x.get(0))
                .optional()?;
            if rejected.is_some() {
                return Ok(None);
            }
            let exists: Option<String> = self
                .conn
                .query_row("SELECT id FROM candidates WHERE source_ref=?1", params![r], |x| x.get(0))
                .optional()?;
            if exists.is_some() {
                return Ok(None);
            }
        }
        let id = new_id();
        self.conn.execute(
            "INSERT INTO candidates(id,title,source,source_ref,created_at,status) VALUES(?1,?2,?3,?4,?5,'open')",
            params![id, title, source, source_ref, now()],
        )?;
        Ok(Some(self.get_candidate(&id)?))
    }

    pub fn get_candidate(&self, idish: &str) -> Result<Candidate> {
        let up = idish.trim().to_uppercase();
        let mut st = self.conn.prepare(
            "SELECT id,title,source,source_ref,created_at,status FROM candidates WHERE id=?1 OR id LIKE ?2 OR id LIKE ?3",
        )?;
        let v: Vec<Candidate> = st
            .query_map(params![up, format!("{up}%"), format!("%{up}")], row_to_candidate)?
            .collect::<rusqlite::Result<_>>()?;
        match v.len() {
            0 => bail!("候補が見つかりません: {idish}"),
            1 => Ok(v.into_iter().next().unwrap()),
            n => bail!("{idish} に一致する候補が {n} 件あります"),
        }
    }

    /// Invariant 4: stale candidates first.
    pub fn open_candidates(&self) -> Result<Vec<Candidate>> {
        let mut st = self.conn.prepare(
            "SELECT id,title,source,source_ref,created_at,status FROM candidates WHERE status='open' ORDER BY created_at",
        )?;
        let v: Vec<Candidate> = st.query_map([], row_to_candidate)?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn accept_candidate(&self, id: &str, plan_date: Option<&str>) -> Result<Task> {
        self.accept_in(id, plan_date, true, true)
    }

    pub(crate) fn accept_candidate_silent(&self, id: &str, plan_date: Option<&str>) -> Result<Task> {
        self.accept_in(id, plan_date, false, true)
    }

    // A confirmed comparison supplies its own title, scope and response time.
    pub(crate) fn accept_booking(&self, id: &str, date: &str) -> Result<Task> {
        self.accept_in(id, Some(date), false, false)
    }

    fn accept_in(&self, id: &str, plan_date: Option<&str>, learn: bool, parse: bool) -> Result<Task> {
        self.write_atomic(|| {
            let c = self.get_candidate(id)?;
            if c.status != "open" {
                bail!("候補「{}」は既に {} です", c.title, c.status);
            }
            let task_id = new_id();
            let tx = &self.conn;
            if let Some(date) = plan_date {
                tx.execute("INSERT OR IGNORE INTO days(date) VALUES(?1)", params![date])?;
                ensure_date_open(tx, date)?;
            }
            let changed = tx.execute(
                "UPDATE candidates SET status='accepted', task_id=?2 WHERE id=?1 AND status='open'",
                params![c.id, task_id],
            )?;
            if changed != 1 { bail!("候補が同時に変更されました。再読み込みしてください"); }
            let state = if plan_date.is_some() { State::Planned } else { State::Backlog };
            tx.execute(
                "INSERT INTO tasks(id,title,source,source_ref,plan_date,state,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![task_id, c.title, c.source, c.source_ref, plan_date, state.as_str(), now()],
            )?;
            let t = self.get_task(&task_id)?;
            if learn {
                let choice = if plan_date.is_some() { "today" } else { "backlog" };
                let anchor = plan_date
                    .map(|s| s.to_string())
                    .unwrap_or_else(crate::util::today);
                crate::graph::record(
                    self,
                    &crate::graph::Situation::intake(&c.title, &c.source, &anchor),
                    choice,
                    None,
                )?;
            }
            if parse { crate::work::entry::from_candidate(self, &c, t) } else { Ok(t) }
        })
    }

    pub fn reject_candidate(&self, id: &str) -> Result<()> {
        self.reject_in(id, true)
    }

    pub(crate) fn reject_candidate_silent(&self, id: &str) -> Result<()> {
        self.reject_in(id, false)
    }

    fn reject_in(&self, id: &str, learn: bool) -> Result<()> {
        self.write_atomic(|| {
            let c = self.get_candidate(id)?;
            if c.status != "open" {
                bail!("候補「{}」は既に {} です", c.title, c.status);
            }
            self.conn.execute("UPDATE candidates SET status='rejected' WHERE id=?1", params![c.id])?;
            if let Some(r) = &c.source_ref {
                self.conn
                    .execute("INSERT OR IGNORE INTO rejected_refs(source_ref) VALUES(?1)", params![r])?;
            }
            if learn {
                let anchor = crate::util::today();
                crate::graph::record(
                    self,
                    &crate::graph::Situation::intake(&c.title, &c.source, &anchor),
                    "reject",
                    None,
                )?;
            }
            Ok(())
        })
    }

    /// Park a candidate. The row stays, and `rejected_refs` is left untouched.
    pub fn shelve_candidate(&self, id: &str) -> Result<()> {
        self.shelve_in(id, true)
    }

    pub(crate) fn shelve_candidate_silent(&self, id: &str) -> Result<()> {
        self.shelve_in(id, false)
    }

    fn shelve_in(&self, id: &str, learn: bool) -> Result<()> {
        self.write_atomic(|| {
            let c = self.get_candidate(id)?;
            if c.status != "open" {
                bail!("候補「{}」は既に {} です", c.title, c.status);
            }
            self.conn
                .execute("UPDATE candidates SET status='shelved' WHERE id=?1", params![c.id])?;
            if learn {
                let anchor = crate::util::today();
                crate::graph::record(
                    self,
                    &crate::graph::Situation::intake(&c.title, &c.source, &anchor),
                    "shelve",
                    None,
                )?;
            }
            Ok(())
        })
    }

    // ---------- events ----------

    /// Replace all events for `date` with `events` (empty clears that day).
    pub fn upsert_events(&self, date: &str, events: Vec<Event>) -> Result<()> {
        self.replace_calendar(date, events, "local", "complete")
    }

    pub fn replace_calendar(&self, date: &str, events: Vec<Event>, source: &str, status: &str) -> Result<()> {
        crate::util::parse_date(date)?;
        self.write_atomic(|| {
            match status {
                "failed" => {}
                "partial" => {
                    self.conn.execute("DELETE FROM events WHERE date=?1 AND source=?2", params![date,source])?;
                    self.insert_calendar_events(date, &events)?;
                }
                "complete" => {
                    self.conn.execute("DELETE FROM events WHERE date=?1", params![date])?;
                    self.insert_calendar_events(date, &events)?;
                }
                _ => bail!("予定の取得状態が不明です"),
            }
            crate::work::calendar::imported(self, date, source, status)
        })
    }

    fn insert_calendar_events(&self, date: &str, events: &[Event]) -> Result<()> {
        for e in events {
            let conflict: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE entry_id=?1 AND source<>?2)",
                params![e.entry_id,e.source],|r| r.get(0))?;
            if conflict { bail!("別の取込元に同じ予定 ID があります。元の予定を保護しました"); }
            self.conn.execute(
                "INSERT OR REPLACE INTO events(entry_id,date,start,end,subject,location,organizer,is_organizer,source,synced_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    e.entry_id,
                    date,
                    e.start,
                    e.end,
                    e.subject,
                    e.location,
                    e.organizer,
                    e.is_organizer as i64,
                    e.source,
                    e.synced_at
                ],
            )?;
        }
        Ok(())
    }

    pub fn events_for_day(&self, date: &str) -> Result<Vec<Event>> {
        let mut st = self.conn.prepare(
            "SELECT entry_id,date,start,end,subject,location,organizer,is_organizer,source,synced_at
             FROM events WHERE date=?1 ORDER BY start",
        )?;
        let rows = st.query_map(params![date], |r| {
            Ok(Event {
                entry_id: r.get(0)?,
                date: r.get(1)?,
                start: r.get(2)?,
                end: r.get(3)?,
                subject: r.get(4)?,
                location: r.get(5)?,
                organizer: r.get(6)?,
                is_organizer: r.get::<_, i64>(7)? != 0,
                source: r.get(8)?,
                synced_at: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

fn choice_of(to: State) -> Option<&'static str> {
    match to {
        State::Done => Some("done"),
        State::NotDone => Some("not_done"),
        State::Dropped => Some("drop"),
        State::InProgress => Some("start"),
        _ => None,
    }
}

fn migrate(conn: &Connection) -> Result<()> {
    for (column, decl) in [
        ("carried_from", "TEXT"),
        ("proposed_state", "TEXT"),
        ("proposed_reason_code", "TEXT"),
        ("proposal_confidence", "REAL"),
        ("state_note", "TEXT"),
        ("decided_by", "TEXT"),
    ] {
        ensure_column(conn, "tasks", column, decl)?;
    }
    conn.execute_batch(crate::graph::GRAPH_SCHEMA)?;
    conn.execute_batch(crate::learning::SCHEMA)?;
    conn.execute_batch(crate::screen::SCHEMA)?;
    crate::commitment::migrate(conn)?;
    conn.execute_batch(crate::work::SCHEMA)?;
    conn.pragma_update(None, "user_version", 3)?;
    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    if names.iter().any(|n| n.eq_ignore_ascii_case(column)) {
        return Ok(());
    }
    conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"), [])?;
    Ok(())
}
