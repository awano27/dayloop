//! A local, read-only feasibility check. Preserve priority order while fitting
//! whole tasks into actual free intervals. No estimated time is silently split.
use crate::{
    commitment, config,
    model::{Event, Task},
    order,
    store::Store,
    util,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Slot {
    pub id: String,
    pub title: String,
    pub start: String,
    pub end: String,
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub date: String,
    pub start: String,
    pub end: String,
    pub free_min: i64,
    pub busy_min: i64,
    pub largest_gap_min: i64,
    pub estimated_min: i64,
    pub shortage_min: i64,
    pub waiting_count: usize,
    pub unestimated: Vec<String>,
    pub overflow: Vec<String>,
    pub slots: Vec<Slot>,
    pub invalid_events: usize,
}

fn minute(t: NaiveTime) -> i64 {
    i64::from(t.hour() * 60 + t.minute())
}
fn clock(m: i64) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}
fn ceil_min(t: NaiveTime) -> i64 {
    minute(t) + i64::from(t.second() != 0 || t.nanosecond() != 0)
}

fn boundary(day: NaiveDate, time: &str, end: bool) -> Option<i64> {
    let dt = if let Ok(instant) = DateTime::parse_from_rfc3339(time) {
        instant.with_timezone(&Local).naive_local()
    } else if let Ok(time) = NaiveTime::parse_from_str(time, "%H:%M") {
        day.and_time(time)
    } else {
        NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S").ok()?
    };
    Some(
        (dt.date() - day).num_days() * 1440
            + if end {
                ceil_min(dt.time())
            } else {
                minute(dt.time())
            },
    )
}

pub fn plan(store: &Store, date: &str) -> Result<Plan> {
    let tasks = order::day_tasks(store, date)?;
    let events = store.events_for_day(date)?;
    let blocked = commitment::blocked_task_ids(store)?;
    calculate(
        date,
        &tasks,
        &events,
        &blocked,
        Local::now().naive_local(),
        &config::load().schedule,
    )
}

pub fn calculate(
    date: &str,
    tasks: &[Task],
    events: &[Event],
    blocked: &[String],
    now: NaiveDateTime,
    schedule: &config::Schedule,
) -> Result<Plan> {
    let day = util::parse_date(date)?;
    let clock_min = |s: &str| {
        NaiveTime::parse_from_str(s, "%H:%M")
            .map(minute)
            .context("勤務時間は HH:MM で指定してください")
    };
    let begin = clock_min(&schedule.work_start)?;
    let end = clock_min(&schedule.close)?;
    ensure!(begin < end, "勤務開始は終業より前の時刻にしてください");
    let start = if day < now.date() {
        end
    } else if day == now.date() {
        ceil_min(now.time()).clamp(begin, end)
    } else {
        begin
    };
    let mut busy = Vec::new();
    let mut invalid = 0;
    for e in events {
        match (boundary(day, &e.start, false), boundary(day, &e.end, true)) {
            (Some(a), Some(b)) if a < b => {
                let (a, b) = (a.max(start), b.min(end));
                if a < b {
                    busy.push((a, b));
                }
            }
            _ => invalid += 1,
        }
    }
    busy.sort_unstable();
    let mut gaps = Vec::new();
    let mut cursor = start;
    for (a, b) in busy {
        if a > cursor {
            gaps.push((cursor, a));
        }
        cursor = cursor.max(b);
    }
    if cursor < end {
        gaps.push((cursor, end));
    }
    let free_min = gaps.iter().map(|(a, b)| b - a).sum::<i64>();
    let largest_gap_min = gaps.iter().map(|(a, b)| b - a).max().unwrap_or(0);
    let mut result = Plan {
        date: date.into(),
        start: clock(start),
        end: clock(end),
        free_min,
        busy_min: end - start - free_min,
        largest_gap_min,
        estimated_min: 0,
        shortage_min: 0,
        waiting_count: 0,
        unestimated: vec![],
        overflow: vec![],
        slots: vec![],
        invalid_events: invalid,
    };
    for task in tasks.iter().filter(|t| t.state.is_open()) {
        if blocked.contains(&task.id) {
            result.waiting_count += 1;
            continue;
        }
        let Some(m) = task.estimate_min.filter(|m| *m > 0) else {
            result.unestimated.push(task.id.clone());
            continue;
        };
        result.estimated_min = result.estimated_min.saturating_add(m);
        if let Some((a, _)) = gaps.iter_mut().find(|(a, b)| *b - *a >= m) {
            result.slots.push(Slot {
                id: task.id.clone(),
                title: task.title.clone(),
                start: clock(*a),
                end: clock(*a + m),
            });
            *a += m;
        } else {
            result.overflow.push(task.id.clone());
        }
    }
    result.shortage_min = (result.estimated_min - free_min).max(0);
    result.slots.sort_by(|a, b| a.start.cmp(&b.start));
    Ok(result)
}

impl Plan {
    pub fn first<'a>(&self, tasks: &'a [Task], blocked: &[String]) -> Option<&'a Task> {
        self.slots
            .first()
            .and_then(|s| tasks.iter().find(|t| t.id == s.id))
            .or_else(|| {
                tasks
                    .iter()
                    .find(|t| t.state.is_open() && !blocked.contains(&t.id))
            })
    }

    pub fn describe(&self, store: &Store, details: bool) -> Result<()> {
        println!(
            "{}〜{}  空き {}分 / 予定 {}分 / 作業見積 {}分 / 未見積 {}件 / 相手待ち {}件",
            self.start,
            self.end,
            self.free_min,
            self.busy_min,
            self.estimated_min,
            self.unestimated.len(),
            self.waiting_count
        );
        if self.invalid_events > 0 {
            println!(
                "  !! 時刻が不明な予定 {}件を除外しています",
                self.invalid_events
            );
        }
        if self.shortage_min > 0 {
            println!("  !! 見積分だけで {}分不足しています", self.shortage_min);
        }
        if !self.overflow.is_empty() {
            println!(
                "  連続した空き枠に収まらない仕事 {}件。分割または持ち越しを検討してください",
                self.overflow.len()
            );
        }
        if details {
            for s in &self.slots {
                println!(
                    "  {}〜{}  {}  {}",
                    s.start,
                    s.end,
                    util::short(&s.id),
                    s.title
                );
            }
            for (label, ids) in [("要調整", &self.overflow), ("未見積", &self.unestimated)] {
                for id in ids {
                    let t = store.get_task(id)?;
                    println!("  {label}  {}  {}", util::short(id), t.title);
                }
            }
            println!("提案のみ。時間は取り込んだ予定に基づき、着手中も見積全体を含めます。");
        }
        Ok(())
    }
}
