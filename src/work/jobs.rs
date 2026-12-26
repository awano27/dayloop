//! Owner side of a hand-off. Only explicitly typed share fields may cross
//! the worker boundary. A result never makes a task done on its own.
use super::*;
use crate::model::State;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const KIND: &str = "ai_job";

pub(super) fn specs() -> Vec<Value> {
    let s = json!({"type":"string"});
    let rev = json!({"type":"integer"});
    vec![
        spec(
            "work_jobs",
            "本人用の依頼、共有プレビューと履歴",
            json!({}),
            &[],
            false,
        ),
        spec(
            "work_job_draft",
            "依頼案を作成または修正。外部には渡さない",
            json!({"id":s,"task_id":s,"expected_revision":rev,"instruction":s,"excerpt":s}),
            &["task_id", "expected_revision", "instruction"],
            true,
        ),
        spec(
            "work_job_decide",
            "本人による承認・レビュー・完了・差し戻し・取消",
            json!({"id":s,"expected_revision":rev,"action":s,"preview_id":s,"note":s}),
            &["id", "expected_revision", "action"],
            true,
        ),
    ]
}

pub(super) fn state(row: &Value) -> Result<&str> {
    text(row, "state")
}
fn open(row: &Value) -> bool {
    row["state"] != "completed" && row["state"] != "cancelled"
}

// Safe metadata for Today's decisions and the scheduler. Do not expose the
// ticket, the private ledger history, or a worker's output here.
#[derive(serde::Serialize)]
pub(crate) struct Active {
    pub id: String,
    pub state: String,
    pub title: String,
    pub plan_date: String,
    pub due: Option<String>,
    pub updated_at: String,
}
pub(crate) fn active(store: &Store) -> Result<BTreeMap<String, Active>> {
    let mut q=store.connection().prepare(
        "SELECT t.id,w.id,json_extract(w.data,'$.state'),t.title,t.plan_date,t.due,json_extract(w.data,'$.updated_at')
         FROM work_records w JOIN tasks t ON t.id=json_extract(w.data,'$.task_id')
         WHERE w.kind='ai_job' AND json_extract(w.data,'$.state') NOT IN ('completed','cancelled')")?;
    let rows = q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            Active {
                id: r.get(1)?,
                state: r.get(2)?,
                title: r.get(3)?,
                plan_date: r.get(4)?,
                due: r.get(5)?,
                updated_at: r.get(6)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
fn linked(store: &Store, id: &str) -> Result<Option<Value>> {
    let raw:Option<String>=store.connection().query_row(
        "SELECT data FROM work_records WHERE kind='ai_job' AND json_extract(data,'$.task_id')=?1
         AND json_extract(data,'$.state') NOT IN ('completed','cancelled')",
        [id], |r|r.get(0)).optional()?;
    raw.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
}
pub(crate) fn ensure_free(store: &Store, id: &str) -> Result<()> {
    ensure!(
        linked(store, id)?.is_none(),
        "AI依頼が残っています。「AI依頼」で成果物をレビューするか、依頼を取り消してください"
    );
    Ok(())
}

/// The user's work can move to another day while a worker is busy. The
/// approved content and attempt stay fixed. Only the owner's revision moves.
pub(crate) fn forward(store: &Store, from: &str, to: &str) -> Result<()> {
    if let Some(mut job) = linked(store, from)? {
        job["task_id"] = json!(to);
        save(
            store,
            KIND,
            "carry",
            job,
            Some("持ち越し先に依頼を引き継ぎ"),
            None,
        )?;
    }
    Ok(())
}

fn eligible(store: &Store) -> Result<Vec<Task>> {
    let mut skip: BTreeSet<String> = crate::commitment::blocked_task_ids(store)?
        .into_iter()
        .collect();
    let deps = dependency::load(store)?;
    skip.extend(deps.errors.into_keys());
    skip.extend(
        deps.predecessors
            .into_iter()
            .filter_map(|(id, list)| (!list.is_empty()).then_some(id)),
    );
    for b in records(store, "booking")? {
        skip.insert(text(&b, "id")?.to_owned());
    }
    for r in records(store, "resume")?
        .iter()
        .filter(|r| r["status"] == "paused")
    {
        skip.insert(text(r, "id")?.to_owned());
    }
    let mut tasks = store.active_tasks()?;
    tasks.retain(|t| t.state == State::Planned && t.plan_date.is_some() && !skip.contains(&t.id));
    tasks.sort_by(|a, b| {
        (&a.plan_date, &a.created_at, &a.id).cmp(&(&b.plan_date, &b.created_at, &b.id))
    });
    Ok(tasks)
}
pub(super) fn ready(store: &Store, row: &Value) -> Result<()> {
    let id = text(row, "task_id")?;
    ensure!(eligible(store)?.iter().any(|t|t.id==id),"着手待ちの仕事を選び直してください。相手待ち・先行作業・中断・予約のある仕事は依頼できません");
    Ok(())
}

fn history(store: &Store) -> Result<BTreeMap<String, Vec<Value>>> {
    let mut q=store.connection().prepare(
        "SELECT id,action,after_data,reason,decided_at FROM work_changes WHERE kind='ai_job' ORDER BY seq")?;
    let mut rows = q.query([])?;
    let mut result = BTreeMap::<String, Vec<Value>>::new();
    while let Some(r) = rows.next()? {
        let action: String = r.get(1)?;
        let data: Value = serde_json::from_str(&r.get::<_, String>(2)?)?;
        result.entry(r.get(0)?).or_default().push(json!({
            "action":action,"at":r.get::<_,String>(4)?,"note":r.get::<_,Option<String>>(3)?,
            "state":data["state"],"revision":data["revision"],"round":data["round"],
            "output":(action=="result").then_some(&data["output"]),
            "share":matches!(action.as_str(),"draft"|"approve").then_some(&data["share"])
        }));
    }
    Ok(result)
}
fn local(store: &Store, mut row: Value, logs: &mut BTreeMap<String, Vec<Value>>) -> Result<Value> {
    let t = exact_task(store, text(&row, "task_id")?)?;
    row["task_title"] = json!(t.title);
    row["plan_date"] = json!(t.plan_date);
    row["due"] = json!(t.due);
    row["history"] = json!(logs.remove(text(&row, "id")?).unwrap_or_default());
    row.as_object_mut()
        .context("依頼が読み取れません")?
        .remove("claim_id");
    if row["state"] != "approved" {
        row["ticket"] = Value::Null;
    }
    Ok(row)
}
pub(super) fn view(store: &Store) -> Result<Value> {
    let mut logs = history(store)?;
    let mut busy = BTreeSet::new();
    let mut jobs = vec![];
    for item in records(store, KIND)? {
        if open(&item) {
            busy.insert(text(&item, "task_id")?.to_owned());
        }
        jobs.push(local(store, item, &mut logs)?);
    }
    jobs.sort_by(|a, b| b["updated_at"].as_str().cmp(&a["updated_at"].as_str()));
    let choices: Vec<_> = eligible(store)?
        .iter()
        .filter(|t| !busy.contains(&t.id))
        .map(|t| json!({"id":t.id,"title":t.title,"plan_date":t.plan_date,"due":t.due}))
        .collect();
    Ok(json!({"jobs":jobs,"choices":choices}))
}

pub(super) fn draft(store: &Store, v: &Value) -> Result<Value> {
    let task_id = text(v, "task_id")?;
    let instruction = text(v, "instruction")?;
    let excerpt = v["excerpt"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    ensure!(
        excerpt.is_none_or(|s| s.len() <= 32768),
        "抜粋を短くしてください"
    );
    let mut row = if optional(v, "id")?.is_some() {
        let row = current(store, KIND, v)?;
        ensure!(
            matches!(state(&row)?, "draft" | "returned" | "failed"),
            "承認後の依頼案は変更できません"
        );
        ensure!(
            row["task_id"] == task_id,
            "対象の仕事が変わりました。再読み込みしてください"
        );
        row
    } else {
        ensure!(v["expected_revision"] == 0, "新しい依頼は版0で作成します");
        ensure_free(store, task_id)?;
        json!({"id":uid(),"task_id":task_id,"round":0})
    };
    ready(store, &row)?;
    row["state"] = json!("draft");
    row["share"] = json!({"instruction":instruction,"excerpt":excerpt});
    row["preview_id"] = json!(uid());
    for k in ["ticket", "claim_id", "output", "feedback"] {
        row[k] = Value::Null;
    }
    let saved = save(store, KIND, "draft", row, None, None)?;
    Ok(json!({"job":local(store,saved,&mut history(store)?)?}))
}

pub(super) fn decide(store: &Store, v: &Value) -> Result<Value> {
    let mut row = current(store, KIND, v)?;
    let action = text(v, "action")?;
    let note = optional(v, "note")?;
    let prior = state(&row)?.to_owned();
    ensure!(open(&row), "完了または取消済みの依頼です");
    ensure!(
        matches!(action, "complete" | "return" | "cancel") == note.is_some(),
        "完了・差し戻し・取消には判断の根拠を入力してください"
    );
    ensure!(
        (action == "approve") == optional(v, "preview_id")?.is_some(),
        "承認時に共有プレビューを確認してください"
    );
    let next = match (prior.as_str(), action) {
        ("draft", "approve") => {
            ensure!(
                v["preview_id"] == row["preview_id"],
                "依頼案が変わりました。共有内容を確認し直してください"
            );
            ready(store, &row)?;
            row["ticket"] = json!(uid());
            row["round"] = json!(integer(&row, "round", 0, i64::MAX - 1)? + 1);
            "approved"
        }
        ("received", "review") => "review",
        ("review", "complete") => "completed",
        ("review", "return") => {
            row["feedback"] = json!(note);
            "returned"
        }
        (_, "cancel") => "cancelled",
        _ => bail!("この状態では実行できません。最新の依頼を確認してください"),
    };
    if matches!(next, "cancelled" | "completed" | "returned") {
        row["ticket"] = Value::Null;
        row["claim_id"] = Value::Null;
    }
    row["state"] = json!(next);
    // Release the task guard inside the same transaction as the person's
    // confirmation. A blocked task or failed receipt rolls back both writes.
    let saved = save(store, KIND, action, row, note, None)?;
    let mut result = json!({"job":local(store,saved,&mut history(store)?)?});
    if next == "completed" {
        let id = text(&result["job"], "task_id")?;
        let done = store.transition(id, State::Done, None, note)?;
        result["task"] = json!(done);
    }
    Ok(result)
}
