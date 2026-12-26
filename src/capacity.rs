//! A local, read-only feasibility check. Preserve priority order while fitting
//! whole tasks into actual free intervals. No estimated time is silently split.
use crate::work::schedule::Deadline;
use crate::{
    config,
    model::{Event, Task},
    store::Store,
    util,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Slot {
    pub id: String,
    pub title: String,
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Serialize)]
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
    pub unscheduled_due: Vec<String>,
    pub overflow: Vec<String>,
    pub slots: Vec<Slot>,
    pub invalid_events: usize,
    pub calendar_status: String,
    pub reservations: Vec<Slot>,
    pub deadlines: Vec<Deadline>,
    pub reserved_min: i64,
    pub unavailable: Vec<String>,
    pub booking_alerts: Vec<String>,
    pub uncertain: Vec<String>,
    pub booked_ids: Vec<String>,
    pub booking_holds: Vec<Slot>,
    pub dependency_notes: std::collections::BTreeMap<String,String>,
}

pub(crate) fn minute(t: NaiveTime) -> i64 {
    i64::from(t.hour() * 60 + t.minute())
}
pub(crate) fn clock(m: i64) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}
pub(crate) fn ceil_min(t: NaiveTime) -> i64 {
    minute(t) + i64::from(t.second() != 0 || t.nanosecond() != 0)
}

pub(crate) fn boundary(day: NaiveDate, time: &str, end: bool) -> Option<i64> {
    let dt = if let Ok(instant) = DateTime::parse_from_rfc3339(time) {
        instant.with_timezone(&Local).naive_local()
    } else if let Ok(time) = NaiveTime::parse_from_str(time, "%H:%M") {
        day.and_time(time)
    } else {
        NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M"))
            .ok()?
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
    crate::work::schedule::load(store, date, crate::demo::planning_now())?.plan()
}

pub(crate) type Gaps = Vec<(i64, i64)>;

pub(crate) fn window(
    date: &str,
    events: &[Event],
    now: NaiveDateTime,
    schedule: &config::Schedule,
    status: &str,
) -> Result<(Plan, Gaps)> {
    let day = util::parse_date(date)?;
    let clock_min = |s: &str| {
        NaiveTime::parse_from_str(s, "%H:%M")
            .map(minute)
            .context("勤務時間は HH:MM で指定してください")
    };
    let begin = clock_min(&schedule.work_start)?;
    let end = clock_min(&schedule.close)?;
    ensure!(begin < end, "勤務開始は終業より前の時刻にしてください");
    let start = if day < now.date() || status == "off" {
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
    let result = Plan {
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
        unscheduled_due: vec![],
        overflow: vec![],
        slots: vec![],
        invalid_events: invalid,
        calendar_status: status.into(),
        reservations: vec![],
        deadlines: vec![],
        reserved_min: 0,
        unavailable: vec![],
        booking_alerts: vec![],
        uncertain: vec![],
        booked_ids: vec![],
        booking_holds: vec![],
        dependency_notes: Default::default(),
    };
    Ok((result, gaps))
}

pub fn calculate(
    date: &str,
    tasks: &[Task],
    events: &[Event],
    blocked: &[String],
    now: NaiveDateTime,
    schedule: &config::Schedule,
) -> Result<Plan> {
    let (mut result, mut gaps) = window(date, events, now, schedule, "complete")?;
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
    result.shortage_min = (result.estimated_min - result.free_min).max(0);
    result.slots.sort_by(|a, b| a.start.cmp(&b.start));
    Ok(result)
}

impl Plan {
    pub fn first<'a>(&self, tasks: &'a [Task], blocked: &[String]) -> Option<&'a Task> {
        self.slots
            .iter()
            .take_while(|s| !self.unavailable.contains(&s.id)
                && self.reservations.first().is_none_or(|held| s.start < held.start))
            .find_map(|s| {
                tasks.iter().find(|t| {
                    t.id == s.id && !blocked.contains(&t.id) && !self.unavailable.contains(&t.id)
                })
            })
            .or_else(|| {
                if self.reserved_min > 0
                    || !self.booked_ids.is_empty()
                    || self.calendar_status == "off"
                {
                    return None;
                }
                tasks.iter().find(|t| {
                    t.state.is_open()
                        && !blocked.contains(&t.id)
                        && !self.unavailable.contains(&t.id)
                })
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
        if !matches!(
            self.calendar_status.as_str(),
            "complete" | "confirmed" | "off"
        ) {
            println!("  予定の確認が必要です。表示は取得済みの範囲での参考値です。");
        }
        for d in &self.deadlines {
            println!(
                "  {} に {}  提出見込み {}  最終受領 {}  {}",
                d.recipient,
                d.artifact,
                d.finish.as_deref().unwrap_or("未判定"),
                d.latest.as_deref().unwrap_or("未判定"),
                d.notes.join("、")
            );
        }
        for s in &self.reservations {
            println!("  {}〜{}  仮確保  {}", s.start, s.end, s.title);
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
