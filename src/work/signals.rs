//! Facts from the local event history. These are elapsed times, never
//! additions to measured working time or to the estimate allowance.
use super::*;
use chrono::{Local, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

struct Window {
    from: NaiveDate,
    to: NaiveDate,
    now: DateTime<Utc>,
}
impl Window {
    fn includes(&self, at: DateTime<Utc>) -> bool {
        at <= self.now && (self.from..=self.to).contains(&at.with_timezone(&Local).date_naive())
    }
}
fn instant(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw).ok().map(|d| d.to_utc())
}
fn display(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}
fn median(rows: &[Value], key: &str) -> Option<i64> {
    let mut values = rows
        .iter()
        .filter_map(|r| r[key].as_i64())
        .collect::<Vec<_>>();
    values.sort_unstable();
    let mid = values.len() / 2;
    let upper = *values.get(mid)?;
    Some((upper + values[(values.len() - 1) / 2]) / 2)
}

fn carries(store: &Store, w: &Window) -> Result<Vec<Value>> {
    let mut q = store.connection().prepare(
        "SELECT id,title,closed_at,plan_date,state_reason
         FROM tasks WHERE state='carried' ORDER BY id",
    )?;
    let mut result = Vec::new();
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let Some(at) = row
            .get::<_, Option<String>>(2)?
            .as_deref()
            .and_then(instant)
            .filter(|t| w.includes(*t))
        else {
            continue;
        };
        let plan = row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| "日程未定".into());
        let reason = row
            .get::<_, Option<String>>(4)?
            .unwrap_or_else(|| "理由の記録なし".into());
        result.push(json!({"id":row.get::<_,String>(0)?,"title":row.get::<_,String>(1)?,
            "at":at.to_rfc3339(),"evidence":format!("元の予定 {plan}、持ち越しを記録（{reason}）")}));
    }
    Ok(result)
}

// The weekly review uses the first *accepted* reply, including a partial
// answer. A later sync or a second item cannot make a second sample.
fn replies(store: &Store, w: &Window) -> Result<Vec<Value>> {
    let mut stmt = store.connection().prepare(
        "SELECT commitment_id,after_data,decided_at
         FROM commitment_decisions WHERE action='reply' ORDER BY rowid",
    )?;
    let mut rows = stmt.query([])?;
    let mut seen = BTreeSet::new();
    let mut result = vec![];
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let decision = instant(&row.get::<_, String>(2)?);
        if decision.is_some_and(|d| d > w.now) || !seen.insert(id.clone()) {
            continue;
        }
        let data: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let received = data["reply"]["received_at"].as_str().and_then(instant);
        let created = data["created_at"].as_str().and_then(instant);
        let Some(at) = received.or(decision).filter(|d| w.includes(*d)) else {
            continue;
        };
        let kind = if data["status"] == "waiting" {
            "初回返答（一部回答）"
        } else {
            "初回返答"
        };
        let (minutes, proof) = match (created, received, decision) {
            (Some(a), Some(b), Some(c)) if a <= b && b <= c => (
                Some((b - a).num_minutes()),
                format!("登録 {} → {kind} {}", display(a), display(b)),
            ),
            (Some(_), Some(_), Some(_)) => (
                None,
                format!("{kind}の登録・受領・確認の順序が逆転しているため欠測"),
            ),
            (_, None, _) => (
                None,
                format!("{kind}の受領時刻がなく欠測。表示日時は判断日時"),
            ),
            _ => (None, format!("{kind}の登録または確認日時が不明なため欠測")),
        };
        let title = format!(
            "{} / {}",
            data["counterparty"].as_str().unwrap_or("相手不明"),
            data["request"].as_str().unwrap_or("依頼名不明")
        );
        result.push(
            json!({"id":id,"title":title,"at":at.to_rfc3339(),"evidence":proof,"minutes":minutes}),
        );
    }
    Ok(result)
}

struct Pause {
    owner: String,
    title: String,
    at: DateTime<Utc>,
    paused: Option<DateTime<Utc>>,
    resumed: Option<DateTime<Utc>>,
    successor: Option<String>,
    ambiguous: bool,
}

// Resume is available when the interruption leaves the active queue, even
// if a new task is scheduled later. A carry is not a completion. Measure
// the return from the recorded decision that allowed it, not the next day.
fn interruption_end(store: &Store, id: &str) -> Result<Option<(DateTime<Utc>, String)>> {
    let row: Option<(String, Option<String>, Option<String>)> = store
        .connection()
        .query_row(
            "SELECT state,closed_at,state_reason FROM tasks WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((state, Some(ts), why)) = row else {
        return Ok(None);
    };
    let label = match state.as_str() {
        "done" => "割り込みを完了",
        "carried" => "割り込みを持ち越し",
        "waiting" => "割り込みを相手待ちに変更",
        "not_done" => "割り込みを未完了で終了",
        "dropped" if why.as_deref().is_some_and(|s| s.starts_with("分割:")) => "割り込みを分割",
        "dropped" => "割り込みを取り下げ",
        _ => return Ok(None),
    };
    Ok(instant(&ts).map(|at| (at, label.to_owned())))
}
// The same interrupted task may be paused many times. Each accepted
// interruption has a fresh task ID. Follow a change of owner only if both
// sides of the transfer were recorded, without copying private resume notes.
fn interruptions(store: &Store, w: &Window) -> Result<Vec<Value>> {
    let mut index = BTreeMap::<String, Pause>::new();
    let mut stmt = store.connection().prepare(
        "SELECT id,action,after_data,decided_at FROM work_changes WHERE kind='resume'
         AND action IN ('pause','resume','forward','inherit') ORDER BY seq",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let owner: String = row.get(0)?;
        let action: String = row.get(1)?;
        let data: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let Some(id) = data["interruption_id"].as_str() else {
            continue;
        };
        let decision = instant(&row.get::<_, String>(3)?);
        if decision.is_some_and(|t| t > w.now) {
            continue;
        }
        if action == "pause" {
            let paused = data["paused_at"].as_str().and_then(instant);
            let Some(at) = paused.or(decision).filter(|t| w.includes(*t)) else {
                continue;
            };
            let title = format!(
                "{} → {}",
                data["task_title"].as_str().unwrap_or("元の仕事"),
                data["interruption_title"].as_str().unwrap_or("割り込み")
            );
            index
                .entry(id.into())
                .and_modify(|p| p.ambiguous = true)
                .or_insert(Pause {
                    owner,
                    title,
                    at,
                    paused,
                    resumed: None,
                    successor: None,
                    ambiguous: false,
                });
            continue;
        }
        let Some(p) = index.get_mut(id) else { continue };
        match action.as_str() {
            "forward" if owner == p.owner && p.successor.is_none() && p.resumed.is_none() => {
                p.successor = data["successor"].as_str().map(String::from);
                p.ambiguous |= p.successor.is_none();
            }
            "inherit" if data["from"] == p.owner && p.successor.as_ref() == Some(&owner) => {
                p.owner = owner;
                p.successor = None;
            }
            "resume" if p.owner == owner && p.resumed.is_none() && p.successor.is_none() => {
                p.resumed = data["resumed_at"]
                    .as_str()
                    .and_then(instant)
                    .filter(|at| w.includes(*at));
                p.ambiguous |= p.resumed.is_none();
            }
            _ => p.ambiguous = true,
        }
    }
    let mut result = vec![];
    for (id, p) in index {
        let closed = interruption_end(store, &id)?;
        let (minutes, proof) = match (p.paused, closed, p.resumed) {
            _ if p.ambiguous || p.successor.is_some() => (
                None,
                "再開記録または引き継ぎ先を確認できないため欠測".into(),
            ),
            (None, _, _) => (None, "中断日時がなく欠測。表示日時は判断日時".into()),
            (_, None, _) => (None, "割り込みの終了日時が未確定のため欠測".into()),
            (_, _, None) => (None, "期間内の再開記録がなく欠測".into()),
            // The legacy closed_at is recorded at second resolution.
            (Some(a), Some((b, endpoint)), Some(c))
                if a.timestamp() <= b.timestamp() && a <= c && b <= c =>
            {
                (
                    Some((c - b).num_minutes()),
                    format!(
                        "{endpoint} {} → 元の仕事を再開 {}（経過時間）",
                        display(b),
                        display(c)
                    ),
                )
            }
            _ => (None, "中断・終了・再開の日時が逆転しているため欠測".into()),
        };
        result.push(json!({"id":id,"title":p.title,"at":p.at.to_rfc3339(),"evidence":proof,"resume_min":minutes}));
    }
    Ok(result)
}

pub(super) fn analyze(
    store: &Store,
    from: NaiveDate,
    to: NaiveDate,
    at: DateTime<Utc>,
) -> Result<Value> {
    let w = Window { from, to, now: at };
    let interruptions = interruptions(store, &w)?;
    let carries = carries(store, &w)?;
    let replies = replies(store, &w)?;
    Ok(
        json!({"interruptions":interruptions,"carries":carries,"replies":replies,
        "median_reply_min":median(&replies,"minutes"),"median_resume_min":median(&interruptions,"resume_min")}),
    )
}
