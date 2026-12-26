//! An explicitly launched, synthetic local session. Never touch the normal
//! data directory, even when the user already has a configured instance.
use crate::{commitment, dashboard, followup, model::State, paths, store::Store, work};
use anyhow::{Context, Result};
use chrono::{Local, NaiveDateTime};
use serde_json::json;

pub fn active() -> bool {
    paths::data_dir().join(".demo").is_file()
}

/// Freeze just the planning clock in the isolated exercise. The scheduler and
/// all registration/confirmation paths are the same as those of a real day.
pub fn planning_now() -> NaiveDateTime {
    let now = Local::now().naive_local();
    if active() {
        now.date().and_hms_opt(15, 0, 0).expect("valid local clock")
    } else {
        now
    }
}

/// Only prospective checks use the exercise clock. Intake ordering,
/// acknowledgements and audit history always use the actual event time.
pub(crate) fn planning_instant() -> Result<chrono::DateTime<chrono::Utc>> {
    if !active() {
        return Ok(chrono::Utc::now());
    }
    Ok(planning_now()
        .and_local_timezone(Local)
        .single()
        .context("デモ時刻を確認できません")?
        .with_timezone(&chrono::Utc))
}

pub fn run(no_open: bool) -> Result<()> {
    // This entrypoint is reached before starting any threads or opening the store.
    let store = open_sample()?;
    dashboard::run(&store, no_open)
}

fn open_sample() -> Result<Store> {
    let dir = std::env::temp_dir().join(format!("dayloop-demo-{}", ulid::Ulid::new()));
    std::fs::create_dir(&dir)?;
    std::env::set_var("DAYLOOP_HOME", &dir);
    // The normal path resolver may fall back if a path is not valid Unicode.
    anyhow::ensure!(paths::data_dir() == dir, "デモ用の保存先を確保できません");
    std::fs::write(dir.join(".demo"), "Dayloop sample data")?;
    let store = Store::open()?;
    store.write_atomic(|| seed(&store))?;
    Ok(store)
}

fn seed(store: &Store) -> Result<()> {
    let today = planning_now().date();
    let date = today.to_string();
    let at = |hour, minute| -> Result<String> {
        Ok(today
            .and_hms_opt(hour, minute, 0)
            .context("デモの時刻を確認できません")?
            .and_local_timezone(Local)
            .single()
            .context("デモの日時を現地時刻に変換できません")?
            .to_rfc3339())
    };
    work::dispatch(
        store,
        "work_day",
        &json!({
            "op_id":"sample-calendar","confirmed":true,"expected_revision":0,"date":date,
            "start":"09:00","end":"18:00","off":false,
            "busy":[{"start":"16:00","end":"16:30","subject":"プロジェクト定例"}]
        }),
    )?;
    let task = |name: &str, minutes: i64, reference: &str, due: Option<&str>| {
        store.add_task(
            name,
            due,
            Some(minutes),
            "sample",
            Some(reference),
            Some(&date),
        )
    };
    let comparison = task("金額を比較する", 15, "sample:compare", Some(&date))?;
    let proposal = task("提案書を作成して提出", 45, "sample:proposal", Some(&date))?;
    let request = commitment::dispatch(
        store,
        "commitment_register",
        &json!({
            "op_id":"sample-terms","request":"金額と納期","counterparty":"仕入先",
            "source":"sample","source_ref":"sample:terms","evidence":"A社向け提案書の条件を依頼",
            "next_check":at(15,5)?,"reply_due":at(15,15)?,
            "requirements":[
                {"name":"金額","task_ids":[comparison.id,proposal.id]},
                {"name":"納期","task_ids":[proposal.id]}
            ]
        }),
    )?["commitment"]
        .clone();
    work::dispatch(
        store,
        "work_delivery",
        &json!({
            "op_id":"sample-delivery","confirmed":true,"expected_revision":0,
            "project_name":"A社 更新提案","recipient":"A社","artifact":"提案書",
            "deadline":at(17,0)?,"buffer_min":0,"continuous":true,
            "source":"sample","source_ref":"sample:meeting","evidence":"定例会で17時までの提出を合意",
            "task_ids":[comparison.id,proposal.id],"commitment_ids":[request["id"]]
        }),
    )?;
    // Record an actual partial receipt. Use the real event clock so the next
    // manual reply has a newer timestamp even when the demo starts at 08:00.
    followup::record_reply(
        store,
        &json!({
            "op_id":"sample-price","confirmed":true,"expected_revision":request["revision"],
            "commitment_id":request["id"],"received_items":["金額"],
            "occurred_at":Local::now().to_rfc3339(),"evidence":"仕入先の返答で金額を確認。納期は確認中"
        }),
    )?;
    store.transition(&comparison.id, State::Done, None, Some("金額の比較を完了"))?;
    let waiting = task("見積書を確認する", 20, "sample:estimate", None)?;
    let done = task("会議の資料を準備する", 15, "sample:prep", None)?;
    store.transition(&done.id, State::Done, None, Some("会議資料を確認"))?;
    commitment::dispatch(
        store,
        "commitment_register",
        &json!({
            "op_id":"sample-wait","request":"見積書の回答","counterparty":"サンプル商事",
            "source":"sample","next_check":at(15,45)?,
            "evidence":"デモ用の依頼","blocked_task_ids":[waiting.id],"related_task_ids":[waiting.id]
        }),
    )?;
    store.add_candidate(
        "今日16時までに仕様書の変更点をレビューする 30分",
        "sample",
        Some("sample:review"),
    )?;
    Ok(())
}

#[cfg(test)]
#[test]
fn demo_starts_with_only_delivery_date_missing_and_compares_without_accepting() -> Result<()> {
    struct RestoreHome(Option<std::ffi::OsString>);
    impl Drop for RestoreHome {
        fn drop(&mut self) {
            match &self.0 {
                Some(path) => std::env::set_var("DAYLOOP_HOME", path),
                None => std::env::remove_var("DAYLOOP_HOME"),
            }
        }
    }
    let _lock = paths::TEST_HOME.lock().unwrap_or_else(|e| e.into_inner());
    let _restore = RestoreHome(std::env::var_os("DAYLOOP_HOME"));
    let store = open_sample()?;
    let now = planning_now();
    assert_eq!(now.format("%H:%M").to_string(), "15:00");
    let tasks = store.active_tasks()?;
    assert_eq!(tasks.len(), 2);
    let proposal = tasks
        .iter()
        .find(|t| t.source_ref.as_deref() == Some("sample:proposal"))
        .unwrap();
    let waits = commitment::blockers(&store)?;
    assert_eq!(waits.len(), 2);
    assert_eq!(waits[&proposal.id][0]["missing_items"], json!(["納期"]));
    let inbox = store.open_candidates()?;
    assert_eq!(inbox.len(), 1);
    let compare = work::dispatch(
        &store,
        "work_compare",
        &json!({"request":{
            "candidate_id":inbox[0].id, "date":now.date().to_string(),
            "start":"15:00","requested_by":"16:00","full_min":30,"brief_min":15,"later":"16:30"
        }}),
    )?;
    assert_eq!(compare["recommended"], "brief", "{compare}");
    assert_eq!(compare["max_safe_min"], 15);
    let options = compare["options"].as_array().unwrap();
    let pick = |key: &str| options.iter().find(|v| v["choice"] == key).unwrap();
    assert_eq!(pick("full")["deadlines"][0]["finish"], "17:15");
    assert_eq!(pick("full")["deadlines"][0]["late_min"], 15);
    assert_eq!(pick("brief")["deadlines"][0]["finish"], "16:00");
    assert_eq!(pick("later")["deadlines"][0]["finish"], "16:00");
    assert_eq!(pick("later")["end"], "17:00");
    assert_eq!(store.open_candidates()?.len(), 1);
    assert_eq!(store.active_tasks()?.len(), 2);
    Ok(())
}
