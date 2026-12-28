//! Resume directly on an open working date. Previews never create a day or a task.
use super::*;
use crate::{demo, model::State, store::MAX_CARRY, util};
use chrono::{NaiveDate, NaiveDateTime};

pub(super) fn specs() -> Vec<Value> {
    let s = json!({"type":"string"});
    vec![
        spec(
            "work_carry_preview",
            "今日・次の勤務日・指定日の持ち越し先、空き時間と期限を確認。移動しない",
            json!({"id":s,"to":s,"reschedule_due":s}),
            &["id"],
            false,
        ),
        spec(
            "work_carry",
            "表示した移動先の版を照合し、理由を残して1回だけ持ち越す",
            json!({"id":s,"to":s,"revision":s,"reason":s,"reschedule_due":s}),
            &["id", "to", "revision", "reason"],
            true,
        ),
    ]
}

fn first_open(store: &Store, mut date: NaiveDate) -> Result<Option<String>> {
    // Don't loop forever on a configuration with no scheduled workdays.
    // Later manually selected dates are checked individually by option().
    for _ in 0..366 {
        let key = date.to_string();
        if calendar::unavailable(store, &key, &calendar::view(store, &key)?)?.is_none() {
            return Ok(Some(key));
        }
        let Some(next) = date.succ_opt() else { break };
        date = next;
    }
    Ok(None)
}

pub fn default_target(store: &Store, from: &str) -> Result<String> {
    let tomorrow = util::parse_date(from)?
        .succ_opt()
        .context("日付の範囲を超えました")?;
    first_open(store, tomorrow.max(demo::planning_now().date()))?
        .context("次の勤務日が見つかりません。勤務枠を確認してください")
}

fn source(store: &Store, v: &Value) -> Result<Task> {
    let task = exact_task(store, text(v, "id")?)?;
    ensure!(
        task.state.is_open(),
        "元の仕事が変更されました。表示し直してください"
    );
    let date = task
        .plan_date
        .as_deref()
        .context("移動元の予定日がありません")?;
    ensure!(
        store.get_day(date)?.is_none_or(|d| d.closed_at.is_none()),
        "元の日誌は確定済みです"
    );
    if let Some(d) = optional(v, "reschedule_due")? {
        util::parse_date(d)?;
    }
    Ok(task)
}

fn option(
    store: &Store,
    t: &Task,
    date: &str,
    due: Option<&str>,
    now: NaiveDateTime,
) -> Result<Value> {
    let target = util::parse_date(date)?;
    let cal = calendar::view(store, date)?;
    let blocked = if target < now.date() || t.plan_date.as_deref().is_some_and(|d| date <= d) {
        Some("past")
    } else {
        calendar::unavailable(store, date, &cal)?
    };
    if let Some(status) = blocked {
        return Ok(json!({"date":date,"status":status,"can_move":false,"available_min":0}));
    }
    let mut job = t.clone();
    job.state = State::Planned;
    job.plan_date = Some(date.into());
    if let Some(d) = due {
        job.due = Some(d.into());
    }
    let mut agenda = schedule::moving(store, date, now, Some(&t.id), Some(job.clone()))?;
    agenda.prioritize();
    let plan = agenda.plan()?;
    let mut original = agenda.clone();
    original.jobs.retain(|j| j.task.id != t.id);
    let base = original.plan()?;
    let available = base
        .free_min
        .saturating_sub(base.reserved_min)
        .saturating_sub(base.estimated_min)
        .max(0);
    let mut warnings = vec![];
    let limit = t.carried_count >= MAX_CARRY;
    let valid_due = due.is_none_or(|d| Some(d) != t.due.as_deref() && d >= date);
    if limit && due.is_none() {
        warnings
            .push("持ち越し上限です。分割・取り下げ、または新しい期限を選んでください。".into());
    }
    if !valid_due {
        warnings.push("当初と異なる、移動先以降の期限を選んでください。".into());
    }
    if let Some(d) = &job.due {
        warnings.push(if d.as_str() < date {
            format!("仕事の期限 {d} を超過します。")
        } else if d == date {
            format!("仕事の期限は移動当日 {d} です。")
        } else {
            format!("仕事の期限 {d} より前です。")
        });
    } else {
        warnings.push("仕事の期限日は未設定です。".into());
    }
    if let Some(m) = job.estimate_min {
        if m > available {
            warnings.push(format!("空き時間が{}分不足します。", m - available));
        }
    } else {
        warnings.push("見積がないため、収まるか未判定です。".into());
    }
    if !agenda.reliable() || !base.unestimated.is_empty() || !base.uncertain.is_empty() {
        warnings.push("予定や残り時間に未確認の項目があります。空き時間は参考値です。".into());
    }
    if plan.overflow.contains(&t.id) {
        warnings.push("作業枠に収まりません。期限と他の予定を確認してください。".into());
    } else if plan.overflow.iter().any(|id| !base.overflow.contains(id)) {
        warnings.push("他の仕事が作業枠から外れます。".into());
    }
    if let Some(j) = agenda.jobs.iter().find(|j| j.task.id == t.id) {
        if !j.links.is_empty() {
            warnings.push("相手待ちを引き継ぎます。返答が必要です。".into());
        }
        if j.ai_wait {
            warnings.push("AI依頼の結果待ちも引き継ぎます。".into());
        }
        if let Some(request) = entry::requests(store)?[&t.id].as_str() {
            let late = j.requested.is_some_and(|m| m <= 0);
            warnings.push(format!(
                "回答希望 {}{}",
                request.replace('T', " "),
                if late { " は超過します。" } else { "" }
            ));
        }
    }
    for d in &plan.deadlines {
        let linked = d.task_ids.contains(&t.id);
        let changed = base
            .deadlines
            .iter()
            .find(|b| b.id == d.id)
            .is_none_or(|b| b.status != d.status || b.finish != d.finish);
        if linked || changed && matches!(d.status.as_str(), "late" | "unknown" | "buffer") {
            let status = match d.status.as_str() {
                "late" => "遅延の見込み",
                "buffer" => "予備不足",
                "verify" => "要提出確認",
                "unknown" => "未判定",
                _ => "期限内の見込み",
            };
            warnings.push(format!(
                "{} / {} 提出期限 {}　{}",
                d.recipient,
                d.artifact,
                util::local_datetime(&d.deadline),
                status
            ));
        }
    }
    warnings.extend(
        plan.uncertain
            .iter()
            .filter(|w| !base.uncertain.contains(w))
            .cloned(),
    );
    let mut view = json!({"date":date,"status":cal["status"],"available_min":available,
        "can_move":valid_due&&(!limit||due.is_some()),"warnings":warnings,
        "due":job.due,"due_late":job.due.as_deref().is_some_and(|d|d<date),
        "shortage_min":plan.shortage_min});
    // Minute counts move with the clock. A person who confirms a minute later decides on the same
    // facts, so the revision covers which warnings stand, not their minutes.
    let mut seen = view.clone();
    seen["available_min"] = Value::Null;
    seen["shortage_min"] = json!(plan.shortage_min > 0);
    seen["warnings"] = warnings.iter().map(|w| without_minutes(w)).collect();
    view["revision"] = json!(fingerprint(&json!([
        t.id,
        store.plan_revision(date)?,
        seen,
        due,
        now.date().to_string()
    ])));
    Ok(view)
}

fn without_minutes(warning: &str) -> String {
    let mut out = String::with_capacity(warning.len());
    for c in warning.chars() {
        if c == '分' {
            while out.ends_with(|d: char| d.is_ascii_digit()) {
                out.pop();
            }
        }
        out.push(c);
    }
    out
}

pub(super) fn preview(store: &Store, v: &Value) -> Result<Value> {
    preview_at(store, v, demo::planning_now())
}

fn preview_at(store: &Store, v: &Value, now: NaiveDateTime) -> Result<Value> {
    let t = source(store, v)?;
    let from = t.plan_date.as_deref().context("元の日付が必要です")?;
    let base = util::parse_date(from)?;
    let due = optional(v, "reschedule_due")?;
    let today = now.date();
    let mut out =
        json!({"from":from,"due":t.due,"carried_count":t.carried_count,"limit":MAX_CARRY});
    if base < today {
        out["today"] = option(store, &t, &today.to_string(), due, now)?;
    }
    let start = base
        .max(today)
        .succ_opt()
        .context("日付の範囲を超えました")?;
    if let Some(key) = first_open(store, start)? {
        out["next"] = option(store, &t, &key, due, now)?;
    }
    if let Some(to) = optional(v, "to")? {
        out["manual"] = option(store, &t, to, due, now)?;
    }
    out["default_target"] = json!(if out["today"]["revision"].is_string() {
        "today"
    } else if !out["next"].is_null() {
        "next"
    } else {
        "manual"
    });
    Ok(out)
}

pub(super) fn apply(store: &Store, v: &Value) -> Result<Value> {
    let t = source(store, v)?;
    let date = text(v, "to")?;
    let due = optional(v, "reschedule_due")?;
    let current = option(store, &t, date, due, demo::planning_now())?;
    ensure!(
        current["can_move"] == true && current["revision"] == text(v, "revision")?,
        "移動先の予定か期限が変わりました。再確認してください。"
    );
    let child = store.carry_over(&t.id, text(v, "reason")?, date, due)?;
    Ok(json!({"from":t.plan_date,"task":child}))
}

#[cfg(test)]
mod minutes {
    use super::*;

    const DAY: &str = "2099-01-05";

    fn today(store: &Store, id: &str, time: &str) -> Result<Value> {
        let now = NaiveDateTime::parse_from_str(&format!("{DAY} {time}"), "%Y-%m-%d %H:%M")?;
        Ok(preview_at(store, &json!({"id":id}), now)?["today"].take())
    }

    fn fixture(requested_at: Option<&str>, run: impl FnOnce(&Store, &str) -> Result<()>) -> Result<()> {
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
        let path = std::env::temp_dir().join(format!("dayloop-carry-{}", uid()));
        std::fs::create_dir(&path)?;
        let home = Home(path, std::env::var_os("DAYLOOP_HOME"));
        std::env::set_var("DAYLOOP_HOME", &home.0);
        let store = Store::open()?;
        dispatch(
            &store,
            "work_day",
            &json!({"date":DAY,"expected_revision":0,"start":"09:00","end":"18:00",
                "off":false,"busy":[],"op_id":"hours","confirmed":true}),
        )?;
        let mut entry = json!({"title":"見積条件を確認する","date":"2099-01-02","estimate_min":25,
            "op_id":"entry","confirmed":true});
        if let Some(at) = requested_at {
            entry["requested_at"] = json!(at);
        }
        let saved = dispatch(&store, "work_entry", &entry)?;
        run(&store, text(&saved["task"], "id")?)
    }

    #[test]
    fn a_minute_later_the_same_facts_keep_their_revision() -> Result<()> {
        fixture(None, |store, id| {
            let (first, later) = (today(store, id, "10:00")?, today(store, id, "10:01")?);
            assert_eq!(first["available_min"], 480, "{first}");
            assert_eq!(later["available_min"], 479, "{later}");
            assert_eq!(first["warnings"], later["warnings"]);
            assert_eq!(first["revision"], later["revision"]);
            Ok(())
        })
    }

    #[test]
    fn running_short_changes_the_revision_and_a_growing_shortage_does_not() -> Result<()> {
        fixture(None, |store, id| {
            let (fits, short, shorter) =
                (today(store, id, "17:30")?, today(store, id, "17:40")?, today(store, id, "17:41")?);
            assert!(!fits["warnings"].to_string().contains("不足"), "{fits}");
            assert!(short["warnings"].to_string().contains("空き時間が5分不足します。"), "{short}");
            assert!(shorter["warnings"].to_string().contains("空き時間が6分不足します。"), "{shorter}");
            assert_ne!(fits["revision"], short["revision"]);
            assert_eq!(short["revision"], shorter["revision"]);
            Ok(())
        })
    }

    #[test]
    fn a_reply_that_runs_a_minute_later_keeps_the_revision() -> Result<()> {
        fixture(Some("2099-01-05T10:00"), |store, id| {
            let (first, later) = (today(store, id, "10:30")?, today(store, id, "10:31")?);
            assert!(first["warnings"].to_string().contains("55分超過の見込み"), "{first}");
            assert!(later["warnings"].to_string().contains("56分超過の見込み"), "{later}");
            assert_eq!(first["revision"], later["revision"]);
            Ok(())
        })
    }
}
