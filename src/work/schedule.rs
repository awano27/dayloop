//! Local wall-clock minutes relative to the date being inspected. Intervals
//! are half open. A reservation consumes the same free list as executable work.
use super::*;
use crate::{
    capacity::{self, boundary, clock, Gaps, Plan, Slot},
    commitment, config,
    model::Event,
    order, util,
};
use chrono::{NaiveDate, NaiveDateTime};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct Deadline {
    pub id: String,
    pub recipient: String,
    pub artifact: String,
    pub deadline: String,
    pub buffer_min: i64,
    pub latest: Option<String>,
    pub finish: Option<String>,
    pub late_min: Option<i64>,
    pub waiting_for: Vec<String>,
    pub notes: Vec<String>,
    pub status: String,
    pub task_ids: Vec<String>,
    pub commitment_ids: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Job {
    pub task: Task,
    pub links: Vec<Value>,
    pub release: Option<i64>,
    pub continuous: bool,
    pub cutoff: Option<i64>,
    pub requested: Option<i64>,
    pub tentative: bool,
    pub ai_wait: bool,
    pub predecessors: Vec<String>,
    pub dependency_error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Agenda {
    pub date: NaiveDate,
    pub template: Plan,
    pub free: Gaps,
    pub jobs: Vec<Job>,
    pub deliveries: Vec<Value>,
}

/// Split free intervals on both sides of a booking. Never round a meeting end
/// down, even when the provider includes a fractional second.
pub(crate) fn subtract(free: &mut Gaps, (a, b): (i64, i64)) {
    if a >= b {
        return;
    }
    *free = free
        .iter()
        .flat_map(|&(l, r)| [(l, r.min(a)), (l.max(b), r)])
        .filter(|(l, r)| l < r)
        .collect();
}

/// Return all parts or none; a partial fit never consumes a minute.
pub(crate) fn fit(
    free: &Gaps,
    after: i64,
    before: i64,
    minutes: i64,
    whole: bool,
    reverse: bool,
) -> Option<Gaps> {
    if minutes <= 0 {
        return None;
    }
    let mut remaining = minutes;
    let mut slots = vec![];
    for i in 0..free.len() {
        let (a, b) = free[if reverse { free.len() - 1 - i } else { i }];
        let (a, b) = (a.max(after), b.min(before));
        if a >= b || (whole && b - a < minutes) {
            continue;
        }
        let use_min = (b - a).min(remaining);
        slots.push(if reverse {
            (b - use_min, b)
        } else {
            (a, a + use_min)
        });
        remaining -= use_min;
        if remaining == 0 {
            if reverse {
                slots.reverse();
            }
            return Some(slots);
        }
    }
    None
}

pub(crate) fn day_window(store: &Store, date: &str, at: NaiveDateTime) -> Result<(Plan, Gaps)> {
    let cal = calendar::view(store, date)?;
    let mut schedule = config::load().schedule;
    schedule.work_start = text(&cal, "start")?.to_string();
    schedule.close = text(&cal, "end")?.to_string();
    let mut events = store.events_for_day(date)?;
    for entry in cal["busy"].as_array().into_iter().flatten() {
        events.push(Event {
            entry_id: String::new(),
            date: date.to_string(),
            start: text(entry, "start")?.into(),
            end: text(entry, "end")?.into(),
            subject: text(entry, "subject")?.into(),
            location: None,
            organizer: None,
            is_organizer: false,
            source: "manual".into(),
            synced_at: String::new(),
        });
    }
    capacity::window(date, &events, at, &schedule, text(&cal, "status")?)
}

pub(crate) fn contains(d: &Value, task: &str) -> bool {
    d["lineage_ids"]
        .as_array()
        .is_some_and(|ids| ids.iter().any(|id| id == task))
}
pub(crate) fn cutoff(date: NaiveDate, d: &Value) -> Result<i64> {
    let due = boundary(date, text(d, "deadline")?, false).context("提出期限を確認してください")?;
    Ok(due - d["buffer_min"].as_i64().unwrap_or(0))
}

pub(crate) fn load(store: &Store, date: &str, at: NaiveDateTime) -> Result<Agenda> {
    moving(store, date, at, None, None)
}

/// Preview a moved job without writing a temporary task. Omit the original
/// from implicit due work too, or an overdue job consumes capacity twice.
pub(super) fn moving(
    store: &Store, date: &str, at: NaiveDateTime, omit: Option<&str>, incoming: Option<Task>,
) -> Result<Agenda> {
    let day = util::parse_date(date)?;
    let (mut template, mut free) = day_window(store, date, at)?;
    let blockers = commitment::blockers(store)?;
    let delegated = jobs::active(store)?;
    let graph = dependency::load(store)?;
    let deliveries: Vec<_> = delivery::expanded(store)?
        .into_iter()
        .filter(|d| d["status"] == "open")
        .collect();
    let mut tasks = order::day_tasks(store, date)?;
    tasks.retain(|t| Some(t.id.as_str()) != omit);
    tasks.extend(incoming);
    let requests = entry::requests(store)?;
    // Unscheduled follow-up work due today must remain visible after an
    // overnight wait. It is tentative and never moves into the day by itself.
    for t in store
        .active_tasks()?
        .into_iter()
        .filter(|t| t.plan_date.as_deref() != Some(date) && Some(t.id.as_str()) != omit)
    {
        let wanted = requests[&t.id].as_str().filter(|at| at.get(..10).is_some_and(|d| d<=date));
        if t.due.as_deref().is_some_and(|due| due <= date) || wanted.is_some() {
            template.unscheduled_due.push(t.id.clone());
            template.uncertain.push(format!(
                "「{}」は{}です。作業日が今日の予定に入っていません。",
                t.title,
                wanted.map_or_else(|| format!("期限が{}",t.due.as_deref().unwrap_or(date)), |at| format!("回答希望が{}",at.replace('T', " ")))
            ));
            tasks.push(t);
        } else if deliveries
            .iter()
            .any(|d| contains(d, &t.id) && cutoff(day, d).is_ok_and(|c| c < 1440))
        {
            tasks.push(t);
        }
    }
    let mut jobs = vec![];
    let pauses: Vec<_> = records(store, "resume")?
        .into_iter()
        .filter(|r| r["status"] == "paused")
        .collect();
    let bookings: Vec<_> = records(store, "booking")?
        .into_iter()
        .filter(|b| b["date"] == date)
        .collect();
    let cursor = boundary(day, &template.start, false).context("勤務枠を確認してください")?;
    let mut interruptions = BTreeMap::new();
    for task in tasks.into_iter().filter(|t| !t.state.is_terminal()) {
        let ai_job = delegated.get(&task.id);
        if ai_job.is_some() {
            template.unavailable.push(task.id.clone());
        }
        let linked: Vec<_> = deliveries
            .iter()
            .filter(|d| contains(d, &task.id))
            .collect();
        let links = blockers.get(&task.id).cloned().unwrap_or_default();
        let predecessors = graph
            .predecessors
            .get(&task.id)
            .cloned()
            .unwrap_or_default();
        let dependency_error = graph.errors.get(&task.id).cloned();
        let gated = !predecessors.is_empty() || dependency_error.is_some();
        if gated {
            let msg = dependency_error
                .clone()
                .unwrap_or_else(|| format!("先行作業が{}件残っています", predecessors.len()));
            template.dependency_notes.insert(task.id.clone(), msg);
            template.unavailable.push(task.id.clone());
        }
        if let Some(booking) = bookings
            .iter()
            .find(|b| b["id"] == task.id && task.plan_date.as_deref() == Some(date))
        {
            let a = boundary(day, text(booking, "start")?, false).context("開始時刻が不正です")?;
            template.booked_ids.push(task.id.clone());
            let b = boundary(day, text(booking, "end")?, true).context("終了時刻が不正です")?;
            if cursor < a {
                template.unavailable.push(task.id.clone());
            }
            let l = cursor.max(a);
            // An unchanged booking is already using its own minutes. Don't
            // try to fit the full initial estimate again at each refresh.
            let running = if task.state == crate::model::State::InProgress
                && task.estimate_min == Some(b - a)
                && day == at.date()
                && (a..b).contains(&capacity::minute(at.time()))
                && l <= b
            {
                let start: Option<String> = store.connection().query_row(
                    "SELECT started_at FROM work_intervals WHERE task_id=?1 AND ended_at IS NULL
                     AND start_kind='start' AND estimate_min=?2 AND NOT EXISTS
                     (SELECT 1 FROM work_intervals WHERE task_id=?1 AND ended_at IS NOT NULL)",
                    params![task.id, b - a], |r| r.get(0),
                ).optional()?;
                let on_time = start
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|t| t.with_timezone(&chrono::Local).naive_local())
                    .is_some_and(|t| t.date() == day && t <= at && capacity::minute(t.time()) <= a);
                if on_time {
                    // A meeting or shift change in the elapsed part of the
                    // slot invalidates the projection just like a future one.
                    let (full, gaps) =
                        day_window(store, date, day.and_time(chrono::NaiveTime::MIN))?;
                    full.invalid_events == 0 && gaps.iter().any(|&(s, e)| s <= a && b <= e)
                } else {
                    false
                }
            } else {
                false
            };
            if links.is_empty()
                && !gated
                && (running || task.estimate_min.is_some_and(|m| m > 0 && m <= b - l))
                && (l == b || free.iter().any(|&(s, e)| s <= l && b <= e))
            {
                subtract(&mut free, (l, b));
                let needed = if running {
                    b - l
                } else {
                    task.estimate_min.context("残り時間を確認してください")?
                };
                template.estimated_min += needed;
                template.slots.push(Slot {
                    id: task.id.clone(),
                    title: task.title.clone(),
                    // While the last fractional minute is in progress it is
                    // already excluded from free_min by the rounded cursor.
                    start: clock(l.min(b - 1)),
                    end: clock(l + needed),
                });
                if l + needed < b {
                    template.reserved_min += b - l - needed;
                    template.booking_holds.push(Slot {
                        id: task.id.clone(),
                        title: task.title.clone(),
                        start: clock(l + needed),
                        end: clock(b),
                    });
                }
                if l > a && task.state != crate::model::State::InProgress {
                    template.booking_alerts.push(format!(
                        "「{}」の開始時刻を過ぎました。残り時間を確認",
                        task.title
                    ));
                }
            } else {
                // Changing an estimate or receiving a new blocker does not
                // implicitly release a time already promised to someone.
                for &(s, e) in &free {
                    let (x, y) = (l.max(s), b.min(e));
                    if x < y {
                        template.reserved_min += y - x;
                        template.booking_holds.push(Slot {
                            id: task.id.clone(),
                            title: task.title.clone(),
                            start: clock(x),
                            end: clock(y),
                        });
                    }
                }
                subtract(&mut free, (l, b));
                if !template.unavailable.contains(&task.id) {
                    template.unavailable.push(task.id.clone());
                }
                template.booking_alerts.push(format!(
                    "「{}」の約束枠 {}〜{} と残り時間を再確認",
                    task.title,
                    clock(a),
                    clock(b)
                ));
            }
        }
        let mut release = links.iter().try_fold(0, |last, c| {
            let m = boundary(day, c["reply_due"].as_str()?, true)?;
            // A missed reply is still missing. Do not assume that it will
            // arrive at the next refresh just because the promised time passed.
            if boundary(at.date(), c["reply_due"].as_str()?, true)? < capacity::ceil_min(at.time())
            {
                return None;
            }
            Some(last.max(m))
        });
        let continuous = graph
            .continuous
            .get(&task.id)
            .copied()
            .unwrap_or(linked.is_empty())
            || linked.iter().any(|d| d["continuous"] != false);
        let requested = requests[&task.id].as_str().and_then(|at| boundary(day,at,false));
        let limit = linked
            .iter()
            .map(|d| cutoff(day, d))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .chain(requested)
            .chain(
                task.due
                    .as_deref()
                    .filter(|d| {
                        *d <= date
                            && (!links.is_empty()
                                || ai_job.is_some()
                                || task.plan_date.as_deref() != Some(date))
                    })
                    .map(|d| if d == date { 1440 } else { 0 }),
            )
            .min();
        let mut tentative = task.plan_date.as_deref() != Some(date) || !links.is_empty() || gated;
        if let Some(job) = ai_job {
            // Keep a fallback window. A pending hand-off does not establish
            // a finish time or free all of the original estimate.
            tentative = true;
            if !matches!(job.state.as_str(), "received" | "review") {
                release = None;
            }
        }
        if let Some(r) = pauses.iter().find(|r| r["id"] == task.id) {
            let interruption = exact_task(store, text(r, "interruption_id")?)?;
            if !interruption.state.is_terminal() {
                tentative = true;
                template.unavailable.push(task.id.clone());
                interruptions.insert(task.id.clone(), interruption.id.clone());
                let end = bookings
                    .iter()
                    .find(|b| b["id"] == interruption.id)
                    .and_then(|b| boundary(day, b["end"].as_str()?, true))
                    // A rounded cursor can equal the booking end while its
                    // final minute is still running. The pass below rejects
                    // any expired booking without a valid slot.
                    .filter(|m| *m >= cursor);
                release = release.zip(end).map(|(a, b)| a.max(b));
            }
        }
        jobs.push(Job {
            ai_wait: ai_job.is_some_and(|j| !matches!(j.state.as_str(), "received" | "review")),
            task,
            links,
            release,
            continuous,
            cutoff: limit,
            requested,
            tentative,
            predecessors,
            dependency_error,
        });
    }
    // A booking is only a release time if it survived the availability,
    // dependency and remaining-estimate checks. Task order is arbitrary.
    for job in &mut jobs {
        if interruptions
            .get(&job.task.id)
            .is_some_and(|interrupt| !template.slots.iter().any(|s| &s.id == interrupt))
        {
            job.release = None;
        }
    }
    let mut agenda = Agenda {
        date: day,
        template,
        free,
        jobs,
        deliveries,
    };
    if !agenda.template.booked_ids.is_empty() {
        agenda.rerank(store)?;
    }
    agenda.prioritize();
    Ok(agenda)
}

impl Agenda {
    // A changed remaining estimate affects the regular daily sort. The
    // incoming fixed appointment must never change which flexible pair ties.
    pub(crate) fn rerank(&mut self, store: &Store) -> Result<()> {
        let date = &self.template.date;
        let spans = order::spans_from_events(&store.events_for_day(date)?);
        let tasks = self
            .jobs
            .iter()
            .filter(|j| {
                j.task.plan_date.as_ref() == Some(date)
                    && !self.template.booked_ids.contains(&j.task.id)
            })
            .map(|j| j.task.clone())
            .collect();
        let mut sorted = order::sort_day(date, tasks, &spans);
        order::apply_saved_first_tie(store, date, &spans, &mut sorted)?;
        let positions: BTreeMap<_, _> = sorted
            .into_iter()
            .enumerate()
            .map(|(i, t)| (t.id, i))
            .collect();
        self.jobs
            .sort_by_key(|j| positions.get(&j.task.id).copied().unwrap_or(usize::MAX));
        Ok(())
    }
    // Protect the least flexible work first. A short job with an earlier
    // deadline can still fit after a meeting that breaks a longer job.
    pub(crate) fn prioritize(&mut self) {
        let free = &self.free;
        let priority = |j: &Job, cap: i64| {
            let end = j.cutoff.filter(|m| *m < 1440).unwrap_or(i64::MAX).min(cap);
            let latest = if end < i64::MAX {
                j.task
                    .estimate_min
                    .and_then(|n| fit(free, 0, end, n, j.continuous, true))
                    .map(|slots| slots[0].0)
                    .unwrap_or(end)
            } else {
                end
            };
            (latest, end, !j.continuous)
        };
        if self.jobs.iter().all(|j| j.predecessors.is_empty()) {
            self.jobs.sort_by_cached_key(|j| priority(j, i64::MAX));
            return;
        }
        // Propagate a successor's last start back to its prerequisites before
        // picking the earliest ready task. No recursion, even with cycles.
        let ids: BTreeMap<_, _> = self
            .jobs
            .iter()
            .enumerate()
            .map(|(i, j)| (j.task.id.as_str(), i))
            .collect();
        let n = self.jobs.len();
        let mut predecessors = vec![vec![]; n];
        let mut successors = vec![vec![]; n];
        for (i, j) in self.jobs.iter().enumerate() {
            for p in j
                .predecessors
                .iter()
                .filter_map(|id| ids.get(id.as_str()).copied())
            {
                predecessors[i].push(p);
                successors[p].push(i);
            }
        }
        let mut pending: Vec<_> = successors.iter().map(Vec::len).collect();
        let mut leaves: Vec<_> = (0..n).filter(|&i| pending[i] == 0).collect();
        let mut keys: Vec<_> = self.jobs.iter().map(|j| priority(j, i64::MAX)).collect();
        while let Some(i) = leaves.pop() {
            for &p in &predecessors[i] {
                if keys[i].0 < keys[p].1 {
                    keys[p] = priority(&self.jobs[p], keys[i].0);
                }
                pending[p] -= 1;
                if pending[p] == 0 {
                    leaves.push(p)
                }
            }
        }
        let mut pending: Vec<_> = predecessors.iter().map(Vec::len).collect();
        let mut ready: std::collections::BTreeSet<_> = (0..n)
            .filter(|&i| pending[i] == 0)
            .map(|i| (keys[i], i))
            .collect();
        let mut jobs: Vec<_> = std::mem::take(&mut self.jobs)
            .into_iter()
            .map(Some)
            .collect();
        while let Some((_, i)) = ready.pop_first() {
            self.jobs.extend(jobs[i].take());
            for &next in &successors[i] {
                pending[next] -= 1;
                if pending[next] == 0 {
                    ready.insert((keys[next], next));
                }
            }
        }
        self.jobs.extend(jobs.into_iter().flatten());
    }
    pub(crate) fn reliable(&self) -> bool {
        matches!(
            self.template.calendar_status.as_str(),
            "complete" | "confirmed"
        ) && self.template.invalid_events == 0
    }

    pub(crate) fn plan(&self) -> Result<Plan> {
        self.plan_with_booking(None)
    }

    pub(crate) fn plan_with_booking(&self, new_link: Option<(&str, i64)>) -> Result<Plan> {
        let mut free = self.free.clone();
        let mut plan = self.template.clone();
        let mut placed = BTreeMap::new();
        let no_end: std::collections::BTreeSet<_> = self
            .jobs
            .iter()
            .filter(|j| j.release.is_none())
            .map(|j| j.task.id.as_str())
            .collect();
        for slot in &plan.slots {
            let a = boundary(self.date, &slot.start, false).context("固定枠の開始が不正です")?;
            let b = boundary(self.date, &slot.end, true).context("固定枠の終了が不正です")?;
            placed.insert(slot.id.clone(), vec![(a, b)]);
        }
        for j in &self.jobs {
            let t = &j.task;
            if placed.contains_key(&t.id) {
                continue;
            }
            if plan.booked_ids.contains(&t.id) {
                // An invalid booking requires a decision. Never also offer
                // a time before the slot or silently move it past its end.
                if !j.links.is_empty() {
                    plan.waiting_count += 1;
                }
                plan.overflow.push(t.id.clone());
                continue;
            }
            if !j.links.is_empty() {
                plan.waiting_count += 1;
                // A wait without a delivery or task deadline is not a
                // commitment to use today's capacity.
                if j.cutoff.is_none() {
                    continue;
                }
            }
            if j.release.is_none() {
                plan.uncertain.push(format!(
                    "「{}」の受領または再開の時刻が未確認です。",
                    t.title
                ));
            }
            if j.cutoff.is_some_and(|c| c <= 0) && !plan.overflow.contains(&t.id) {
                plan.overflow.push(t.id.clone());
                continue;
            }
            let Some(minutes) = t.estimate_min.filter(|&m| m > 0) else {
                plan.unestimated.push(t.id.clone());
                continue;
            };
            if !j.tentative {
                plan.estimated_min = plan.estimated_min.saturating_add(minutes);
            }
            let prior = j.predecessors.iter().try_fold(0i64, |m, id| {
                if no_end.contains(id.as_str()) {
                    return None;
                }
                Some(m.max(placed.get(id)?.last()?.1))
            });
            if j.dependency_error.is_some() || prior.is_none() {
                plan.overflow.push(t.id.clone());
                continue;
            }
            let slots = if let Some(release) = j.release.map(|m| m.max(prior.unwrap_or_default())) {
                fit(&free, release, 1440, minutes, j.continuous, false)
            } else {
                fit(
                    &free,
                    prior.unwrap_or_default(),
                    j.cutoff.unwrap_or(1440),
                    minutes,
                    j.continuous,
                    true,
                )
            };
            let Some(slots) = slots else {
                plan.overflow.push(t.id.clone());
                continue;
            };
            if let Some(by) = j.requested {
                if let Some((_,end)) = slots.last().filter(|(_,end)| *end > by) {
                    plan.uncertain.push(format!("「{}」の回答は希望より{}分超過の見込みです。", t.title, end - by));
                }
            }
            for &(a, b) in &slots {
                subtract(&mut free, (a, b));
                let s = Slot {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    start: clock(a),
                    end: clock(b),
                };
                if j.tentative {
                    plan.reserved_min += b - a;
                    plan.reservations.push(s);
                } else {
                    plan.slots.push(s);
                }
            }
            placed.insert(t.id.clone(), slots);
        }
        for d in &self.deliveries {
            let jobs: Vec<_> = self
                .jobs
                .iter()
                .filter(|j| contains(d, &j.task.id))
                .collect();
            let booked_end = new_link
                .filter(|(id, _)| d["id"] == *id)
                .map(|(_, end)| end);
            if jobs.is_empty() && booked_end.is_none() && cutoff(self.date, d)? >= 1440 {
                continue;
            }
            plan.deadlines
                .push(self.assess(d, &jobs, &placed, booked_end)?);
        }
        plan.shortage_min = plan
            .estimated_min
            .saturating_add(plan.reserved_min)
            .saturating_sub(plan.free_min)
            .max(0);
        plan.slots.sort_by(|a, b| a.start.cmp(&b.start));
        plan.reservations.sort_by(|a, b| a.start.cmp(&b.start));
        Ok(plan)
    }

    fn assess(
        &self,
        d: &Value,
        jobs: &[&Job],
        placed: &BTreeMap<String, Gaps>,
        booked_end: Option<i64>,
    ) -> Result<Deadline> {
        let due =
            boundary(self.date, text(d, "deadline")?, false).context("期限を読み取れません")?;
        let limit = cutoff(self.date, d)?;
        let mut notes = vec![];
        let mut waiting_for = vec![];
        let mut ids = vec![];
        let mut finish = Some(booked_end.unwrap_or(0));
        let mut uncertain = false;
        if due >= 1440 {
            uncertain = true;
            notes.push("翌日以降の勤務枠と残り作業を確認してください".into());
        }
        if !self.reliable() {
            notes.push(
                if self.template.calendar_status == "off" {
                    "休業日です"
                } else {
                    "勤務枠と予定を確認してください"
                }
                .into(),
            );
            uncertain = true;
        }
        // Hold competing placements fixed. Backfill this deliverable in
        // reverse order, accounting for downstream work and the safety buffer.
        let mut backwards = self.free.clone();
        for (id, slots) in placed {
            if !contains(d, id) {
                for &part in slots {
                    subtract(&mut backwards, part);
                }
            }
        }
        let mut latest = None;
        let mut fits = true;
        let mut latest_end = BTreeMap::<&str, i64>::new();
        // Work outside the delivery keeps its current placement. A movable
        // prerequisite cannot be pushed past a fixed downstream start.
        for successor in self.jobs.iter().filter(|j| !contains(d, &j.task.id)) {
            if let Some(&(begin, _)) = placed
                .get(&successor.task.id)
                .and_then(|slots| slots.first())
            {
                for id in &successor.predecessors {
                    let bound = latest_end.entry(id.as_str()).or_insert(limit);
                    *bound = (*bound).min(begin);
                }
            }
        }
        let mut ordered = jobs.to_vec();
        // A short, ready step can occupy the gap before a blocked one.
        // Preserve the actual order, not the priority queue's insertion order.
        ordered.sort_by_key(|j| placed.get(&j.task.id).and_then(|s| s.first()).map(|p| p.0));
        for j in ordered.iter().rev() {
            let t = &j.task;
            if t.plan_date.as_deref() != Some(&self.template.date) {
                notes.push(format!("「{}」を今日の予定に入れるか確認", t.title));
                uncertain = true;
            }
            finish = finish.and_then(|m| placed.get(&t.id)?.last().map(|s| m.max(s.1)));
            // The booking has already been deducted from self.free.
            if self.template.slots.iter().any(|s| s.id == t.id) {
                continue;
            }
            for link in &j.links {
                let name = link["counterparty"].as_str().unwrap_or_default();
                let items = link["missing_items"]
                    .as_array()
                    .map(|xs| {
                        xs.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("・")
                    })
                    .unwrap_or_default();
                let what = if items.is_empty() {
                    link["request"].as_str().unwrap_or_default()
                } else {
                    &items
                };
                let msg = format!("{name} / {what}");
                if !waiting_for.contains(&msg) {
                    waiting_for.push(msg);
                }
                if !ids.contains(&link["id"]) {
                    ids.push(link["id"].clone());
                }
            }
            if j.dependency_error.is_some()
                || j.predecessors.iter().any(|id| !placed.contains_key(id))
            {
                uncertain = true;
                notes.push(format!("「{}」の先行作業を確認", t.title));
                fits = false;
            } else if !j.predecessors.is_empty() {
                waiting_for.push(format!("「{}」の先行作業", t.title));
            }
            if j.release.is_none() {
                if j.ai_wait {
                    waiting_for.push(format!("「{}」のAI成果物", t.title));
                    notes.push(format!("「{}」のAI依頼を確認", t.title));
                } else if !j.links.is_empty() {
                    notes.push(format!("「{}」の返答見込みを確認", t.title));
                } else {
                    notes.push(format!("「{}」の再開見込みを確認", t.title));
                }
                uncertain = true;
                finish = None;
            }
            let Some(m) = t.estimate_min.filter(|&m| m > 0) else {
                notes.push(format!("「{}」の残り時間を入力", t.title));
                uncertain = true;
                fits = false;
                continue;
            };
            let before = latest_end
                .get(t.id.as_str())
                .copied()
                .unwrap_or(limit)
                .min(j.cutoff.unwrap_or(limit));
            let earliest = j
                .predecessors
                .iter()
                .filter(|id| !contains(d, id))
                .filter_map(|id| placed.get(id)?.last().map(|p| p.1))
                .max()
                .unwrap_or(0);
            if let Some(slots) = fit(&backwards, earliest, before, m, j.continuous, true) {
                for predecessor in &j.predecessors {
                    let bound = latest_end.entry(predecessor.as_str()).or_insert(limit);
                    *bound = (*bound).min(slots[0].0);
                }
                if !j.links.is_empty() || j.ai_wait {
                    let last = slots[0].0;
                    latest = Some(last.min(latest.unwrap_or(last)));
                    for link in &j.links {
                        if link["next_check"]
                            .as_str()
                            .and_then(|s| boundary(self.date, s, true))
                            .is_some_and(|n| n >= last)
                        {
                            notes.push(format!("{}より前に確認を設定", clock(last)));
                        }
                    }
                }
                for slot in slots {
                    subtract(&mut backwards, slot);
                }
            } else {
                fits = false;
            }
        }
        let verify = jobs.is_empty() && booked_end.is_none();
        if verify {
            finish = None;
            notes.push(
                if d["task_ids"].as_array().is_some_and(Vec::is_empty) {
                    "仕事を関連付けるか、提出を確認"
                } else {
                    "実際に提出したか確認"
                }
                .into(),
            );
        }
        if !fits || due >= 1440 || !self.reliable() {
            latest = None;
        }
        if !self.reliable() || due >= 1440 {
            finish = None;
        }
        let late = finish.map(|end| (end - due).max(0));
        let status = if verify {
            "verify"
        } else if uncertain {
            "unknown"
        } else if finish.is_none() || late.is_some_and(|n| n > 0) {
            "late"
        } else if finish.is_some_and(|n| n > limit) {
            "buffer"
        } else if !waiting_for.is_empty() {
            "waiting"
        } else {
            "on_time"
        };
        if status == "late" {
            notes.push(match late {
                Some(n) => format!("{n}分遅延。提出先へ相談"),
                None => "勤務枠に収まりません。提出先へ相談".into(),
            });
        } else if status == "buffer" {
            notes.push("予備時間が足りません".into());
        }
        Ok(Deadline {
            id: text(d, "id")?.into(),
            recipient: text(d, "recipient")?.into(),
            artifact: text(d, "artifact")?.into(),
            deadline: text(d, "deadline")?.into(),
            buffer_min: due - limit,
            latest: latest.map(clock),
            finish: finish.map(clock),
            late_min: late,
            waiting_for,
            notes,
            status: status.into(),
            task_ids: jobs.iter().map(|j| j.task.id.clone()).collect(),
            commitment_ids: ids
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        })
    }
}

#[cfg(test)]
mod booking_progress {
    use super::*;
    use chrono::{Duration, Local};

    const DAY: &str = "2099-01-05";

    fn at(seconds: i64) -> NaiveDateTime {
        util::parse_date(DAY)
            .unwrap()
            .and_hms_opt(15, 0, 0)
            .unwrap()
            + Duration::seconds(seconds)
    }

    fn clock_start(store: &Store, id: &str, seconds: i64) -> Result<()> {
        let instant = at(seconds)
            .and_local_timezone(Local)
            .single()
            .unwrap()
            .to_utc()
            .to_rfc3339();
        assert_eq!(
            store.connection().execute(
                "UPDATE work_intervals SET started_at=?1 WHERE task_id=?2 AND ended_at IS NULL",
                params![instant, id],
            )?,
            1
        );
        Ok(())
    }

    fn fixture(run: impl FnOnce(&Store, &str, &str) -> Result<()>) -> Result<()> {
        struct Home(std::path::PathBuf, Option<std::ffi::OsString>);
        impl Drop for Home {
            fn drop(&mut self) {
                if let Some(value) = &self.1 {
                    std::env::set_var("DAYLOOP_HOME", value);
                } else {
                    std::env::remove_var("DAYLOOP_HOME");
                }
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _lock = crate::paths::TEST_HOME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("dayloop-fixed-{}", uid()));
        std::fs::create_dir(&path)?;
        let home = Home(path, std::env::var_os("DAYLOOP_HOME"));
        std::env::set_var("DAYLOOP_HOME", &home.0);
        assert_eq!(crate::paths::data_dir(), home.0);
        let store = Store::open()?;
        dispatch(
            &store,
            "work_day",
            &json!({"date":DAY,"expected_revision":0,"start":"15:00","end":"16:30",
                "off":false,"busy":[],"op_id":"hours","confirmed":true}),
        )?;
        let original = store.add_task("提案書", None, Some(25), "manual", None, Some(DAY))?;
        store.start(&original.id, None)?;
        let req = json!({"title":"レビュー","date":DAY,"start":"15:00","requested_by":"16:00",
            "later":"16:00","full_min":30,"brief_min":15,
            "pause":{"task_id":original.id,"remaining_min":25}});
        let shown = dispatch(&store, "work_compare", &json!({"request":req}))?;
        let accepted = dispatch(
            &store,
            "work_accept",
            &json!({"request":req,"revision":shown["revision"],"choice":"full",
                "resume_note":{"next_step":"図表を仕上げる"},"confirmed":true,"op_id":"accept"}),
        )?;
        run(&store, text(&accepted["task"], "id")?, &original.id)
    }

    #[test]
    fn a_continuous_review_keeps_its_end_and_never_lends_the_last_minute() -> Result<()> {
        fixture(|store, review, original| {
            store.start(review, None)?;
            clock_start(store, review, 0)?;
            for (seconds, remaining) in [(1, 29), (60, 29), (1740, 1), (1799, 0)] {
                let day = load(store, DAY, at(seconds))?;
                let plan = day.plan()?;
                assert!(plan.booking_alerts.is_empty(), "{plan:?}");
                assert_eq!(plan.slots.len(), 1);
                assert_eq!(plan.slots[0].id, review);
                assert_eq!(plan.slots[0].end, "15:30");
                assert!(plan.slots[0].start < plan.slots[0].end);
                assert_eq!(plan.estimated_min, remaining);
                assert_eq!(day.free, vec![(930, 990)]);
                assert_eq!(plan.reservations[0].id, original);
                assert_eq!(plan.reservations[0].start, "15:30");
                assert!(plan.uncertain.is_empty());
            }
            let expired = load(store, DAY, at(1800))?.plan()?;
            assert!(expired.overflow.iter().any(|id| id == review));
            assert!(!expired.uncertain.is_empty());
            assert_eq!(store.get_task(review)?.estimate_min, Some(30));
            assert_eq!(
                store.get_task(review)?.state,
                crate::model::State::InProgress
            );
            Ok(())
        })
    }

    #[test]
    fn late_paused_reestimated_or_conflicting_clocks_do_not_imply_progress() -> Result<()> {
        fixture(|store, review, _| {
            let check = |seconds| -> Result<()> {
                let plan = load(store, DAY, at(seconds))?.plan()?;
                assert!(!plan.booking_alerts.is_empty(), "{plan:?}");
                assert!(plan.overflow.iter().any(|id| id == review));
                assert!(!plan.uncertain.is_empty());
                Ok(())
            };
            check(300)?;
            store.start(review, None)?;
            clock_start(store, review, 60)?;
            check(300)?;
            clock_start(store, review, -86400)?;
            check(300)?;
            clock_start(store, review, 15)?;
            check(1)?;
            assert!(load(store, DAY, at(300))?.plan()?.booking_alerts.is_empty());
            store.adjust_estimate(review, 35, Some(30), "in_progress")?;
            check(300)?;
            store.adjust_estimate(review, 30, Some(35), "in_progress")?;
            for (rev, busy) in [
                json!([{"start":"15:01","end":"15:03","subject":"会議"}]),
                json!([{"start":"15:20","end":"15:25","subject":"会議"}]),
                json!([]),
            ]
            .into_iter()
            .enumerate()
            {
                dispatch(
                    store,
                    "work_day",
                    &json!({"date":DAY,"expected_revision":rev+1,"start":"15:00","end":"16:30",
                        "off":false,"busy":busy,"op_id":uid(),"confirmed":true}),
                )?;
                if rev < 2 {
                    check(300)?;
                }
            }
            for action in ["pause", "start"] {
                let before = dispatch(store, "work_timing", &json!({}))?;
                dispatch(
                    store,
                    "work_clock",
                    &json!({"id":review,"action":action,"expected_revision":before["revision"],
                        "op_id":uid(),"confirmed":true}),
                )?;
                if action == "start" {
                    clock_start(store, review, 20)?;
                }
                check(300)?;
            }
            Ok(())
        })
    }
}
