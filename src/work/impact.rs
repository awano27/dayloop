//! Compare an interruption against exactly the same local calendar, work
//! and outstanding dependencies as the daily view. Only accept() can persist.
use super::*;
use crate::{
    capacity::{clock, Plan},
    util,
};
use schedule::{subtract, Agenda};
use serde::Deserialize;
use std::collections::BTreeSet;

pub(super) fn specs() -> Vec<Value> {
    let request = json!({"type":"object","additionalProperties":false,
    "required":["date","start","requested_by","full_min","brief_min","later"],
    "properties":{
        "date":{"type":"string","description":"現地日付 YYYY-MM-DD"},
        "title":{"type":"string","description":"候補IDか仕事名の一方を指定"},
        "candidate_id":{"type":"string","description":"未採用の候補の完全ID"},
        "delivery_id":{"type":"string","description":"関連付ける提出の完全ID"},
        "due":{"type":"string","description":"仕事の期限日。省略時は対象日"},
        "start":{"type":"string","description":"依頼の開始 HH:MM"},
        "requested_by":{"type":"string","description":"回答希望 HH:MM"},
        "full_min":{"type":"integer"},"brief_min":{"type":"integer"},
        "later":{"type":"string","description":"開始をずらす案 HH:MM"},
        "pause":{"type":"object","description":"今中断する進行中の仕事と残り時間。確定時は resume_note が必要",
          "additionalProperties":false,"required":["task_id","remaining_min"],
          "properties":{"task_id":{"type":"string"},"remaining_min":{"type":"integer"}}},
        "overrides":{"type":"array","description":"提出作業の仮条件。試算専用",
            "items":{"type":"object","additionalProperties":false,"required":["task_id"],
                "properties":{"task_id":{"type":"string"},"minutes":{"type":"integer"},"ready_at":{"type":"string"}}}}
    }});
    vec![
        spec(
            "work_compare",
            "登録せずに全件、要点、時間変更、辞退と元の予定を比較。下書きは送信しない",
            json!({"request":request}),
            &["request"],
            false,
        ),
        spec(
            "work_accept",
            "表示した案を本人確認後に登録。予定・約束・入力の変更を拒否。辞退は記録しない",
            json!({"request":request,"revision":{"type":"string"},"choice":{"type":"string","enum":["full","brief","later"]},
          "resume_note":{"type":"object","additionalProperties":false,"required":["next_step"],
            "properties":{"next_step":{"type":"string"},"memo":{"type":"string"},"reference":{"type":"string"}}},
          "acknowledge_risk":{"type":"boolean","description":"遅れ等への本人の追加確認"}}),
            &["request", "revision", "choice"],
            true,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    task_id: String,
    minutes: Option<i64>,
    ready_at: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    date: String,
    title: Option<String>,
    candidate_id: Option<String>,
    delivery_id: Option<String>,
    due: Option<String>,
    start: String,
    requested_by: String,
    full_min: i64,
    brief_min: i64,
    later: String,
    pause: Option<resume::Pause>,
    #[serde(default)]
    overrides: Vec<Change>,
}

fn minute(s: &str) -> Result<i64> {
    let value = crate::capacity::minute(
        chrono::NaiveTime::parse_from_str(s, "%H:%M").context("時刻は HH:MM で指定してください")?,
    );
    ensure!(clock(value) == s, "時刻は HH:MM で指定してください");
    Ok(value)
}

fn with_slot(
    day: &Agenda,
    a: i64,
    m: i64,
    delivery: Option<&str>,
    pause: Option<&resume::Pause>,
) -> Result<Option<Plan>> {
    let b = a + m;
    if !day.free.iter().any(|&(l, r)| l <= a && b <= r) {
        return Ok(None);
    }
    let mut trial = day.clone();
    subtract(&mut trial.free, (a, b));
    if let Some(p) = pause {
        let j = trial
            .jobs
            .iter_mut()
            .find(|j| j.task.id == p.task_id)
            .context("中断対象が変わりました")?;
        j.release = j.release.map(|at| at.max(b));
        j.tentative = true;
    }
    trial.prioritize();
    Ok(Some(trial.plan_with_booking(delivery.map(|id| (id, b)))?))
}
fn late(plan: &Plan) -> bool {
    plan.deadlines
        .iter()
        .any(|d| matches!(d.status.as_str(), "late" | "buffer"))
        || !plan.overflow.is_empty()
        || !plan.booking_alerts.is_empty()
}
fn missing(plan: &Plan) -> bool {
    !plan.unestimated.is_empty()
        || !plan.uncertain.is_empty()
        || plan
            .deadlines
            .iter()
            .any(|d| matches!(d.status.as_str(), "unknown" | "verify"))
}

fn differences(base: &Plan, next: &Plan) -> Vec<Value> {
    let mut changes = vec![];
    for d in &next.deadlines {
        let Some(old) = base.deadlines.iter().find(|x| x.id == d.id) else {
            continue;
        };
        let delay = old
            .finish
            .as_deref()
            .zip(d.finish.as_deref())
            .and_then(|(a, b)| Some(minute(b).ok()? - minute(a).ok()?));
        if old.finish != d.finish || old.status != d.status || old.latest != d.latest {
            changes.push(
                json!({"id":d.id,"recipient":d.recipient,"artifact":d.artifact,
                "before":old.finish,"after":d.finish,"delay_min":delay,
                "before_status":old.status,"after_status":d.status,"late_min":d.late_min,
                "before_latest":old.latest,"after_latest":d.latest}),
            );
        }
    }
    changes
}

fn reply(title: &str, choice: &str, end: i64, risk: bool) -> String {
    if choice == "decline" {
        return format!("「{title}」について、先約のためご希望の時間での対応は難しい状況です。今回は辞退させてください。");
    }
    let time = clock(end);
    if risk {
        return format!("「{title}」について、先約との調整が必要です。対応可能な範囲と回答時刻を確認してからお返事します。");
    }
    match choice {
        "brief"=>format!("「{title}」は、要点に絞れば{time}までに回答できます。この範囲でよろしいでしょうか。"),
        "later"=>format!("「{title}」の全件を確認する場合、回答は{time}になります。こちらの時刻でよろしいでしょうか。"),
        _=>format!("「{title}」をお引き受けします。全件確認し、{time}までに回答します。"),
    }
}

pub(super) fn compare(store: &Store, v: &Value) -> Result<Value> {
    let r: Request = serde_json::from_value(v["request"].clone())
        .context("依頼の時刻・分数・対象を確認してください")?;
    let title = match (&r.title, &r.candidate_id) {
        (Some(t), None) if !t.trim().is_empty() && t.len() <= 4096 => t.trim().to_string(),
        (None, Some(id)) => {
            let c = store.get_candidate(id)?;
            ensure!(
                c.id == *id && c.status == "open",
                "この候補は変更済みです。受信箱を確認してください"
            );
            c.title
        }
        _ => bail!("仕事の名前を入力するか、候補を1件選んでください"),
    };
    let (start, by, later) = (
        minute(&r.start)?,
        minute(&r.requested_by)?,
        minute(&r.later)?,
    );
    ensure!(
        (1..=1440).contains(&r.full_min) && (1..=r.full_min).contains(&r.brief_min),
        "全件は1～1440分、要点は全件以下の正の分数を指定してください"
    );
    ensure!(
        by > start && later > start,
        "回答希望と変更案は、開始より後にしてください"
    );
    let now = crate::demo::planning_now();
    let mut day = schedule::load(store, &r.date, now)?;
    if let Some(due) = &r.due {
        util::parse_date(due)?;
    }
    let delivery = r.delivery_id.as_deref();
    if let Some(id) = delivery {
        ensure!(
            day.deliveries.iter().any(|d| d["id"] == id),
            "提出の約束を再表示してください"
        );
    }
    if let Some(p) = &r.pause {
        resume::prepare(&mut day, p)?;
    }
    let trial = |day: &Agenda, a, m| with_slot(day, a, m, delivery, r.pause.as_ref());
    // Send the exact assumptions used by this read, even if a separate
    // process updated the ledger while a comparison was still visible.
    let mut assumptions: Vec<_> = day
        .jobs
        .iter()
        .filter(|j| {
            j.cutoff.is_some()
                && !day.template.booked_ids.contains(&j.task.id)
                && r.pause.as_ref().is_none_or(|p| p.task_id != j.task.id)
        })
        .map(|j| {
            json!({"id":j.task.id,"title":j.task.title,"estimate_min":j.task.estimate_min,
            "waiting":!j.links.is_empty()&&!j.ai_wait,"ready_at":j.release.filter(|m|*m<1440).map(clock)})
        })
        .collect();
    assumptions.sort_by_key(|a| a["id"].as_str().unwrap_or_default().to_owned());
    let cal = calendar::view(store, &r.date)?;
    let meetings: Vec<_> = ["busy", "events"]
        .into_iter()
        .flat_map(|key| cal[key].as_array().into_iter().flatten())
        .map(|b| json!({"start":b["start"],"end":b["end"]}))
        .collect();
    let mut altered = false;
    let mut seen = BTreeSet::new();
    for edit in &r.overrides {
        ensure!(
            r.pause.as_ref().is_none_or(|p| p.task_id != edit.task_id),
            "中断する仕事の残り時間は中断欄だけで指定してください"
        );
        ensure!(
            !day.template.booked_ids.contains(&edit.task_id),
            "確定済みの時間枠は仮条件で変更できません"
        );
        ensure!(
            seen.insert(&edit.task_id),
            "同じ作業の仮条件は1件ずつ指定してください"
        );
        let job = day
            .jobs
            .iter_mut()
            .find(|j| j.task.id == edit.task_id && j.cutoff.is_some())
            .context("試算対象の仕事が変わりました。再読み込みしてください")?;
        if let Some(m) = edit.minutes {
            ensure!(
                (1..=10080).contains(&m),
                "残り時間は1〜10080分で指定してください"
            );
            altered |= job.task.estimate_min != Some(m);
            job.task.estimate_min = Some(m);
        }
        if let Some(ref s) = edit.ready_at {
            ensure!(
                !job.links.is_empty() && !job.ai_wait,
                "回答待ちの仕事だけ受領時刻を仮定できます"
            );
            let m = minute(s)?;
            altered |= job.release != Some(m);
            job.release = Some(m);
        }
    }
    if r.pause.is_some() || !r.overrides.is_empty() {
        day.rerank(store)?;
    }
    day.prioritize();
    let base = day.plan()?;
    let baseline_late = late(&base);
    let closed = store
        .get_day(&r.date)?
        .is_some_and(|d| d.closed_at.is_some());
    let mut warnings = vec![];
    if !day.reliable() {
        warnings.push("勤務枠と予定を確認してください。");
    }
    if !base.unestimated.is_empty() {
        warnings.push("残り時間が未入力の仕事があります。");
    }
    if base.deadlines.iter().any(|d| d.status == "unknown") {
        warnings.push("未判定の提出があります。受領見込みと残り作業を確認してください。");
    }
    if base.deadlines.iter().any(|d| d.status == "verify") {
        warnings.push("作業の未登録や未確認の提出があります。実際に提出したか確認してください。");
    }
    if closed {
        warnings.push("この日は終了しています。");
    }
    if altered {
        warnings.push("仮条件での試算です。登録前に台帳の条件に戻してください。");
    }
    if start < minute(&base.start)?
        && day.date == now.date()
        && start < crate::capacity::ceil_min(now.time())
    {
        warnings.push("指定した開始時刻を過ぎています。開始を現在時刻以降にしてください。");
    }
    if !base.overflow.is_empty() {
        warnings.push("元の計画で勤務枠に収まらない仕事があります。時間配分を見直してください。");
    }
    warnings.extend(base.booking_alerts.iter().map(String::as_str));
    warnings.extend(base.uncertain.iter().map(String::as_str));
    let known = day.reliable() && !missing(&base);
    let mut options = vec![];
    let mut recommended = "decline";
    for (key, a, m) in [
        ("decline", start, 0),
        ("full", start, r.full_min),
        ("brief", start, r.brief_min),
        ("later", later, r.full_min),
    ] {
        let b = a + m;
        let slot = if m == 0 {
            Some(base.clone())
        } else {
            trial(&day, a, m)?
        };
        let mut reason = None;
        if slot.is_none() {
            reason = Some("会議・確定枠と重なるか、勤務時間外です");
        } else if a == start && b > by {
            reason = Some("希望時刻までに終わりません");
        }
        let plan = slot.as_ref().unwrap_or(&base);
        let risk = late(plan) || missing(plan) || !known;
        let safe = reason.is_none() && !risk && m > 0;
        if safe && recommended == "decline" {
            recommended = key;
        }
        let start_time = (m > 0).then(|| clock(a));
        let end_time = (m > 0 && b < 1440).then(|| clock(b));
        let lost: Vec<_> = plan
            .overflow
            .iter()
            .filter(|id| !base.overflow.contains(id))
            .filter_map(|id| {
                day.jobs
                    .iter()
                    .find(|j| &j.task.id == id)
                    .map(|j| &j.task.title)
            })
            .collect();
        options.push(
            json!({"choice":key,"start":start_time,"end":end_time,"minutes":m,
            "deadlines":if slot.is_some(){&plan.deadlines[..]}else{&[]},
            "affected":differences(&base,plan),"displaced":lost,
            "draft":reply(&title,key,b,risk||reason.is_some()||altered||closed),"risk":risk,"reason":reason,
            "can_apply":reason.is_none() && m>0 && !altered && day.reliable() && !closed,
            "safe":safe}),
        );
    }
    // Search in whole minutes, including slot boundaries. Feasibility can
    // jump at a meeting, so do not approximate it from total free minutes.
    let (mut max_safe, mut earliest) = (None, None);
    if known && !baseline_late {
        for m in (1..=r.full_min.min(by - start)).rev() {
            if trial(&day, start, m)?.is_some_and(|p| !late(&p) && !missing(&p)) {
                max_safe = Some(m);
                break;
            }
        }
        for &(l, h) in &day.free {
            for a in l.max(start)..=h - r.full_min {
                if trial(&day, a, r.full_min)?.is_some_and(|p| !late(&p) && !missing(&p)) {
                    earliest = Some(clock(a));
                    break;
                }
            }
            if earliest.is_some() {
                break;
            }
        }
    }
    let advice = if base
        .deadlines
        .iter()
        .any(|d| matches!(d.status.as_str(), "late" | "buffer"))
    {
        "元の計画にも遅れか不足があります。提出先への相談を先にしてください。"
    } else if baseline_late {
        "今の仕事と確保済みの時間を見直してから回答してください。"
    } else if !known {
        "見通しを確定するため、不足している情報を確認してください。"
    } else {
        match recommended {
            "full" => "全件を引き受けても既存の期限を守れる見込みです。",
            "brief" => "要点に絞ると既存の期限を守れる見込みです。",
            "later" => "開始時刻をずらす案を相談してください。",
            _ => "今の条件では辞退するか、別の時間を相談してください。",
        }
    };
    let source = store.plan_revision(&r.date)?;
    let revision = super::fingerprint(&json!([source, v["request"], day.free, options]));
    Ok(
        json!({"revision":revision,"title":title,"baseline_late":baseline_late,"options":options,
        "recommended":recommended,"recommendation":advice,"max_safe_min":max_safe,"earliest_safe":earliest,
        "assumptions":assumptions,"calendar":{"end":cal["end"],"status":cal["status"],"meetings":meetings},
        "warnings":warnings,"source_revision":source}),
    )
}

pub(super) fn accept(store: &Store, v: &Value) -> Result<Value> {
    let shown = compare(store, v)?;
    ensure!(
        text(v, "revision")? == shown["revision"],
        "予定・約束・入力条件が変わりました。再試算してください"
    );
    let choice = text(v, "choice")?;
    let pick = shown["options"]
        .as_array()
        .context("案がありません")?
        .iter()
        .find(|o| o["choice"] == choice)
        .context("選択した案が見つかりません")?;
    ensure!(
        pick["can_apply"] == true,
        "この案は登録できません。予定と条件を確認してください"
    );
    ensure!(
        pick["risk"] != true || v["acknowledge_risk"] == true,
        "提出への影響と未確認事項を確認してください"
    );
    let req = &v["request"];
    let date = text(req, "date")?;
    util::parse_date(date)?;
    let m = integer(pick, "minutes", 1, 1440)?;
    let title = if choice == "brief" {
        format!("{}（要点のみ）", text(&shown, "title")?)
    } else {
        text(&shown, "title")?.to_string()
    };
    let due = optional(req, "due")?.unwrap_or(date);
    let t = if let Some(id) = req["candidate_id"].as_str() {
        let t = store.accept_candidate_silent(id, Some(date))?;
        store.connection().execute(
            "UPDATE tasks SET title=?1,due=?2,estimate_min=?3 WHERE id=?4",
            params![title, due, m, t.id],
        )?;
        exact_task(store, &t.id)?
    } else {
        store.add_task(&title, Some(due), Some(m), "manual", None, Some(date))?
    };
    if let Some(id) = optional(req, "delivery_id")? {
        let d = find(store, "delivery", id)?.context("提出を再表示してください")?;
        delivery::attach(store, d, &t, "依頼の影響を確認して選択")?;
    }
    let booking = save(
        store,
        "booking",
        "accept",
        json!({"id":t.id,"date":date,"start":pick["start"],"end":pick["end"],
        "request":req,"choice":choice,"affected":pick["affected"],"title":title,"draft":pick["draft"]}),
        Some(text(&shown, "recommendation")?),
        Some(text(v, "revision")?),
    )?;
    let note = resume::pause(store, v, &t)?;
    Ok(json!({"task":t,"booking":booking,"resume":note,"sent":false}))
}
