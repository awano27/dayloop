//! Keep the stopping point on the task, not on its (non-unique) title.
//! A pause and the new appointment live in the same SQLite transaction.
use super::*;
use crate::{commitment, model::State};
use serde::Deserialize;

pub(super) fn specs() -> Vec<Value> {
    vec![
        spec(
            "work_resumes",
            "中断した仕事、再開箇所と資料の参照、再開できない理由を確認する",
            json!({}),
            &[],
            false,
        ),
        spec(
            "work_resume",
            "割り込みの終了と待ち条件の解消を確認して同じ仕事を再開する",
            json!({"id":{"type":"string"},"expected_revision":{"type":"integer"}}),
            &["id", "expected_revision"],
            true,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pause {
    pub task_id: String,
    pub remaining_min: i64,
}

pub(super) fn prepare(day: &mut schedule::Agenda, p: &Pause) -> Result<()> {
    ensure!(
        (1..=10080).contains(&p.remaining_min),
        "残り時間は1〜10080分で入力してください"
    );
    ensure!(
        !day.template.booked_ids.contains(&p.task_id),
        "すでに引き受けた時間枠との重なりを確認してください"
    );
    let j = day
        .jobs
        .iter_mut()
        .find(|j| {
            j.task.id == p.task_id
                && j.task.state == State::InProgress
                && j.task.plan_date.as_ref() == Some(&day.template.date)
                && j.links.is_empty()
        })
        .context("この日の進行中で相手待ちでない仕事を選び直してください")?;
    j.task.estimate_min = Some(p.remaining_min);
    Ok(())
}
fn line(v: &Value, key: &str, limit: usize) -> Result<Option<String>> {
    let Some(raw) = optional(v, key)? else {
        return Ok(None);
    };
    ensure!(
        raw.chars().count() <= limit && !raw.chars().any(char::is_control),
        "{key} は{limit}文字以内の1行で入力してください"
    );
    Ok(Some(raw.into()))
}

pub(super) fn pause(store: &Store, v: &Value, interrupt: &Task) -> Result<Value> {
    let input = &v["request"]["pause"];
    let note = &v["resume_note"];
    if input.is_null() {
        ensure!(note.is_null(), "中断する仕事を選んでください");
        return Ok(Value::Null);
    }
    ensure!(
        note.as_object().is_some_and(|o| o
            .keys()
            .all(|k| matches!(k.as_str(), "next_step" | "memo" | "reference"))),
        "再開時の次の一手を入力してください"
    );
    let next = line(note, "next_step", 500)?.context("再開時の次の一手を入力してください")?;
    let memo = line(note, "memo", 500)?;
    let reference = line(note, "reference", 2048)?;
    let t = exact_task(store, text(input, "task_id")?)?;
    let min = integer(input, "remaining_min", 1, 10080)?;
    ensure!(
        t.state == State::InProgress && t.plan_date == interrupt.plan_date,
        "元の仕事が変わりました。再試算してください"
    );
    let before = find(store, "resume", &t.id)?.unwrap_or_default();
    ensure!(before["status"] != "paused", "すでに中断しています");
    store.adjust_estimate(&t.id, min, t.estimate_min, t.state.as_str())?;
    store.transition_silent(&t.id, State::Planned, None, None)?;
    save(
        store,
        "resume",
        "pause",
        json!({"id":t.id,"task_id":t.id,"task_title":t.title,
        "date":t.plan_date,"revision":before["revision"],"status":"paused",
        "interruption_id":interrupt.id,"interruption_title":interrupt.title,
        "remaining_min":min,"previous_min":t.estimate_min,"next_step":next,"memo":memo,
        "reference":reference,"paused_at":now()}),
        Some("割り込みを受けて中断"),
        Some(&interrupt.id),
    )
}

pub(crate) fn paused(store: &Store, id: &str) -> Result<bool> {
    Ok(find(store, "resume", id)?.is_some_and(|r| r["status"] == "paused"))
}
pub(crate) fn schedule_changed(store: &Store, id: &str, date: &str) -> Result<()> {
    if let Some(mut r) =
        find(store, "resume", id)?.filter(|r| r["status"] == "paused" && r["date"] != date)
    {
        r["date"] = json!(date);
        save(
            store,
            "resume",
            "schedule",
            r,
            Some("再開する日を設定"),
            None,
        )?;
    }
    Ok(())
}
pub(crate) fn estimate_changed(store: &Store, id: &str, min: i64) -> Result<()> {
    if let Some(mut r) = find(store, "resume", id)?.filter(|r| r["status"] == "paused") {
        r["remaining_min"] = json!(min);
        save(
            store,
            "resume",
            "estimate",
            r,
            Some("中断中の残り時間を修正"),
            None,
        )?;
    }
    Ok(())
}
/// A carry has exactly one successor. Never duplicate an instruction across
/// split branches or attach it to an unrelated task with the same subject.
pub(crate) fn forward(store: &Store, from: &str, to: &str) -> Result<()> {
    if let Some(mut r) = find(store, "resume", from)?.filter(|r| r["status"] == "paused") {
        let child = exact_task(store, to)?;
        let mut next = r.clone();
        r["status"] = json!("forwarded");
        r["successor"] = json!(to);
        save(
            store,
            "resume",
            "forward",
            r,
            Some("持ち越し先へ再開箇所を引き継ぎ"),
            Some(to),
        )?;
        next["id"] = json!(to);
        next["task_id"] = json!(to);
        next["date"] = json!(child.plan_date);
        next["revision"] = json!(0);
        next["from"] = json!(from);
        save(
            store,
            "resume",
            "inherit",
            next,
            Some("前の仕事から引き継ぎ"),
            Some(from),
        )?;
    }
    Ok(())
}

fn reason(store: &Store, r: &Value, t: &Task, blocked: &[String]) -> Result<Option<String>> {
    let interruption = exact_task(store, text(r, "interruption_id")?)?;
    let why = if !interruption.state.is_terminal() {
        Some("割り込みの仕事が終わると再開できます")
    } else if blocked.contains(&t.id) {
        Some("相手の返答を確認してから再開します")
    } else if dependency::ensure_ready(store, &t.id).is_err() {
        Some("先行作業の確認が必要です")
    } else if t.state == State::Backlog {
        Some("受信箱で今日の予定に入れてください")
    } else if t.state != State::Planned || t.plan_date != r["date"].as_str().map(str::to_owned) {
        Some("元の仕事の状態が変わりました。予定を確認してください")
    } else if store
        .get_day(text(r, "date")?)?
        .is_some_and(|d| d.closed_at.is_some())
    {
        Some("この日は終了しています")
    } else {
        None
    };
    Ok(why.map(str::to_owned))
}
pub(crate) fn list(store: &Store) -> Result<Value> {
    let mut items = vec![];
    let mut active = vec![];
    let blocked = commitment::blocked_task_ids(store)?;
    for mut r in records(store, "resume")? {
        if r["status"] == "forwarded" {
            continue;
        }
        let t = exact_task(store, text(&r, "task_id")?)?;
        if t.state.is_terminal() {
            continue;
        }
        if r["status"] == "resumed" {
            if t.state == State::InProgress {
                r["remaining_min"] = json!(t.estimate_min);
                active.push(r);
            }
            continue;
        }
        let why = reason(store, &r, &t, &blocked)?;
        r["ready"] = json!(why.is_none());
        r["reason"] = json!(why);
        items.push(r);
    }
    items.sort_by(|a, b| b["paused_at"].as_str().cmp(&a["paused_at"].as_str()));
    Ok(json!({"items":items,"active":active}))
}
pub(super) fn start(store: &Store, v: &Value) -> Result<Value> {
    let mut row = current(store, "resume", v)?;
    ensure!(row["status"] == "paused", "中断中の仕事を選んでください");
    let task = exact_task(store, text(&row, "task_id")?)?;
    if let Some(why) = reason(store, &row, &task, &commitment::blocked_task_ids(store)?)? {
        bail!("{why}");
    }
    row["status"] = json!("resumed");
    row["resumed_at"] = json!(now());
    let saved = save(
        store,
        "resume",
        "resume",
        row,
        Some("中断した箇所から再開"),
        Some(&task.id),
    )?;
    let task = store.transition_silent(&task.id, State::InProgress, None, None)?;
    timing::begin(store, &task, "resume")?;
    Ok(json!({"task":task,"resume":saved}))
}
