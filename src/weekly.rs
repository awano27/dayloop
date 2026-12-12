//! Monday-to-Sunday comparisons. Use task plan dates, immutable commitment
//! snapshots, and the dates on which automatic decisions were applied.
use crate::{
    learning,
    model::{State, Task},
    store::Store,
    util,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Default, Debug, Serialize)]
struct Waiting {
    due_checks: usize,
    outstanding_checks: usize,
    first_replies: usize,
    average_reply_min: Option<i64>,
    #[serde(skip)]
    seconds: i64,
}

#[derive(Deserialize)]
struct Snapshot {
    id: String,
    status: String,
    created_at: String,
    next_check: Option<String>,
    reply: Option<Reply>,
}
#[derive(Deserialize)]
struct Reply {
    received_at: String,
}

fn instant(s: &str) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(s)?.with_timezone(&Utc))
}
fn local_day(d: DateTime<Utc>) -> NaiveDate {
    d.with_timezone(&Local).date_naive()
}

// Count one scheduled check once, even if an intervening edit leaves the
// schedule unchanged. A check replaced before it became due never fired.
fn waiting(store: &Store, from: NaiveDate, to: NaiveDate, now: DateTime<Utc>) -> Result<Waiting> {
    let mut stats = Waiting::default();
    if from > local_day(now) {
        return Ok(stats);
    }
    let mut pending = HashMap::<String, (DateTime<Utc>, DateTime<Utc>)>::new();
    let mut first = HashSet::new();
    let mut checks = HashSet::new();
    let mut query = store
        .connection()
        .prepare("SELECT action,after_data,decided_at FROM commitment_decisions ORDER BY rowid")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let at = instant(&row.get::<_, String>(2)?)?;
        if at > now {
            continue;
        }
        let s: Snapshot = serde_json::from_str(&row.get::<_, String>(1)?)?;
        if row.get::<_, String>(0)? == "reply" && first.insert(s.id.clone()) {
            if let Some(reply) = s.reply {
                let received = instant(&reply.received_at)?;
                let elapsed = received.signed_duration_since(instant(&s.created_at)?);
                if elapsed >= Duration::zero()
                    && received <= now
                    && (from..=to).contains(&local_day(received))
                {
                    stats.first_replies += 1;
                    stats.seconds += elapsed.num_seconds();
                }
            }
        }
        // A reply accepted on Monday may have arrived on Sunday. Attribute
        // the received message to Sunday but reconstruct schedules as of Sunday.
        if local_day(at) > to {
            continue;
        }
        let next = if matches!(s.status.as_str(), "waiting" | "replied") {
            s.next_check.as_deref().map(instant).transpose()?
        } else {
            None
        };
        if let Some(&(due, visible)) = pending.get(&s.id) {
            if next == Some(due) {
                continue;
            }
            if visible <= at && local_day(visible) >= from {
                checks.insert((s.id.clone(), due));
            }
            pending.remove(&s.id);
        }
        if let Some(due) = next {
            pending.insert(s.id, (due, due.max(at)));
        }
    }
    for (id, (due, visible)) in pending {
        if visible <= now && local_day(visible) <= to {
            stats.outstanding_checks += 1;
            if local_day(visible) >= from {
                checks.insert((id, due));
            }
        }
    }
    stats.due_checks = checks.len();
    if stats.first_replies > 0 {
        stats.average_reply_min = Some(stats.seconds / (60 * stats.first_replies as i64));
    }
    Ok(stats)
}

fn totals(
    store: &Store,
    tasks: &[Task],
    from: &str,
    to: &str,
    now: DateTime<Utc>,
) -> Result<Value> {
    let count = |s: State| tasks.iter().filter(|t| t.state == s).count();
    let done = count(State::Done);
    let not_done = count(State::NotDone);
    let carried = count(State::Carried);
    let dropped = count(State::Dropped);
    let decided = done + not_done + carried + dropped;
    let end = util::parse_date(to)?;
    let cutoff = local_day(now).min(end);
    let overdue = tasks
        .iter()
        .filter(|t| {
            let Some(due) = t.due.as_deref().and_then(|d| util::parse_date(d).ok()) else {
                return false;
            };
            let at = t
                .closed_at
                .as_deref()
                .and_then(|s| instant(s).ok())
                .map(local_day)
                .unwrap_or(cutoff);
            due < at.min(cutoff)
                && t.plan_date
                    .as_deref()
                    .and_then(|s| util::parse_date(s).ok())
                    .is_some_and(|d| d <= cutoff)
        })
        .count();
    let waits = waiting(store, util::parse_date(from)?, end, now)?;
    let metrics = learning::metrics(store, from, to)?;
    let large = tasks
        .iter()
        .filter(|t| t.state == State::Carried && t.estimate_min.is_some_and(|n| n >= 90))
        .count();
    Ok(json!({
        "planned":tasks.len(),"open":tasks.iter().filter(|t|t.state.is_open()).count(),
        "done":done,"not_done":not_done,"carried":carried,"dropped":dropped,"waiting":count(State::Waiting),
        "plan_completion_pct":(!tasks.is_empty()).then(||done*100/tasks.len()),
        "decided":decided,"done_rate_pct":(decided>0).then(||done*100/decided),
        "overdue":overdue, "large_carries":large,
        "missing_estimates":tasks.iter().filter(|t|t.estimate_min.is_none_or(|n|n<=0)).count(),
        "commitments":waits,"learning":metrics
    }))
}

fn actions(t: &Value, prior: &Value, repeats: &[Value]) -> Vec<String> {
    let mut ideas = vec![];
    let n = |v: &Value| v.as_u64().unwrap_or_default();
    let pending = n(&t["commitments"]["outstanding_checks"]);
    if pending > 0 {
        ideas.push(format!("確認時刻を過ぎた約束が{pending}件あります。「相手待ち」で返答を確認し、未回答なら次の確認日を決めましょう。"));
    }
    let overdue = n(&t["overdue"]);
    if overdue > 0 {
        ideas.push(format!("期限超過の記録が{overdue}件あります。次の計画では期限の近い仕事から先に時間を確保しましょう。"));
    }
    if let Some(task) = repeats
        .iter()
        .find(|v| v["state"] != "done" && v["state"] != "dropped" && v["state"] != "waiting")
    {
        ideas.push(format!(
            "「{}」は{}回持ち越しています。最初の30分で終わる作業に分けましょう。",
            task["title"].as_str().unwrap_or(""),
            task["carried_count"]
        ));
    } else if n(&t["large_carries"]) > 0 {
        ideas.push(format!(
            "90分以上の仕事を{}件持ち越しています。着手前に空き時間に収まる単位に分けましょう。",
            t["large_carries"]
        ));
    } else if n(&t["carried"]) > n(&prior["carried"]) && n(&prior["planned"]) > 0 {
        ideas.push(format!("持ち越しが前週の{}件から{}件に増えました。朝の計画で空き時間に入らない仕事を翌日以降へ移しましょう。",prior["carried"],t["carried"]));
    }
    let m = &t["learning"];
    if n(&m["incorrect"]) > 0 {
        ideas.push(format!("誤りと評価した自動判断が{}件あります。「学習履歴」で該当ルールを「毎回確認」に戻すか、次回の判断を修正しましょう。",m["incorrect"]));
    }
    if n(&t["missing_estimates"]) > 0 && ideas.len() < 3 {
        ideas.push(format!(
            "見積もりのない仕事が{}件あります。次の計画では登録時に所要時間を付けましょう。",
            t["missing_estimates"]
        ));
    }
    if ideas.is_empty() && n(&m["jev"]) + n(&m["reuse"]) > n(&m["reviewed"]) {
        ideas.push("未評価の自動判断があります。「学習履歴」で結果を確認しましょう。".into());
    }
    if ideas.is_empty() && n(&t["planned"]) > 0 {
        ideas.push("今週うまく進んだ仕事を一つ選び、再現したい進め方をメモに残しましょう。".into());
    }
    ideas
}

/// Count carry decisions made on the selected week's planned rows, including
/// Friday-to-Monday. A split starts its own branches. Do not merge equal titles.
fn repeated_carries(tasks: &[Task]) -> Result<Vec<Value>> {
    let by_id: HashMap<_, _> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let parent = |child: &Task| {
        child
            .carried_from
            .as_deref()
            .and_then(|id| by_id.get(id).copied())
            .filter(|t| matches!(t.state, State::Carried | State::Waiting))
    };
    let parents: HashSet<_> = tasks
        .iter()
        .filter_map(parent)
        .map(|t| t.id.as_str())
        .collect();
    let mut repeated = Vec::new();
    for last in tasks.iter().filter(|t| !parents.contains(t.id.as_str())) {
        let mut task = last;
        let mut count = usize::from(task.state == State::Carried);
        let mut depth = 0;
        while let Some(prior) = parent(task) {
            depth += 1;
            ensure!(depth < tasks.len(), "持ち越し履歴を確認してください");
            count += usize::from(prior.state == State::Carried);
            task = prior;
        }
        if count >= 2 {
            repeated.push((std::cmp::Reverse(count), last));
        }
    }
    repeated.sort_by_key(|(count, t)| (*count, &t.id));
    Ok(repeated
        .into_iter()
        .take(5)
        .map(|(count, t)| {
            json!({
                "title":t.title,"carried_count":count.0,"state":t.state,"id":t.id
            })
        })
        .collect())
}

pub fn report(store: &Store, date: &str) -> Result<Value> {
    store.read_snapshot(|| report_at(store, date, Utc::now()))
}

fn report_at(store: &Store, date: &str, now: DateTime<Utc>) -> Result<Value> {
    let (from, to) = util::week_range(date)?;
    let previous_end = (util::parse_date(&from)? - Duration::days(1)).to_string();
    let (prior_from, prior_to) = util::week_range(&previous_end)?;
    let tasks = store.tasks_in_range(&from, &to)?;
    let current = totals(store, &tasks, &from, &to, now)?;
    let prior = totals(
        store,
        &store.tasks_in_range(&prior_from, &prior_to)?,
        &prior_from,
        &prior_to,
        now,
    )?;
    let mut by_day = Vec::new();
    for i in 0..7 {
        let ds = (util::parse_date(&from)? + Duration::days(i)).to_string();
        let day: Vec<&Task> = tasks
            .iter()
            .filter(|t| t.plan_date.as_deref() == Some(&ds))
            .collect();
        if !day.is_empty() {
            let count = |s: State| day.iter().filter(|t| t.state == s).count();
            by_day.push(json!({"date":ds,"count":day.len(),"done":count(State::Done),
                "not_done":count(State::NotDone),"carried":count(State::Carried),"waiting":count(State::Waiting),
                "dropped":count(State::Dropped)}));
        }
    }
    let repeated = repeated_carries(&tasks)?;
    let note = store.get_day(&to)?.and_then(|d| d.retro_note);
    Ok(
        json!({"from":from,"to":to,"totals":current,"by_day":by_day,"repeat_offenders":repeated,
        "previous":{"from":prior_from,"to":prior_to,"totals":prior},"actions":actions(&current,&prior,&repeated),
        "note":note,"as_of":now.to_rfc3339()}),
    )
}

pub fn save_note(store: &Store, args: &Value) -> Result<Value> {
    ensure!(args["confirmed"] == true, "メモの保存を確認してください");
    let date = args["date"].as_str().context("振り返る日付が必要です")?;
    let (_, end) = util::week_range(date)?;
    let note = args["note"]
        .as_str()
        .context("メモを入力してください")?
        .trim();
    ensure!(!note.is_empty(), "メモを入力してください");
    store.write_atomic(|| {
        let old = store.get_day(&end)?.and_then(|d| d.retro_note);
        ensure!(
            json!(old) == args["previous_note"],
            "メモが変更されました。再表示してください"
        );
        store.set_retro(&end, note)?;
        Ok(json!({"to":end,"note":note}))
    })
}
