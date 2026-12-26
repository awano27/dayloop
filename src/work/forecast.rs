//! Project work once across this and next week. Every suggested move must
//! fit both the real ledger and the other proposed moves. Approval of one
//! move invalidates the original view; it never silently approves the rest.
use super::*;
use crate::{
    capacity::{boundary, clock, Gaps},
    model::State,
    util,
};
use chrono::{Datelike, Days, NaiveDate, NaiveDateTime};
use schedule::{fit, subtract, Job};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn specs() -> Vec<Value> {
    vec![
        spec(
            "work_forecast",
            "今日から来週末までの不足・未確認・仮確保と、実行できる前倒し案を表示",
            json!({"date":{"type":"string"}}),
            &[],
            false,
        ),
        spec(
            "work_advance",
            "確認した前倒し案を1件だけ適用。予定日と作業枠を更新し、期限は維持",
            json!({"date":{"type":"string"},"revision":{"type":"string"},"suggestion_id":{"type":"string"},
                "reason":{"type":"string"}}),
            &["date", "revision", "suggestion_id", "reason"],
            true,
        ),
    ]
}
fn length(gaps: &Gaps) -> i64 {
    gaps.iter().map(|(l, h)| h - l).sum()
}
fn usable(gaps: &Gaps, after: i64, before: i64, whole: bool) -> i64 {
    let widths = gaps
        .iter()
        .map(|&(a, b)| (b.min(before) - a.max(after)).max(0));
    if whole {
        widths.max().unwrap_or(0)
    } else {
        widths.sum()
    }
}
fn describe_free(gaps: &Gaps) -> Vec<Value> {
    gaps.iter()
        .map(|&(a, b)| json!({"start":clock(a),"end":clock(b)}))
        .collect()
}

struct Frame {
    date: String,
    status: String,
    available: Option<i64>,
    busy: i64,
    reserved: i64,
    short: Option<i64>,
    free: Gaps,
    slots: Vec<Value>,
    issues: Vec<String>,
}

impl Frame {
    fn view(&self, this_week: bool) -> Value {
        let mut slots = self.slots.clone();
        slots.sort_by_key(|s| s["start"].as_str().unwrap_or_default().to_owned());
        json!({"date":self.date,"week":if this_week{"this"}else{"next"},"status":self.status,
            "available_min":self.available,"busy_min":self.busy,"reserved_min":self.reserved,
            "remaining_min":self.short.map(|_|length(&self.free)),"shortage_min":self.short,
            "slots":slots,"issues":self.issues,"free":if self.short.is_some(){describe_free(&self.free)}else{vec![]}})
    }
}
struct Shortfall {
    index: usize,
    task: Task,
    minutes: i64,
    gap: i64,
    limit: i64, // local minutes from the first midnight of the horizon
    continuous: bool,
}
struct Horizon {
    days: Vec<Frame>,
    risks: Vec<Value>,
    ends: BTreeMap<String, i64>,
    moves: Vec<Shortfall>,
    seen: BTreeSet<String>,
}

impl Horizon {
    fn issue(&mut self, frame: &mut Frame, t: &Task, reason: &str, minutes: Option<i64>) {
        let message = format!("{}　{reason}", t.title);
        frame.issues.push(message);
        self.risks
            .push(json!({"task_id":t.id,"title":t.title,"date":frame.date,
            "reason":reason,"shortage_min":minutes}));
    }

    fn add_day(&mut self, store: &Store, date: NaiveDate, now: NaiveDateTime) -> Result<()> {
        let key = date.to_string();
        let index = self.days.len();
        let origin = index as i64 * 1440;
        let cal = calendar::view(store, &key)?;
        let agenda = schedule::load(store, &key, now)?;
        let p = &agenda.template;
        let status = if store.get_day(&key)?.is_some_and(|d| d.closed_at.is_some()) {
            "closed"
        } else if cal["off"] == true
            || cal["manual_hours"] != true && cal["scheduled_workday"] == false
        {
            "off"
        } else if p.invalid_events > 0 {
            "invalid"
        } else {
            &p.calendar_status
        };
        let known = matches!(status, "complete" | "confirmed");
        let available = match status {
            "complete" | "confirmed" => Some(p.free_min),
            "off" | "closed" => Some(0),
            _ => None,
        };
        let mut f = Frame {
            date: key.clone(),
            status: status.into(),
            available,
            busy: p.busy_min,
            reserved: if known { p.reserved_min } else { 0 },
            short: available.map(|_| 0),
            free: if known { agenda.free.clone() } else { vec![] },
            slots: vec![],
            issues: p.booking_alerts.clone(),
        };
        if known {
            for slot in &p.slots {
                let end =
                    boundary(date, &slot.end, true).context("予約の終了時刻を確認してください")?;
                self.ends.insert(slot.id.clone(), origin + end);
                f.slots.push(
                    json!({"task_id":slot.id,"title":slot.title,"start":slot.start,
                    "end":slot.end,"tentative":false,"fixed":true}),
                );
            }
        }
        let initial = length(&f.free);
        let original = f.free.clone();
        let mut by_cutoff = BTreeMap::<i64, i64>::new();
        let mut demand = 0i64;
        let mut largest_deficit = 0i64;
        for j in &agenda.jobs {
            let t = &j.task;
            // A daily view also shows unscheduled, overdue and *other days'*
            // linked tasks. Count each at its actual scheduled date only.
            if t.plan_date.as_deref() != Some(&key) || !self.seen.insert(t.id.clone()) {
                continue;
            }
            let cutoff = j.cutoff.unwrap_or(i64::MAX).min(
                t.due
                    .as_deref()
                    .and_then(|due| util::parse_date(due).ok())
                    .map(|d| (d - date).num_days() * 1440 + 1440)
                    .unwrap_or(i64::MAX),
            );
            let limit = origin.saturating_add(cutoff);
            if available.is_none() {
                self.issue(
                    &mut f,
                    t,
                    "勤務枠と予定が未確認です。確認してから計算してください",
                    None,
                );
                continue;
            }
            if p.booked_ids.contains(&t.id) {
                if let Some(end) = self.ends.get(&t.id).copied() {
                    if end > limit {
                        largest_deficit = largest_deficit.max(end - limit);
                        self.issue(
                            &mut f,
                            t,
                            "確保した枠では期限または予備時間に間に合いません",
                            Some(end - limit),
                        );
                    }
                } else {
                    self.issue(
                        &mut f,
                        t,
                        "引き受けた時間と勤務枠・待ち条件が一致しません",
                        None,
                    );
                    f.short = None;
                }
                continue;
            }
            let Some(m) = t.estimate_min.filter(|m| *m > 0) else {
                self.issue(&mut f, t, "残り時間の見積が必要です", None);
                f.short = None;
                continue;
            };
            if let Some(reason) = &j.dependency_error {
                self.issue(&mut f, t, reason, None);
                f.short = None;
                continue;
            }
            let Some(ready) = self.ready(j, origin) else {
                // Preserve the last usable interval without assuming a time
                // for an overdue reply. Its successor has no reliable ETA.
                if j.release.is_none() && j.cutoff.is_some() && j.predecessors.is_empty() {
                    if let Some(parts) = fit(&f.free, 0, cutoff.min(1440), m, j.continuous, true) {
                        for (a, b) in parts {
                            subtract(&mut f.free, (a, b));
                            f.slots.push(json!({"task_id":t.id,"title":t.title,"start":clock(a),"end":clock(b),
                                "tentative":true,"fixed":false}));
                            f.reserved += b - a;
                        }
                    }
                }
                self.issue(
                    &mut f,
                    t,
                    if j.release.is_none() {
                        "受領または再開の時刻を確認してください"
                    } else {
                        "先行作業の終了を確認できません"
                    },
                    None,
                );
                f.short = None;
                continue;
            };
            demand = demand.saturating_add(m);
            let total = by_cutoff.entry(cutoff.min(1440)).or_default();
            *total = total.saturating_add(m);
            let capacity = usable(&f.free, ready, cutoff.min(1440), j.continuous);
            let gap = m.saturating_sub(capacity).max(0);
            if gap > 0 {
                largest_deficit = largest_deficit.max(gap);
                let reason = if status == "off" {
                    "休業日に予定されています".into()
                } else if cutoff <= 0 {
                    "予定日より前に期限を迎えます".into()
                } else if j.continuous {
                    format!("連続{m}分が必要です。期限内の最長枠は{capacity}分です")
                } else {
                    format!("期限内の空きは{capacity}分で、{gap}分不足します")
                };
                self.issue(&mut f, t, &reason, Some(gap));
                if index > 0
                    && t.state == State::Planned
                    && !j.tentative
                    && j.predecessors.is_empty()
                    && !resume::paused(store, &t.id)?
                    && status != "closed"
                {
                    self.moves.push(Shortfall {
                        index,
                        task: t.clone(),
                        minutes: m,
                        gap,
                        limit,
                        continuous: j.continuous,
                    });
                }
            }
            // Show the actual late finish if a same-day slot exists. A
            // blocked or incomplete placement is never an eligible release.
            let Some(parts) = fit(&f.free, ready, 1440, m, j.continuous, false) else {
                continue;
            };
            for &(a, b) in &parts {
                subtract(&mut f.free, (a, b));
                f.slots.push(
                    json!({"task_id":t.id,"title":t.title,"start":clock(a),"end":clock(b),
                    "tentative":j.tentative,"fixed":false}),
                );
                if j.tentative {
                    f.reserved += b - a;
                }
            }
            self.ends.insert(
                t.id.clone(),
                origin + parts.last().context("作業枠を確認してください")?.1,
            );
        }
        if f.short.is_some() {
            let mut required = 0i64;
            for (cutoff, m) in by_cutoff {
                required = required.saturating_add(m);
                largest_deficit = largest_deficit
                    .max(required.saturating_sub(usable(&original, 0, cutoff, false)));
            }
            f.short = Some(largest_deficit.max(demand.saturating_sub(initial)).max(0));
        }
        for d in agenda.deliveries.iter().filter(|d| d["status"] == "open") {
            if !boundary(date, text(d, "deadline")?, false).is_some_and(|m| (0..1440).contains(&m))
            {
                continue;
            }
            let any = agenda
                .jobs
                .iter()
                .any(|j| schedule::contains(d, &j.task.id));
            if !any {
                let title = format!("{} / {}", text(d, "recipient")?, text(d, "artifact")?);
                f.issues.push(format!("{title}　提出確認が残っています"));
                self.risks.push(
                    json!({"date":key,"task_id":null,"delivery_id":d["id"],"title":title,
                    "reason":"関連作業または提出済みの根拠を確認してください","shortage_min":null}),
                );
            }
        }
        self.days.push(f);
        Ok(())
    }
    fn ready(&self, job: &Job, origin: i64) -> Option<i64> {
        job.predecessors.iter().try_fold(job.release?, |at, id| {
            Some(at.max(*self.ends.get(id)? - origin))
        })
    }
    fn proposals(&self) -> Vec<Value> {
        // Use a second copy so the original free time is still visible next
        // to each proposal. Suggested earlier slots cannot overlap each other.
        let mut free: Vec<Gaps> = self.days.iter().map(|f| f.free.clone()).collect();
        let mut suggestions = vec![];
        for job in &self.moves {
            let from = &self.days[job.index];
            let m = job.minutes;
            let last = job.limit.saturating_sub(job.index as i64 * 1440).min(1440);
            let room = if job.continuous {
                0
            } else {
                usable(&free[job.index], 0, last, false).min(m)
            };
            let needed = (m - room).max(job.gap);
            for i in (0..job.index).rev() {
                let target = &self.days[i];
                if target.short != Some(0)
                    || !matches!(target.status.as_str(), "confirmed" | "complete")
                {
                    continue;
                }
                let until = job.limit.saturating_sub(i as i64 * 1440).min(1440);
                let Some(slot) = fit(&free[i], 0, until, needed, true, false) else {
                    continue;
                };
                let (a, b) = slot[0];
                if needed < m {
                    let Some(residual) = fit(&free[job.index], 0, last, m - needed, false, false)
                    else {
                        continue;
                    };
                    for part in residual {
                        subtract(&mut free[job.index], part);
                    }
                }
                subtract(&mut free[i], (a, b));
                let kind = if needed == m { "move" } else { "part" };
                let id = fingerprint(&json!([job.task.id, from.date, target.date, a, b, kind]));
                let reason = format!(
                    "{}には{}分の作業枠が足りません。{}の{}〜{}に{}分を確保できます。",
                    from.date,
                    job.gap,
                    target.date,
                    clock(a),
                    clock(b),
                    needed
                );
                suggestions.push(json!({"id":id,"task_id":job.task.id,"title":job.task.title,
                    "from":from.date,"to":target.date,"start":clock(a),"end":clock(b),"minutes":needed,"kind":kind,"reason":reason}));
                break;
            }
        }
        suggestions
    }
}

pub(super) fn preview(store: &Store, v: &Value) -> Result<Value> {
    let date = util::resolve_date(optional(v, "date")?)?;
    let base = util::parse_date(&date)?;
    let this_week = 7 - base.weekday().num_days_from_monday() as usize;
    let now = crate::demo::planning_now();
    let mut h = Horizon {
        days: vec![],
        risks: vec![],
        ends: BTreeMap::new(),
        moves: vec![],
        seen: BTreeSet::new(),
    };
    for i in 0..this_week + 7 {
        let day = base
            .checked_add_days(Days::new(i as u64))
            .context("予測できる日付を指定してください")?;
        h.add_day(store, day, now)?;
    }
    let through = h
        .days
        .last()
        .context("予測期間を確認してください")?
        .date
        .clone();
    let deliveries = delivery::expanded(store)?;
    let mut unplanned = BTreeSet::new();
    for t in store.active_tasks()? {
        if h.seen.contains(&t.id) {
            continue;
        }
        let due = t
            .due
            .as_deref()
            .and_then(|s| util::parse_date(s).ok())
            .map(|d| (d - base).num_days() * 1440 + 1439);
        let cutoff = deliveries
            .iter()
            .filter(|d| d["status"] == "open" && schedule::contains(d, &t.id))
            .filter_map(|d| schedule::cutoff(base, d).ok())
            .chain(due)
            .min();
        if let Some(limit) = cutoff.filter(|m| *m < (h.days.len() as i64) * 1440) {
            let i = limit.max(0) as usize / 1440;
            let reason = "期限内の作業日が未確定です。受信箱または以前の仕事を確認してください";
            h.risks.push(json!({"date":h.days[i].date,"task_id":t.id,"title":t.title,"reason":reason,"shortage_min":null}));
            h.days[i].issues.push(format!("{}　{reason}", t.title));
            h.days[i].short = None;
            unplanned.insert(i);
        }
    }
    // Do not offer a slot that a known unplanned obligation could depend on.
    for i in unplanned {
        h.days[i].free.clear();
    }
    let dependencies = dependency::list(store)?;
    let days: Vec<_> = h
        .days
        .iter()
        .enumerate()
        .map(|(i, f)| f.view(i < this_week))
        .collect();
    let suggestions = h.proposals();
    let revision = fingerprint(&json!([
        store.plan_revision(&date)?,
        days,
        h.risks,
        suggestions,
        dependencies
    ]));
    Ok(
        json!({"date":date,"through":through,"revision":revision,"days":days,"risks":h.risks,
        "suggestions":suggestions,"dependencies":dependencies}),
    )
}

pub(super) fn advance(store: &Store, v: &Value) -> Result<Value> {
    let view = preview(store, v)?;
    ensure!(
        view["revision"] == text(v, "revision")?,
        "仕事・予定・空き枠が変わりました。見通しを再表示してください"
    );
    let selected = text(v, "suggestion_id")?;
    let s = view["suggestions"]
        .as_array()
        .context("前倒し案がありません")?
        .iter()
        .find(|s| s["id"] == selected)
        .context("前倒し案を選び直してください")?;
    let from = text(s, "from")?;
    let to = text(s, "to")?;
    let reason = text(v, "reason")?;
    let t = exact_task(store, text(s, "task_id")?)?;
    ensure!(
        t.state == State::Planned && t.plan_date.as_deref() == Some(from) && from > to,
        "仕事の状態を再確認してください"
    );
    for d in [from, to] {
        ensure!(
            store.get_day(d)?.is_none_or(|day| day.closed_at.is_none()),
            "終了した日の予定は変更できません"
        );
    }
    dependency::ensure_ready(store, &t.id)?;
    jobs::ensure_free(store, &t.id)?;
    ensure!(
        !crate::commitment::blocked_task_ids(store)?.contains(&t.id),
        "相手待ちです"
    );
    let m = integer(s, "minutes", 1, 1440)?;
    store.ensure_day(to)?;
    let task = if s["kind"] == "part" {
        let old = t.estimate_min.context("残り時間を確認してください")?;
        ensure!(old > m, "残り時間が変わりました");
        let new = store.add_task(
            &format!("{}（先行分）", t.title),
            t.due.as_deref(),
            Some(m),
            "dayloop",
            Some(&format!("advance:{}", t.id)),
            Some(to),
        )?;
        store.adjust_estimate(&t.id, old - m, Some(old), t.state.as_str())?;
        for d in delivery::expanded(store)?
            .into_iter()
            .filter(|d| d["status"] == "open" && schedule::contains(d, &t.id))
        {
            let original =
                find(store, "delivery", text(&d, "id")?)?.context("提出を再確認してください")?;
            delivery::attach(store, original, &new, reason)?;
        }
        let prior = find(store, "dependency", &t.id)?.unwrap_or_default();
        let mut pred = prior["predecessor_ids"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        pred.push(json!(new.id));
        dependency::edit(
            store,
            &json!({"task_id":t.id,"predecessor_ids":pred,"continuous":false,
            "expected_revision":prior["revision"].as_i64().unwrap_or(0),"evidence":reason}),
        )?;
        new
    } else {
        let changed = store.connection().execute(
            "UPDATE tasks SET plan_date=?1 WHERE id=?2 AND plan_date=?3 AND state='planned'",
            params![to, t.id, from],
        )?;
        ensure!(changed == 1, "仕事の日付を再確認してください");
        exact_task(store, &t.id)?
    };
    save(
        store,
        "booking",
        "advance",
        json!({"id":task.id,"date":to,"start":s["start"],"end":s["end"],
        "title":task.title,"choice":"advance","original":t.id}),
        Some(reason),
        Some(text(s, "reason")?),
    )?;
    let record = save(
        store,
        "advance",
        "advance",
        json!({"id":uid(),"task_id":task.id,"original_id":t.id,
        "from":from,"to":to,"kind":s["kind"],"minutes":m,"before":t,"after":task,"proposal":s}),
        Some(reason),
        Some(text(s, "reason")?),
    )?;
    // Recalculate against the tentative write. Re-ranking a split or adding
    // a prerequisite must not cause another job to miss its slot.
    let after = preview(store, v)?;
    for risk in after["risks"].as_array().into_iter().flatten() {
        let old = view["risks"].as_array().into_iter().flatten().find(|r| {
            r["task_id"] == risk["task_id"]
                && r["delivery_id"] == risk["delivery_id"]
                && r["date"] == risk["date"]
        });
        ensure!(
            risk["task_id"] != task.id
                && risk["task_id"] != t.id
                && old.is_some_and(|r| {
                    match (r["shortage_min"].as_i64(), risk["shortage_min"].as_i64()) {
                        (Some(a), Some(b)) => b <= a,
                        (None, None) => r["reason"] == risk["reason"],
                        _ => false,
                    }
                }),
            "ほかの作業や期限に影響が出るため前倒しを取り消しました。予定を見直してください"
        );
    }
    Ok(json!({"task":task,"from":from,"to":to,"record":record}))
}
