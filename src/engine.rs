//! Side-effect-free snapshots: what the ledger looks like and what to ask the person.
//! CLI still asks via `rituals::Ui`; MCP returns these structs as JSON.

use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value};

use crate::model::{Candidate, State, Task};
use crate::store::{Store, CANDIDATE_STALE_DAYS, MAX_CARRY};
use crate::util::{days_since, short};

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub label: String,
    pub tool: Option<String>,
    pub args: Value,
    pub needs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Question {
    pub kind: String,
    pub target_id: String,
    pub title: String,
    pub question: String,
    pub default: usize,
    pub options: Vec<Choice>,
}

fn choice(label: &str, tool: Option<&str>, args: Value, needs: &[&str]) -> Choice {
    Choice {
        label: label.into(),
        tool: tool.map(|s| s.to_string()),
        args,
        needs: needs.iter().map(|s| s.to_string()).collect(),
    }
}

fn id_args(id: &str) -> Value {
    json!({ "id": id })
}

impl Question {
    pub(crate) fn job_pending(t: &Task) -> Self {
        let limited = t.carried_count >= MAX_CARRY;
        let carry = if limited {
            choice("期限を変えて依頼ごと持ち越す", Some("carry_over"), id_args(&t.id), &["reason", "reschedule_due"])
        } else {
            choice("AI依頼ごと持ち越す", Some("carry_over"), id_args(&t.id), &["reason"])
        };
        Self {
            kind:"ai_job".into(),target_id:t.id.clone(),title:t.title.clone(),
            question:format!("{} のAI依頼が残っています。完了・取消は本人が「AI依頼」で確認してください",t.title),
            default:0,
            options:vec![choice("本人がAI依頼を確認してから決める",None,json!({}),&[]),carry],
        }
    }

    pub fn close_or_wait(t: &Task, links: Option<&Vec<Value>>) -> Self {
        let Some(links) = links else {
            return Self::close_task(t);
        };
        Self {
            kind: "waiting_task".into(),
            target_id: t.id.clone(),
            title: t.title.clone(),
            question: format!(
                "{} は相手待ちです。{}。待ちを継続しますか",
                t.title,
                crate::commitment::wait_summary(links)
            ),
            default: 0,
            options: vec![
                choice(
                    "相手待ちを継続（未計画に戻す）",
                    Some("continue_waiting"),
                    json!({"id":t.id, "expected_links":links}),
                    &["confirmed"],
                ),
                choice("約束を確認してから決める", None, json!({}), &[]),
                choice(
                    "この仕事だけ取り下げる",
                    Some("drop_task"),
                    id_args(&t.id),
                    &["reason"],
                ),
            ],
        }
    }

    pub fn close_task(t: &Task) -> Self {
        let id = id_args(&t.id);
        Self {
            kind: "close_task".into(),
            target_id: t.id.clone(),
            title: t.title.clone(),
            question: format!("{} をどうしますか", t.title),
            default: 0,
            options: vec![
                choice("完了", Some("finish_task"), id.clone(), &[]),
                choice("未完了", Some("set_not_done"), id.clone(), &["reason"]),
                choice("持ち越し", Some("carry_over"), id.clone(), &["reason"]),
                choice("取り下げ", Some("drop_task"), id.clone(), &["reason"]),
            ],
        }
    }

    pub fn carry_blocked(t: &Task) -> Self {
        let id = id_args(&t.id);
        Self {
            kind: "carry_blocked".into(),
            target_id: t.id.clone(),
            title: t.title.clone(),
            question: format!(
                "「{}」は既に {} 回持ち越されています。分割・取り下げ・期限変更のどれかを選んでください",
                t.title, t.carried_count
            ),
            default: 0,
            options: vec![
                choice("分割する", Some("split_task"), id.clone(), &["titles", "reason"]),
                choice("取り下げる", Some("drop_task"), id.clone(), &["reason"]),
                choice(
                    "期限を変えて持ち越す",
                    Some("carry_over"),
                    id.clone(),
                    &["reason", "reschedule_due"],
                ),
                choice("後で決める", None, json!({}), &[]),
            ],
        }
    }

    pub fn candidate(c: &Candidate, date: &str) -> Self {
        let age = days_since(&c.created_at);
        let stale = if age >= CANDIDATE_STALE_DAYS {
            format!("  !! {age} 日放置")
        } else {
            String::new()
        };
        Self {
            kind: "candidate".into(),
            target_id: c.id.clone(),
            title: c.title.clone(),
            question: format!("{}  {}  ({}){stale}", short(&c.id), c.title, c.source),
            default: 0,
            options: vec![
                choice(
                    "今日の予定に入れる",
                    Some("accept_candidate"),
                    json!({ "id": c.id, "date": date }),
                    &[],
                ),
                choice(
                    "未計画に入れる",
                    Some("accept_candidate"),
                    json!({ "id": c.id, "backlog": true }),
                    &[],
                ),
                choice("却下", Some("reject_candidate"), id_args(&c.id), &[]),
                choice("後で決める", None, json!({}), &[]),
            ],
        }
    }

    pub fn backlog(t: &Task, date: &str) -> Self {
        Self {
            kind: "backlog".into(),
            target_id: t.id.clone(),
            title: t.title.clone(),
            question: format!("{}  {} を今日やりますか", short(&t.id), t.title),
            default: 0,
            options: vec![
                choice(
                    "今日やる",
                    Some("schedule_task"),
                    json!({ "id": t.id, "date": date }),
                    &[],
                ),
                choice("そのまま", None, json!({}), &[]),
            ],
        }
    }

    pub fn confirm_plan(date: &str, n: usize, plan_revision: &str) -> Self {
        Self {
            kind: "confirm_plan".into(),
            target_id: date.to_string(),
            title: format!("{date} の予定"),
            question: format!("{date} の予定 {n} 件をこの内容で確定しますか"),
            default: 0,
            options: vec![
                choice(
                    "確定する",
                    Some("confirm_plan"),
                    json!({ "date": date, "plan_revision": plan_revision }),
                    &[],
                ),
                choice("まだ", None, json!({}), &[]),
            ],
        }
    }

    pub fn check_task(t: &Task, revision:&Value) -> Self {
        let id = id_args(&t.id);
        Self {
            kind: "check_task".into(),
            target_id: t.id.clone(),
            title: t.title.clone(),
            question: format!("未着手  {}  {}", short(&t.id), t.title),
            default: 0,
            options: vec![
                choice("今日中にやる",Some("work_check"),json!({"date":t.plan_date,"task_id":t.id,
                    "revision":revision,"op_id":ulid::Ulid::new().to_string()}), &["confirmed"]),
                choice("今から着手", Some("start_task"), id.clone(), &[]),
                choice("持ち越す", Some("carry_over"), id.clone(), &["reason"]),
                choice("取り下げる", Some("drop_task"), id.clone(), &["reason"]),
            ],
        }
    }
}

pub fn candidate_json(c: &Candidate) -> Value {
    let age = days_since(&c.created_at);
    json!({
        "id": c.id,
        "title": c.title,
        "source": c.source,
        "source_ref": c.source_ref,
        "created_at": c.created_at,
        "status": c.status,
        "age_days": age,
        "entry":crate::work::entry::parsed_candidate(c),
        "stale": age >= CANDIDATE_STALE_DAYS,
    })
}

fn open_in_order(store: &Store, date: &str) -> Result<Vec<Task>> {
    Ok(crate::order::day_tasks(store, date)?
        .into_iter()
        .filter(|t| t.state.is_open())
        .collect())
}

fn order_tie_json(store: &Store, date: &str) -> Result<Value> {
    let tasks = crate::order::day_tasks(store, date)?;
    let spans = crate::order::spans_from_events(&store.events_for_day(date)?);
    let Some((a, b)) = crate::order::first_open_tie(date, &tasks, &spans) else {
        return Ok(Value::Null);
    };
    Ok(json!({
        "first_id": a.id,
        "first_title": a.title,
        "second_id": b.id,
        "second_title": b.title,
        "tool": "prefer_order",
    }))
}

pub fn today_view(store: &Store, date: &str) -> Result<Value> {
    let day = store.get_day(date)?;
    let tasks = crate::order::day_tasks(store, date)?;
    let cands = store.open_candidates()?;
    let unclosed = store.unclosed_days_before(date)?;
    let events = store.events_for_day(date)?;
    let blocked = crate::commitment::blocked_task_ids(store)?;
    let capacity = crate::capacity::plan(store, date)?;
    let next = capacity.first(&tasks, &blocked);
    let waiting = tasks
        .iter()
        .filter(|t| t.state.is_open() && blocked.contains(&t.id))
        .count();
    let mut view=with_commitments(
        store,
        date,
        json!({
            "date": date,
            "day": day,
            "tasks": tasks,
            "next_task": next,
            "capacity": capacity,
            "waiting_count": waiting,
            "events": events,
            "open_candidate_count": cands.len(),
            "submission_checks": crate::work::submission_checks(store,date)?,
            "unclosed_days": unclosed,
        }),
    )?;
    view["resumes"]=crate::work::resume::list(store)?;
    view["brief"]=crate::work::brief::overview(store,date,&view,&capacity,&tasks,next)?;
    Ok(view)
}

pub fn plan_view(store: &Store, date: &str) -> Result<Value> {
    store.read_snapshot(|| plan_view_in_snapshot(store, date))
}

fn plan_view_in_snapshot(store: &Store, date: &str) -> Result<Value> {
    let unclosed = store.unclosed_days_before(date)?;
    let mut unclosed_out = Vec::new();
    let mut questions = Vec::new();
    let mut earlier_open = false;
    let links = crate::commitment::blockers(store)?;
    let jobs = crate::work::jobs::active(store)?;
    for d in &unclosed {
        let open = open_in_order(store, d)?;
        if !open.is_empty() {
            earlier_open = true;
        }
        unclosed_out.push(json!({ "date": d, "open": open }));
        for t in &open {
            questions.push(if jobs.contains_key(&t.id) { Question::job_pending(t) }
                else { Question::close_or_wait(t, links.get(&t.id)) });
        }
    }

    let mut cands = store.open_candidates()?;
    cands.sort_by_key(|c| std::cmp::Reverse(days_since(&c.created_at) >= CANDIDATE_STALE_DAYS));
    for c in &cands {
        questions.push(Question::candidate(c, date));
    }

    let backlog = store.backlog()?;
    let blocked = crate::commitment::blocked_task_ids(store)?;
    for t in &backlog {
        if blocked.contains(&t.id) {
            continue;
        }
        questions.push(Question::backlog(t, date));
    }

    let planned = crate::order::day_tasks(store, date)?;
    let n_open = store.open_tasks_for_day(date)?.len();
    let events = store.events_for_day(date)?;
    let mut view = with_commitments(
        store,
        date,
        json!({
            "date": date,
            "unclosed_days": unclosed_out,
            "candidates": cands.iter().map(candidate_json).collect::<Vec<_>>(),
            "backlog": backlog,
            "planned": planned,
            "capacity": crate::capacity::plan(store,date)?,
            "events": events,
            "questions": questions,
            "order_tie": order_tie_json(store, date)?,
        }),
    )?;
    let revision = store.plan_revision(date)?;
    view["plan_revision"] = json!(revision);
    if !earlier_open {
        view["questions"]
            .as_array_mut()
            .expect("questions array")
            .push(serde_json::to_value(Question::confirm_plan(
                date, n_open, &revision,
            ))?);
    }
    Ok(view)
}

pub fn check_view(store: &Store, date: &str) -> Result<Value> {
    let open = open_in_order(store, date)?;
    let doing: Vec<&Task> = open
        .iter()
        .filter(|t| t.state == State::InProgress)
        .collect();
    let untouched: Vec<&Task> = open.iter().filter(|t| t.state == State::Planned).collect();
    let checks=crate::work::brief::checks(store,date)?;
    let questions: Vec<Question> = untouched
        .iter()
        .filter(|task| checks[&task.id]["answered"]==false)
        .map(|t| Question::check_task(t,&checks[&t.id]["revision"]))
        .collect();
    with_commitments(
        store,
        date,
        json!({
            "date": date,
            "in_progress": doing,
            "capacity": crate::capacity::plan(store,date)?,
            "untouched": untouched,
            "questions": questions,
            "order_tie": order_tie_json(store, date)?,
        }),
    )
}

pub fn close_view(store: &Store, date: &str) -> Result<Value> {
    let status = store.day_close_status(date)?;
    close_status_view(store, date, &status)
}

pub fn close_status_view(
    store: &Store,
    date: &str,
    status: &crate::store::DayCloseStatus,
) -> Result<Value> {
    let links = crate::commitment::blockers(store)?;
    let jobs = crate::work::jobs::active(store)?;
    let mut questions = status
        .open
        .iter()
        .map(|task| serde_json::to_value(if jobs.contains_key(&task.id) { Question::job_pending(task) }
            else { Question::close_or_wait(task, links.get(&task.id)) }))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    questions.extend(status.commitment_questions.clone());
    commitment_metadata(
        store,
        &status.evaluated_at,
        json!({
            "date": date,
            "closed": status.closed,
            "already_closed": status.already_closed,
            "submission_checks": crate::work::submission_checks(store,date)?,
            "closed_at": status.closed_at,
            "pending_count": status.pending_count(),
            "evaluated_at": status.evaluated_at,
            "open": status.open,
            "questions": questions,
            "order_tie": order_tie_json(store, date)?,
        }),
    )
}

/// Promise questions use live revisions, never learned title-based graph decisions.
fn with_commitments(store: &Store, date: &str, mut view: Value) -> Result<Value> {
    let at = crate::commitment::day_cutoff(date)?;
    let pending = crate::commitment::due_questions(store, &at)?;
    if view.get("questions").is_none() {
        view["questions"] = json!([]);
    }
    view["questions"]
        .as_array_mut()
        .expect("questions array")
        .extend(pending);
    commitment_metadata(store, &at, view)
}

fn commitment_metadata(store: &Store, at: &str, mut view: Value) -> Result<Value> {
    let ledger = crate::commitment::dispatch(store, "commitment_list", &json!({"at":at}))?;
    view["commitments"] = ledger["commitments"].clone();
    view["source_sync"] = ledger["sync"].clone();
    view["blocked_task_ids"] = json!(crate::commitment::blocked_task_ids(store)?);
    Ok(view)
}

pub fn retro_view(store: &Store, date: &str) -> Result<Value> {
    let mut report = crate::weekly::report(store, date)?;
    let blocked = store.blocked_carry_tasks()?;
    let jobs = crate::work::jobs::active(store)?;
    let questions: Vec<_> = blocked.iter().map(|t| if jobs.contains_key(&t.id) {
        Question::job_pending(t)
    } else { Question::carry_blocked(t) }).collect();
    report["blocked"] = json!(blocked);
    report["questions"] = json!(questions);
    report["carry_limit"] = json!(MAX_CARRY);
    Ok(report)
}
