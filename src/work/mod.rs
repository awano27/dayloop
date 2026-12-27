//! Local work ledger shared by the dashboard, CLI and MCP. Every proposal is
//! read under a snapshot. A confirmed change, its history and its retry receipt
//! commit together while the SQLite writer lock is held.
pub(crate) mod brief;
pub(crate) mod calendar;
pub mod carry;
mod decisions;
mod delivery;
pub(crate) mod entry;
pub(crate) mod dependency;
mod forecast;
mod impact;
pub(crate) mod jobs;
mod report;
pub(crate) mod resume;
pub(crate) mod schedule;
mod signals;
pub(crate) mod timing;
pub(crate) mod worker;

use crate::{model::Task, store::Store};
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

pub(crate) use delivery::ensure_unsubmitted;
pub(crate) use delivery::needs_review;
pub(crate) use delivery::portfolio;
pub(crate) use delivery::protected;
pub(crate) use delivery::submission_checks;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS work_records(
 kind TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
 data TEXT NOT NULL, PRIMARY KEY(kind,id));
CREATE TABLE IF NOT EXISTS work_changes(
 seq INTEGER PRIMARY KEY, kind TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL,
 action TEXT NOT NULL, before_data TEXT, after_data TEXT NOT NULL,
 reason TEXT, evidence TEXT, decided_at TEXT NOT NULL, UNIQUE(kind,id,revision));
CREATE TRIGGER IF NOT EXISTS work_history_immutable BEFORE UPDATE ON work_changes
 BEGIN SELECT RAISE(ABORT,'work history is immutable'); END;
CREATE TRIGGER IF NOT EXISTS work_history_kept BEFORE DELETE ON work_changes
 BEGIN SELECT RAISE(ABORT,'work history is immutable'); END;
CREATE TABLE IF NOT EXISTS work_operations(
 op_id TEXT PRIMARY KEY, payload TEXT NOT NULL, result TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS work_worker_operations(
 scope TEXT NOT NULL, op_id TEXT NOT NULL, job_id TEXT NOT NULL, round INTEGER NOT NULL,
 payload TEXT NOT NULL, result TEXT NOT NULL, PRIMARY KEY(scope,op_id));
CREATE UNIQUE INDEX IF NOT EXISTS idx_active_job ON work_records(json_extract(data,'$.task_id'))
 WHERE kind='ai_job' AND json_extract(data,'$.state') NOT IN ('completed','cancelled');
CREATE INDEX IF NOT EXISTS idx_tasks_carried_from ON tasks(carried_from);
CREATE INDEX IF NOT EXISTS idx_decisions_by_commitment ON commitment_decisions(commitment_id);
CREATE TABLE IF NOT EXISTS work_intervals(
 seq INTEGER PRIMARY KEY, task_id TEXT NOT NULL, started_at TEXT NOT NULL, ended_at TEXT,
 estimate_min INTEGER, stop_kind TEXT, start_kind TEXT NOT NULL DEFAULT 'start');
CREATE INDEX IF NOT EXISTS idx_work_interval_task ON work_intervals(task_id,seq);
CREATE UNIQUE INDEX IF NOT EXISTS idx_single_active_interval ON work_intervals((1)) WHERE ended_at IS NULL;
"#;

// A compact content marker for comparing a preview with a fresh snapshot.
// This is an optimistic concurrency check, never an authorization token.
fn fingerprint(value: &Value) -> String {
    let hash = value
        .to_string()
        .bytes()
        .fold(0x6c62272e07bb014262b821756295c58du128, |h, b| {
            (h ^ u128::from(b)).wrapping_mul(0x0000000001000000000000000000013b)
        });
    format!("view1:{hash:032x}")
}

/// The user took back a completion, so a closed source no longer proves it.
pub(crate) fn distrust_source(store: &Store, source_ref: &str) -> Result<()> {
    if !source_distrusted(store, source_ref)? {
        save(store, "reopened_source", "set", json!({"id":source_ref}), Some("本人が完了を取り消し"), None)?;
    }
    Ok(())
}
pub(crate) fn source_distrusted(store: &Store, source_ref: &str) -> Result<bool> {
    Ok(find(store, "reopened_source", source_ref)?.is_some())
}

fn uid() -> String {
    ulid::Ulid::new().to_string()
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}
fn time(value: &str) -> Result<String> {
    Ok(DateTime::parse_from_rfc3339(value)
        .context("タイムゾーン付き日時を指定してください")?
        .to_utc()
        .to_rfc3339_opts(SecondsFormat::Nanos, true))
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 32768)
        .with_context(|| format!("{k} に空でない文字列を指定してください"))
}
fn optional<'a>(v: &'a Value, k: &str) -> Result<Option<&'a str>> {
    if v[k].is_null() {
        Ok(None)
    } else {
        text(v, k).map(Some)
    }
}
fn integer(v: &Value, k: &str, low: i64, high: i64) -> Result<i64> {
    v[k].as_i64()
        .filter(|n| (low..=high).contains(n))
        .with_context(|| format!("{k} は {low}～{high} の整数で指定してください"))
}
fn exact_task(store: &Store, id: &str) -> Result<Task> {
    let task = store.get_task(id)?;
    ensure!(task.id == id, "仕事は完全なIDで指定してください");
    Ok(task)
}

fn records(store: &Store, kind: &str) -> Result<Vec<Value>> {
    let mut q = store
        .connection()
        .prepare("SELECT data FROM work_records WHERE kind=?1 ORDER BY id")?;
    let rows = q.query_map([kind], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
fn find(store: &Store, kind: &str, id: &str) -> Result<Option<Value>> {
    let raw: Option<String> = store
        .connection()
        .query_row(
            "SELECT data FROM work_records WHERE kind=?1 AND id=?2",
            params![kind, id],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
}
fn current(store: &Store, kind: &str, v: &Value) -> Result<Value> {
    let row = find(store, kind, text(v, "id")?)?
        .context("対象が見つかりません。完全なIDを確認してください")?;
    ensure!(
        v["expected_revision"] == row["revision"],
        "表示後に変更されました。再読み込みしてください"
    );
    Ok(row)
}

/// Caller must hold the write lock. 'after' contains the previous revision for
/// updates, or no revision for a new record. This also protects nested writes.
fn save(
    store: &Store,
    kind: &str,
    action: &str,
    mut after: Value,
    reason: Option<&str>,
    evidence: Option<&str>,
) -> Result<Value> {
    let conn = store.connection();
    ensure!(!conn.is_autocommit(), "記録にはトランザクションが必要です");
    let id = text(&after, "id")?.to_string();
    let before = find(store, kind, &id)?;
    let rev = before
        .as_ref()
        .and_then(|b| b["revision"].as_i64())
        .unwrap_or(0);
    ensure!(
        after["revision"].as_i64().unwrap_or(0) == rev,
        "記録が変わりました。再読み込みしてください"
    );
    let at = now();
    after["revision"] = json!(rev + 1);
    after["updated_at"] = json!(at);
    conn.execute(
        "INSERT INTO work_records(kind,id,revision,data) VALUES(?1,?2,?3,?4)
         ON CONFLICT(kind,id) DO UPDATE SET revision=excluded.revision,data=excluded.data",
        params![kind, id, rev + 1, after.to_string()],
    )?;
    conn.execute(
        "INSERT INTO work_changes(kind,id,revision,action,before_data,after_data,reason,evidence,decided_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![kind,id,rev+1,action,before.as_ref().map(Value::to_string),after.to_string(),reason,evidence,at])?;
    Ok(after)
}

pub(crate) fn plan_state(store: &Store) -> Result<Value> {
    let schedule = crate::config::load().schedule;
    let mut q = store.connection().prepare(
        "SELECT kind,id,revision FROM work_records WHERE kind IN ('delivery','booking','calendar','dependency','resume','ai_job') ORDER BY kind,id")?;
    let rows = q
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"revisions":rows,"start":schedule.work_start,"end":schedule.close,"days":schedule.workdays}),
    )
}

fn spec(name: &str, description: &str, mut props: Value, required: &[&str], write: bool) -> Value {
    let mut need = required.to_vec();
    if write {
        props["op_id"] =
            json!({"type":"string","description":"操作ごとに一意。同一内容の再試行だけ再利用"});
        props["confirmed"] =
            json!({"type":"boolean","description":"本人が表示内容に同意した場合のみ true"});
        need.extend(["op_id", "confirmed"]);
    }
    json!({"name":name,"description":description,"inputSchema":{
        "type":"object","properties":props,"required":need,"additionalProperties":false
    }})
}
pub fn specs() -> Vec<Value> {
    let mut specs = delivery::specs();
    specs.push(entry::spec_entry());
    specs.extend(carry::specs());
    specs.extend(calendar::specs());
    specs.extend(impact::specs());
    specs.extend(brief::specs());
    specs.extend(resume::specs());
    specs.extend(dependency::specs());
    specs.extend(forecast::specs());
    specs.extend(report::specs());
    specs.extend(timing::specs());
    specs.extend(decisions::specs());
    specs
}

fn validate(mut available: impl Iterator<Item = Value>, name: &str, args: &Value) -> Result<()> {
    let spec = available
        .find(|s| s["name"] == name)
        .context("未対応の操作です")?;
    let schema = &spec["inputSchema"];
    for k in schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        ensure!(!args[k].is_null(), "{k} が必要です");
    }
    for (k, value) in args.as_object().context("JSON オブジェクトが必要です")? {
        let prop = &schema["properties"][k];
        ensure!(!prop.is_null(), "未対応の項目です {k}");
        let valid = match prop["type"].as_str() {
            Some("string") => value.is_string(),
            Some("boolean") => value.is_boolean(),
            Some("integer") => value.is_i64(),
            Some("array") => value.is_array(),
            Some("object") => value.is_object(),
            _ => false,
        };
        ensure!(valid || value.is_null(), "{k} の形式を確認してください");
    }
    Ok(())
}

pub fn dispatch(store: &Store, name: &str, args: &Value) -> Result<Value> {
    // Owner actions are local only. They are absent from the normal MCP
    // registry, and the MCP boundary checks the same registry on invocation.
    validate(specs().into_iter().chain(jobs::specs()), name, args)?;
    match name {
        "work_portfolio" => return store.read_snapshot(|| portfolio(store)),
        "work_suggest" => return store.read_snapshot(|| delivery::suggest(store, args)),
        "work_calendar" => {
            return store.read_snapshot(|| calendar::view(store, text(args, "date")?))
        }
        "work_compare" => return store.read_snapshot(|| impact::compare(store, args)),
        "work_carry_preview" => return store.read_snapshot(|| carry::preview(store, args)),
        "work_dependencies" => return store.read_snapshot(|| dependency::list(store)),
        "work_forecast" => return store.read_snapshot(|| forecast::preview(store, args)),
        "work_report" => return store.read_snapshot(|| report::draft(store, args)),
        "work_timing" => return store.read_snapshot(|| timing::view(store)),
        "work_decisions" => return store.read_snapshot(|| decisions::search(store, args)),
        "work_jobs" => return store.read_snapshot(|| jobs::view(store)),
        "work_insights" => return store.read_snapshot(|| timing::insights(store, args)),
        "work_resumes" => return store.read_snapshot(|| resume::list(store)),
        "work_brief" => {
            return store.read_snapshot(|| {
                crate::engine::today_view(
                    store,
                    &crate::util::resolve_date(optional(args, "date")?)?,
                )
            })
        }
        _ => {}
    }
    ensure!(args["confirmed"] == true, "本人の確認が必要です");
    let op = text(args, "op_id")?;
    let payload = json!([name, args]).to_string();
    let (mut result, fresh) = store.write_atomic(|| {
        let conn = store.connection();
        let prior: Option<(String, String)> = conn
            .query_row(
                "SELECT payload,result FROM work_operations WHERE op_id=?1",
                [op],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((saved, result)) = prior {
            ensure!(
                saved == payload,
                "同じ操作IDで内容が違います。再表示してください"
            );
            return Ok((serde_json::from_str(&result)?, false));
        }
        // Dashboard drafts can switch between a task and a commitment. Both
        // receipts must be checked under the same writer lock after a retry.
        if op.starts_with("entry-") {
            let used: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM commitment_operations WHERE op_id=?1)",
                [op],
                |r| r.get(0),
            )?;
            ensure!(!used, "相手待ちとして登録済みです。元の入力に戻り、同じ内容で再試行してください");
        }
        let out = match name {
            "work_entry" => entry::register(store, args)?,
            "work_carry" => carry::apply(store, args)?,
            "work_delivery" => delivery::edit(store, args)?,
            "work_link" => delivery::link(store, args)?,
            "work_submit" => delivery::submit(store, args)?,
            "work_delivery_check" => delivery::follow_up(store,args)?,
            "work_day" => calendar::edit(store, args)?,
            "work_accept" => impact::accept(store, args)?,
            "work_reply_record" => impact::record_reply(store, args)?,
            "work_check" => brief::answer(store, args)?,
            "work_resume" => resume::start(store, args)?,
            "work_dependency" => dependency::edit(store, args)?,
            "work_advance" => forecast::advance(store, args)?,
            "work_clock" => timing::clock(store, args)?,
            "work_time_review" => timing::review(store, args)?,
            "work_allowance" => timing::allowance(store, args)?,
            "work_correct" => decisions::correct(store, args)?,
            "work_job_draft" => jobs::draft(store, args)?,
            "work_job_decide" => jobs::decide(store, args)?,
            _ => bail!("未対応の操作です"),
        };
        conn.execute(
            "INSERT INTO work_operations(op_id,payload,result) VALUES(?1,?2,?3)",
            params![op, payload, out.to_string()],
        )?;
        Ok((out, true))
    })?;
    // Mirror only after a successful commit. A disk failure must not invite
    // the user to register a second copy of an already saved task.
    if fresh && store.connection().is_autocommit() {
        let days = [
            result["task"]["plan_date"].as_str(),
            result["from"].as_str(),
        ]
        .into_iter()
        .flatten()
        .map(String::from)
        .collect::<std::collections::BTreeSet<_>>();
        for day in days {
            if crate::markdown::export_if_open(store, &day).is_err() {
                result["journal_warning"] = json!("台帳には保存しましたが、日誌は更新できませんでした。保存先を確認し、日誌を再出力してください。");
            }
        }
    }
    Ok(result)
}
