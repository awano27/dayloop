//! The day a task is due, the time its requester hopes for an answer and
//! the delivery it contributes to are distinct. Keep the clock off Task.due.
use super::*;
use crate::util;
use chrono::{Local, NaiveDateTime};

pub(super) fn spec_entry() -> Value {
    let string = json!({"type":"string"});
    spec(
        "work_entry",
        "確認した仕事を1回だけ登録。未計画を選択可。開始・送信はしない",
        json!({"title":string,"date":string,"due":string,"estimate_min":{"type":"integer"},
               "requested_at":{"type":"string","description":"回答希望（現地 YYYY-MM-DDTHH:MM）"},
               "backlog":{"type":"boolean"}}),
        &["title"],
        true,
    )
}

pub(crate) fn remember(store: &Store, id: &str, requested: Option<&str>) -> Result<()> {
    if let Some(at) = requested {
        let dt = NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M")
            .context("回答希望に日付と時刻を指定してください")?;
        ensure!(
            dt.format("%Y-%m-%dT%H:%M").to_string() == at
                && dt.and_local_timezone(Local).single().is_some(),
            "回答希望の現地日時を確認してください"
        );
        save(
            store,
            "request_time",
            "register",
            json!({"id":id,"requested_at":at}),
            None,
            None,
        )?;
    }
    Ok(())
}

/// Follow task lineage without duplicating the original request in every task.
pub(crate) fn requests(store: &Store) -> Result<Value> {
    let mut stmt = store.connection().prepare(
        "WITH RECURSIVE times(id, at) AS (
          SELECT id, json_extract(data, '$.requested_at') FROM work_records WHERE kind='request_time'
          UNION SELECT t.id, times.at FROM tasks t JOIN times ON t.carried_from=times.id
        ) SELECT id, at FROM times")?;
    let mut result = json!({});
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        result[r.get::<_, String>(0)?] = json!(r.get::<_, String>(1)?);
    }
    Ok(result)
}

pub(super) fn register(store: &Store, v: &Value) -> Result<Value> {
    let date = util::resolve_date(optional(v, "date")?)?;
    let plan = (v["backlog"] != true).then_some(date.as_str());
    let due = optional(v, "due")?;
    if let Some(day) = due {
        util::parse_date(day)?;
    }
    let t = store.add_task(
        text(v, "title")?,
        due,
        v["estimate_min"].as_i64(),
        "manual",
        None,
        plan,
    )?;
    remember(store, &t.id, optional(v, "requested_at")?)?;
    Ok(json!({"task":t,"requested_at":v["requested_at"]}))
}

/// Take back a registration made by mistake. Dropping the task would count it in
/// the weekly review, so the row goes away, but only while nothing else knows it.
pub(crate) fn undo(store: &Store, op_id: &str) -> Result<Value> {
    let day = store.write_atomic(|| {
        let conn = store.connection();
        let saved: Option<String> = conn
            .query_row(
                "SELECT result FROM work_operations WHERE op_id=?1 AND json_extract(payload,'$[0]')='work_entry'",
                [op_id],
                |r| r.get(0),
            )
            .optional()?;
        let saved: Value = serde_json::from_str(&saved.context("取り消せる登録がありません")?)?;
        let id = text(&saved["task"], "id")?;
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)", [id], |r| r.get(0))?;
        ensure!(exists, "この登録は取り消し済みです");
        let t = exact_task(store, id)?;
        let used: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_intervals WHERE task_id=?1)
              OR EXISTS(SELECT 1 FROM work_records WHERE kind<>'request_time' AND (id=?1 OR instr(data,?1)))
              OR EXISTS(SELECT 1 FROM commitments WHERE instr(data,?1))
              OR EXISTS(SELECT 1 FROM tasks WHERE carried_from=?1)
              OR EXISTS(SELECT 1 FROM candidates WHERE task_id=?1)",
            [id],
            |r| r.get(0),
        )?;
        ensure!(
            json!(t) == saved["task"] && !used,
            "登録後に変更や関連付けがあるため取り消せません。不要なら「操作」から取り下げてください"
        );
        conn.execute("DELETE FROM work_records WHERE kind='request_time' AND id=?1", [id])?;
        conn.execute("DELETE FROM tasks WHERE id=?1", [id])?;
        Ok(t.plan_date)
    })?;
    let mut result = json!({"undone":true});
    if day.is_some_and(|d| crate::markdown::export_if_open(store, &d).is_err()) {
        result["journal_warning"] =
            json!("登録は取り消しましたが、日誌は更新できませんでした。保存先を確認し、日誌を再出力してください。");
    }
    Ok(result)
}

pub(crate) fn parsed_candidate(candidate: &crate::model::Candidate) -> Option<Value> {
    let received = DateTime::parse_from_rfc3339(&candidate.created_at)
        .ok()?
        .with_timezone(&Local);
    let mut d = crate::quick::parse(&candidate.title, received).ok()?;
    if d["kind"] != "task" {
        return None;
    }
    if let Some(at) = d["requested_at"].as_str() {
        let now = crate::demo::planning_now();
        let dt = NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M").ok()?;
        d["timing_note"] = if dt <= now {
            json!("回答希望を過ぎています。時刻の相談または辞退を検討してください。")
        } else if dt.date() != now.date() {
            json!(format!(
                "回答希望は {} です。今日の作業でよいか確認してください。",
                dt.date()
            ))
        } else {
            Value::Null
        };
    }
    Some(d)
}

/// Called under the same writer lock as acceptance. Ambiguous text remains
/// verbatim on the task rather than being silently converted to a guess.
pub(crate) fn from_candidate(store: &Store, c: &crate::model::Candidate, t: Task) -> Result<Task> {
    let Some(d) = parsed_candidate(c).filter(|d| d["requested_at"].is_string()) else {
        return Ok(t);
    };
    store.connection().execute(
        "UPDATE tasks SET title=?1,due=?2,estimate_min=?3 WHERE id=?4",
        params![
            d["title"].as_str(),
            d["due"].as_str(),
            d["estimate_min"].as_i64(),
            t.id
        ],
    )?;
    remember(store, &t.id, d["requested_at"].as_str())?;
    exact_task(store, &t.id)
}
