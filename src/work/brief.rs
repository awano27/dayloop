//! A read-only briefing, independent of the import and end-of-day rituals.
use super::*;
use crate::{
    capacity::{boundary, ceil_min, Plan},
    commitment,
    model::State,
    util,
};
use chrono::NaiveDateTime;
use std::collections::BTreeMap;

pub(super) fn specs() -> Vec<Value> {
    vec![
        spec(
            "work_brief",
            "過去の未回答と今日の仮計画、優先する判断を表示。取込・自動判定・確定をしない",
            json!({"date":{"type":"string"}}),
            &[],
            false,
        ),
        spec(
            "work_check",
            "この日の未着手の仕事を今日中に行う意思を記録。完了・終業にはしない",
            json!({"date":{"type":"string"},"task_id":{"type":"string"},"revision":{"type":"string"}}),
            &["date", "task_id", "revision"],
            true,
        ),
    ]
}

// Deliberately ignore the moving clock, fetch time, op IDs, candidates,
// unrelated edits and cosmetic event metadata. A new meeting, reservation,
// linked deadline, dependency or estimate must invalidate just what it affects.
fn premises(store: &Store, date: &str, tasks: &[Task]) -> Result<BTreeMap<String, String>> {
    let c = calendar::view(store, date)?;
    let mut spans: Vec<_> = ["events", "busy"]
        .into_iter()
        .flat_map(|key| c[key].as_array().into_iter().flatten())
        .map(|e| (e["start"].as_str(), e["end"].as_str()))
        .collect();
    spans.sort();
    spans.dedup();
    let bookings: Vec<_> = records(store, "booking")?
        .into_iter()
        .filter(|b| b["date"] == date && tasks.iter().any(|t| b["id"] == t.id && t.state.is_open()))
        .map(|b| json!([b["id"], b["start"], b["end"]]))
        .collect();
    let calendar_key = fingerprint(&json!([
        date,
        c["start"],
        c["end"],
        c["status"],
        spans,
        bookings
    ]));
    let deliveries = delivery::expanded(store)?;
    let mut evidence = BTreeMap::<String, Vec<Value>>::new();
    for c in commitment::all(store.connection())? {
        let items = c["requirements"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if items.is_empty() {
            for id in commitment::descendants(store.connection(), &c["blocked_task_roots"])? {
                evidence
                    .entry(id)
                    .or_default()
                    .push(json!([c["id"], c["status"], c["reply_due"]]));
            }
        } else {
            for item in items {
                let basis = if item["received_at"].is_null() {
                    json!([c["id"], item["name"], c["status"], c["reply_due"]])
                } else {
                    json!([c["id"], item["name"], item["received_at"]])
                };
                for id in commitment::descendants(store.connection(), &item["task_ids"])? {
                    evidence.entry(id).or_default().push(basis.clone());
                }
            }
        }
    }
    // A later cancellation must not revive a pre-delegation answer. Include
    // only the local version of the affected job, never its private contents.
    let mut q=store.connection().prepare("SELECT json_extract(data,'$.task_id'),id,revision FROM work_records WHERE kind='ai_job' ORDER BY id")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        evidence.entry(r.get(0)?).or_default().push(json!([
            "ai_job",
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?
        ]));
    }
    let active = store.active_tasks()?;
    let mut work = BTreeMap::new();
    for d in &deliveries {
        let steps: Vec<_> = active
            .iter()
            .filter(|t| schedule::contains(d, &t.id))
            .map(|t| {
                json!([
                    t.id,
                    t.plan_date,
                    t.estimate_min,
                    t.due,
                    evidence.get(&t.id)
                ])
            })
            .collect();
        work.insert(text(d, "id")?, fingerprint(&json!(steps)));
    }
    let deps = records(store, "dependency")?;
    let mut result = BTreeMap::new();
    for t in tasks {
        let linked: Vec<_> = deliveries
            .iter()
            .filter(|d| schedule::contains(d, &t.id))
            .map(|d| {
                json!([
                    d["id"],
                    d["status"],
                    d["recipient"],
                    d["deadline"],
                    d["artifact"],
                    d["buffer_min"],
                    d["continuous"],
                    d["commitment_ids"],
                    d["id"].as_str().and_then(|id| work.get(id))
                ])
            })
            .collect();
        let waits = evidence.get(&t.id);
        let related: Vec<_> = deps
            .iter()
            .filter(|d| d["task_id"] == t.id || d["id"] == t.id)
            .collect();
        let key = fingerprint(&json!([
            calendar_key,
            t.id,
            t.title,
            t.estimate_min,
            t.due,
            t.carried_count,
            linked,
            waits,
            related
        ]));
        result.insert(t.id.clone(), key);
    }
    Ok(result)
}

pub(crate) fn capture_plan(store: &Store, date: &str) -> Result<()> {
    let tasks = store.tasks_for_day(date)?;
    let prior = find(store, "plan", date)?.unwrap_or_default();
    save(
        store,
        "plan",
        "confirm",
        json!({"id":date,"revision":prior["revision"],"premises":premises(store,date,&tasks)?}),
        Some("本人がこの日の予定を確定"),
        None,
    )?;
    Ok(())
}

fn check_state(store: &Store, date: &str, tasks: &[Task]) -> Result<(Value, bool)> {
    let basis = premises(store, date, tasks)?;
    let plan = find(store, "plan", date)?;
    let changed = plan.is_some_and(|p| {
        tasks
            .iter()
            .any(|t| t.state.is_open() && p["premises"][&t.id] != basis[&t.id])
    });
    let blocked = commitment::blocked_task_ids(store)?;
    let jobs = jobs::active(store)?;
    let graph = dependency::load(store)?;
    let mut checks = json!({});
    for task in tasks
        .iter()
        .filter(|t| t.state == State::Planned && !blocked.contains(&t.id))
    {
        if jobs.contains_key(&task.id)
            || resume::paused(store, &task.id)?
            || graph.predecessors.contains_key(&task.id)
            || graph.errors.contains_key(&task.id)
        {
            continue;
        }
        let record = find(store, "day_check", &task.id)?.unwrap_or_default();
        let key = &basis[&task.id];
        checks[&task.id] = json!({"answered":record["basis"]==*key && record["date"]==date,
            "revision":fingerprint(&json!([key,record["revision"]]))});
    }
    Ok((checks, changed))
}

pub(crate) fn checks(store: &Store, date: &str) -> Result<Value> {
    Ok(check_state(store, date, &store.tasks_for_day(date)?)?.0)
}

pub(super) fn answer(store: &Store, v: &Value) -> Result<Value> {
    let date = text(v, "date")?;
    util::parse_date(date)?;
    ensure!(
        store.get_day(date)?.is_none_or(|d| d.closed_at.is_none()),
        "終了した日の予定は変更できません"
    );
    let t = exact_task(store, text(v, "task_id")?)?;
    ensure!(
        t.plan_date.as_deref() == Some(date) && t.state == State::Planned,
        "この日の未着手の仕事を選択してください"
    );
    let tasks = store.tasks_for_day(date)?;
    let checks = check_state(store, date, &tasks)?.0;
    ensure!(
        checks[&t.id]["revision"] == text(v, "revision")? && checks[&t.id]["answered"] == false,
        "回答済みか状況が変わりました。今日の状況を再表示してください"
    );
    let prior = find(store, "day_check", &t.id)?.unwrap_or_default();
    let basis = premises(store, date, &tasks)?;
    let answer = save(
        store,
        "day_check",
        "keep",
        json!({"id":t.id,"date":date,"title":t.title,
        "revision":prior["revision"],"basis":basis[&t.id]}),
        Some("今日中にやる"),
        None,
    )?;
    Ok(json!({"check":answer,"answered":true}))
}

fn period(date: &str, at: NaiveDateTime, c: &Value) -> Result<&'static str> {
    let day = util::parse_date(date)?;
    let m = ceil_min(at.time());
    let start = boundary(day, text(c, "start")?, false).context("開始時刻を確認してください")?;
    let end = boundary(day, text(c, "end")?, true).context("終業時刻を確認してください")?;
    Ok(if day > at.date() {
        "morning"
    } else if day < at.date() || m >= end - 60 {
        "evening"
    } else if m < start + 120 {
        "morning"
    } else {
        "daytime"
    })
}

fn prompt(kind: &str, id: &str, title: &str, reason: &str, consequence: &str) -> Value {
    json!({"kind":kind,"id":id,"title":title,"reason":reason,"consequence":consequence})
}

// One decision, in descending order of urgency. A currently promised slot
// wins over an early reminder, but not an actual missed deadline or reply.
fn decision(
    view: &Value,
    cap: &Plan,
    tasks: &[Task],
    next: Option<&Task>,
    phase: &str,
    checks: &Value,
) -> Value {
    let questions = view["questions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let answered = |q: &Value| {
        q["kind"] == "commitment_check"
            && view["commitments"].as_array().is_some_and(|all| {
                all.iter()
                    .any(|c| c["id"] == q["target_id"] && c["status"] == "replied")
            })
    };
    let urgency = |id: &str| {
        cap.deadlines
            .iter()
            .filter(|d| d.commitment_ids.iter().any(|s| s == id))
            .map(|d| {
                (
                    d.latest.clone().unwrap_or_else(|| "00:00".into()),
                    d.deadline.clone(),
                )
            })
            .min()
            .unwrap_or_else(|| ("99:99".into(), String::new()))
    };
    let candidate = questions
        .iter()
        .filter(|q| {
            !answered(q)
                && matches!(
                    q["kind"].as_str(),
                    Some("commitment_update" | "commitment_check")
                )
        })
        .min_by_key(|q| {
            let update = q["kind"] == "commitment_update";
            let id = if update {
                &q["update"]["commitment_id"]
            } else {
                &q["target_id"]
            };
            (urgency(id.as_str().unwrap_or_default()), !update)
        });
    let pending = candidate.filter(|q| q["kind"] == "commitment_update");
    let due = candidate.filter(|q| q["kind"] == "commitment_check");
    for d in &cap.deadlines {
        if !matches!(d.status.as_str(), "late" | "buffer") {
            continue;
        }
        if pending.is_some_and(|q| {
            q["update"]["kind"] == "reply"
                && d.commitment_ids
                    .iter()
                    .any(|id| q["update"]["commitment_id"] == *id)
        }) {
            break;
        }
        let title = format!("{}への{}の期限を相談", d.recipient, d.artifact);
        let why = match (d.finish.as_deref(), d.late_min) {
            (Some(time), Some(m)) if m > 0 => format!("提出見込みは{time}。期限を{m}分過ぎます。"),
            (Some(time), _) => format!(
                "提出見込みは{time}。予備の{}分を確保できません。",
                d.buffer_min
            ),
            _ => "会議と残り作業を合わせると提出枠が足りません。".into(),
        };
        return prompt(
            "delivery",
            &d.id,
            &title,
            &why,
            "今の条件では予定どおりに提出できないおそれがあります。",
        );
    }
    if let Some(q) = pending {
        return prompt(
            "update",
            q["target_id"].as_str().unwrap_or_default(),
            &format!("{}の変更を確認", q["title"].as_str().unwrap_or("依頼")),
            "相手の返答や変更が届いています。",
            "確認するまで仕事の待ち条件と期限は変わりません。",
        );
    }
    if let Some(q) = due {
        let id = q["target_id"].as_str().unwrap_or_default();
        let c = view["commitments"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["id"] == id)
            .unwrap_or(&Value::Null);
        let target = c["counterparty"].as_str().unwrap_or("相手");
        let deliverable = cap
            .deadlines
            .iter()
            .find(|d| d.commitment_ids.iter().any(|s| s == id));
        let consequence = deliverable
            .map(|d| format!("{}への{}に影響します。", d.recipient, d.artifact))
            .unwrap_or_else(|| "未回答のままでは計画確定や終業ができません。".into());
        return prompt(
            "wait",
            id,
            &format!(
                "{target} / {}を確認",
                c["request"].as_str().unwrap_or("約束")
            ),
            "次に確認する時刻を迎えました。",
            &consequence,
        );
    }
    if !view["day"]["closed_at"].is_null() {
        return Value::Null;
    }
    if let Some(alert) = cap.booking_alerts.first() {
        return prompt(
            "replan",
            "",
            alert,
            "引き受けた時間と現在の予定が一致しません。",
            "次の仕事と時間が重なるおそれがあります。",
        );
    }
    let busy_now =
        next.is_some_and(|t| cap.booked_ids.contains(&t.id) && !cap.unavailable.contains(&t.id));
    if !busy_now {
        for d in &cap.deadlines {
            let name = format!("{}への{}", d.recipient, d.artifact);
            if d.status == "verify" {
                let postponed = view["submission_checks"].as_array().into_iter().flatten()
                    .find(|item|item["id"]==d.id)
                    .and_then(|item| item["follow_up"]["next_check"].as_str())
                    .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                    .is_some_and(|at|at.with_timezone(&chrono::Local).naive_local()>crate::demo::planning_now());
                if postponed {continue;}
                return prompt(
                    "verify",
                    &d.id,
                    &format!("{name}を提出したか確認"),
                    "未処理の関連作業はありません。",
                    "提出の記録がまだありません。仕事が残る場合は関連付けを確認してください。",
                );
            }
            if d.status == "unknown" {
                if !["confirmed", "complete"].contains(&cap.calendar_status.as_str())
                    || cap.invalid_events > 0
                {
                    return prompt(
                        "calendar",
                        &cap.date,
                        "勤務枠と予定を確認",
                        &format!("{name}の時間をまだ判定できません。"),
                        "会議と提出作業を同時に引き受けるおそれがあります。",
                    );
                }
                if let Some(id) = d.task_ids.iter().find(|id| cap.unestimated.contains(id)) {
                    return prompt(
                        "estimate",
                        id,
                        "提出までの残り時間を入力",
                        &format!("{name}の見積が不足しています。"),
                        "いつまでに返答が必要かを計算できません。",
                    );
                }
            }
            let date = util::parse_date(&cap.date).ok();
            let limit_at = d.latest.as_deref().and_then(|t| boundary(date?, t, false));
            let waits = view["commitments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| d.commitment_ids.iter().any(|id| c["id"] == *id))
                .filter(|c| {
                    let before = c["next_check"]
                        .as_str()
                        .and_then(|s| boundary(date?, s, true))
                        .zip(limit_at)
                        .is_some_and(|(a, b)| a < b);
                    next.is_none() || !before || d.status == "unknown"
                })
                .min_by_key(|c| c["next_check"].as_str().unwrap_or_default());
            if let Some(c) = waits {
                let id = c["id"].as_str().unwrap_or_default();
                let items = commitment::missing_names(c).join("・");
                let missing = format!(
                    "{} / {}",
                    c["counterparty"].as_str().unwrap_or("相手"),
                    if items.is_empty() {
                        c["request"].as_str().unwrap_or("返答")
                    } else {
                        &items
                    }
                );
                let limit = d
                    .latest
                    .as_ref()
                    .map(|last| format!("最終受領は{last}です。"))
                    .unwrap_or_else(|| "次の受領見込みを確認してください。".into());
                return prompt(
                    "wait",
                    id,
                    &format!("{missing}を確認"),
                    &format!("{name}に必要です。{limit}"),
                    "到着が遅れると、提出までの作業時間が不足します。",
                );
            }
            if d.status == "unknown" && d.notes.iter().any(|s| s.contains("今日の予定")) {
                return prompt(
                    "delivery",
                    &d.id,
                    &format!("{name}の作業日を確認"),
                    "今日の予定に入っていない作業があります。",
                    "未計画のままでは着手を忘れるおそれがあります。",
                );
            }
        }
    }
    if !busy_now {
        if let Some(r) = view["resumes"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| {
                r["ready"] == true
                    && r["date"] == cap.date
                    && next.is_some_and(|t| r["id"] == t.id && !cap.overflow.contains(&t.id))
            })
        {
            return prompt(
                "resume",
                r["id"].as_str().unwrap_or_default(),
                r["task_title"].as_str().unwrap_or("元の仕事"),
                "割り込みが終わりました。再開箇所を確認してください。",
                r["next_step"].as_str().unwrap_or_default(),
            );
        }
    }
    if let Some(t) = next {
        let end = phase == "evening";
        let answered = checks[&t.id]["answered"] == true;
        let reason = if busy_now {
            "引き受けた時間です。"
        } else if t.state == State::InProgress {
            "開始済みの仕事があります。"
        } else if end {
            "終業までに残りの仕事を確認してください。"
        } else if answered {
            "今日中に行うと確認しました。"
        } else if phase == "morning" {
            "今日の計画案の先頭です。"
        } else {
            "待ち条件のない次の仕事です。"
        };
        let consequence = if t.due.as_ref().is_some_and(|s| s <= &cap.date) {
            "今日を過ぎると期限を超えます。"
        } else if end {
            "終業時に完了か持ち越しかを確認します。"
        } else {
            ""
        };
        return prompt("next", &t.id, &t.title, reason, consequence);
    }
    if let Some(slot) = cap.reservations.first() {
        if let Some(c) = view["commitments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| {
                c["blocked_task_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == &slot.id))
            })
            .min_by_key(|c| c["next_check"].as_str().unwrap_or(""))
        {
            return prompt(
                "wait",
                c["id"].as_str().unwrap_or(""),
                &format!(
                    "{}の返答を確認",
                    c["counterparty"].as_str().unwrap_or("相手")
                ),
                &format!(
                    "「{}」のため{}〜{}を仮確保しています。",
                    slot.title, slot.start, slot.end
                ),
                "別の仕事を先に始めると、期限内の作業時間が不足するおそれがあります。",
            );
        }
    }
    if let Some(s) = cap.slots.iter().find(|s| cap.unavailable.contains(&s.id)) {
        return prompt(
            "slot",
            &s.id,
            &s.title,
            &format!("{}から{}までの約束です。", s.start, s.end),
            "開始時刻に間に合うよう、前の仕事を区切ってください。",
        );
    }
    if let Some((id, why)) = cap.dependency_notes.iter().next() {
        return prompt(
            "dependency",
            id,
            "先行作業を確認",
            why,
            "この仕事は前提がそろうまで開始できません。",
        );
    }
    if tasks.iter().any(|t| t.state.is_open()) && cap.calendar_status == "off" {
        return prompt(
            "calendar",
            &cap.date,
            "今日は休業日です",
            "この日の勤務枠を使わずに計算しています。",
            "日付を変えるか勤務時間を確認してください。",
        );
    }
    if let Some(q) = questions.iter().find(|q| answered(q)) {
        return prompt(
            "ack",
            q["target_id"].as_str().unwrap_or_default(),
            &format!(
                "「{}」の返答後の対応を確認",
                q["title"].as_str().unwrap_or("依頼")
            ),
            "返答を受領しています。決着または次の確認日時を記録してください。",
            "仕事の完了と、依頼の決着は別に記録します。",
        );
    }
    Value::Null
}

pub(crate) fn overview(
    store: &Store,
    date: &str,
    view: &Value,
    cap: &Plan,
    tasks: &[Task],
    next: Option<&Task>,
) -> Result<Value> {
    let phase = period(
        date,
        crate::demo::planning_now(),
        &calendar::view(store, date)?,
    )?;
    let mut previous = vec![];
    let mut pending = false;
    for day in view["unclosed_days"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let open = store.open_tasks_for_day(day)?;
        pending |= !open.is_empty();
        previous.push(json!({"date":day,"open":open}));
    }
    let (checks, changed) = check_state(store, date, tasks)?;
    let mut decision = decision(view, cap, tasks, next, phase, &checks);
    let jobs = jobs::active(store)?;
    let day = util::parse_date(date)?;
    let earliest = |id: &str| {
        cap.deadlines
            .iter()
            .filter(|d| d.task_ids.iter().any(|task| task == id))
            .filter_map(|d| Some((boundary(day, &d.deadline, false)? - d.buffer_min, d)))
            .filter(|(limit, _)| *limit < 1440)
            .min_by_key(|(limit, _)| *limit)
    };
    let booked =
        next.is_some_and(|t| cap.booked_ids.contains(&t.id) && !cap.unavailable.contains(&t.id));
    if !booked
        && matches!(
            decision["kind"].as_str(),
            None | Some("next" | "calendar" | "estimate" | "slot" | "ack")
        )
    {
        let pending = jobs
            .iter()
            .filter_map(|(id, j)| {
                let deadline = earliest(id);
                let review = matches!(
                    j.state.as_str(),
                    "received" | "review" | "failed" | "returned"
                );
                let own = j.due.as_deref().is_some_and(|d| d <= date);
                (deadline.is_some()
                    || review
                    || own
                    || (j.plan_date.as_str() <= date && decision.is_null()))
                .then_some((deadline, j, review, own))
            })
            .min_by_key(|(d, j, review, own)| {
                (
                    d.map(|(limit, _)| limit)
                        .unwrap_or(if *own { 1440 } else { i64::MAX }),
                    !*review,
                    j.updated_at.as_str(),
                )
            });
        if let Some((deadline, j, _, _)) = pending {
            let why = match j.state.as_str() {
                "received" | "review" => "成果物が届きました。本人のレビューが必要です。",
                "failed" => "依頼先から失敗の報告がありました。",
                "returned" => "差し戻した依頼案を確認してください。",
                "draft" => "依頼案を確認してから共有を承認してください。",
                "approved" => "承認済みです。まだクライアントが取得していません。",
                _ => "依頼先から成果物が届いていません。",
            };
            let impact = if let Some((_, d)) = deadline {
                let at = DateTime::parse_from_rfc3339(&d.deadline)?.with_timezone(&chrono::Local);
                let last = d
                    .latest
                    .as_deref()
                    .map(|time| format!("最終受領は{time}です。"))
                    .unwrap_or_default();
                format!(
                    "{}への{}の提出期限は{}です。{}本人確認の時間も残してください。",
                    d.recipient,
                    d.artifact,
                    at.format("%m/%d %H:%M"),
                    last
                )
            } else {
                "本人がレビューして完了を記録するまで、この仕事は未完了です。".to_owned()
            };
            decision = prompt(
                "job",
                &j.id,
                &format!("{} のAI依頼を確認", j.title),
                why,
                &impact,
            );
        }
    }
    if !booked
        && view["day"]["closed_at"].is_null()
        && matches!(
            decision["kind"].as_str(),
            None | Some("next" | "calendar" | "ack")
        )
    {
        let mut due = cap
            .unscheduled_due
            .iter()
            .filter(|id| !jobs.contains_key(*id))
            .map(|id| exact_task(store, id))
            .collect::<Result<Vec<_>>>()?;
        let requests = if due.is_empty() { Value::Null } else { entry::requests(store)? };
        // Deadlines without a time are day boundaries. A requested response
        // may fall earlier and must not be presented as an invented due date.
        due.sort_by_cached_key(|t| {
            let cutoff = t.due.as_ref().map(|d| format!("{d}T23:59"))
                .into_iter().chain(requests[&t.id].as_str().map(str::to_owned)).min();
            (cutoff, t.id.clone())
        });
        if let Some(t) = due.iter().find(|t| {
            !view["blocked_task_ids"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == &t.id))
        }) {
            let (kind, target, label) = match t.plan_date.as_deref() {
                None => ("restore", &t.id[..], "未計画に残っています。"),
                Some(from) if from < date => ("prior", from, "過去の未完了に残っています。"),
                _ => ("future", "forecast", "仕事の予定日が間に合いません。"),
            };
            let mut reason = String::new();
            if let Some(at) = requests[&t.id].as_str() {
                reason.push_str(&format!("回答希望は{}です。", at.replace('T', " ")));
            }
            if let Some(due) = &t.due {
                reason.push_str(&format!("仕事の期限は{due}です。"));
            }
            decision = prompt(
                kind,
                target,
                &format!("{} の作業日を確認", t.title),
                &format!("{reason}{label}"),
                "今日の作業に含めるか、日程の相談が必要です。",
            );
        }
    }
    let can_confirm = !pending
        && view["questions"].as_array().is_some_and(Vec::is_empty)
        && view["day"]["closed_at"].is_null();
    Ok(
        json!({"period":phase,"decision":decision,"previous":previous,"checks":checks,
        "plan_changed":changed,"can_confirm":can_confirm,"jobs":jobs}),
    )
}
