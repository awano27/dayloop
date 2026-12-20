//! Synthetic sessions exercise personal confirmation, not just elapsed time.
mod work_support;
use chrono::{Duration, Local};
use dayloop::{model::State, store::Store};
use serde_json::{json, Value};
use work_support::*;

fn period() -> String {
    (Local::now().date_naive() - Duration::days(1)).to_string()
}
fn complete(h: &Home, s: &Store, n: i64, estimate: i64, duration: i64) -> String {
    let d = period();
    let id = task(s, &format!("見積の確認{n}"), estimate, &d);
    s.start(&id, None).unwrap();
    if estimate > 0 {
        s.adjust_estimate(&id, 2, Some(estimate), "in_progress")
            .unwrap();
    }
    s.transition(&id, State::Done, None, None).unwrap();
    let a = Local::now()
        .date_naive()
        .pred_opt()
        .unwrap()
        .and_hms_opt((n + 6) as u32, 0, 0)
        .unwrap()
        .and_local_timezone(Local)
        .single()
        .unwrap();
    let b = a + Duration::minutes(duration);
    let db = h.sql();
    db.execute(
        "UPDATE work_intervals SET started_at=?1,ended_at=?2 WHERE task_id=?3",
        rusqlite::params![a.to_rfc3339(), b.to_rfc3339(), id],
    )
    .unwrap();
    db.execute(
        "UPDATE tasks SET created_at=?1,closed_at=?2 WHERE id=?3",
        rusqlite::params![a.to_rfc3339(), b.to_rfc3339(), id],
    )
    .unwrap();
    id
}
fn view(s: &Store) -> Value {
    call(s, "work_insights", json!({"date":period()}))
}
fn review(id: &str, rev: i64, min: i64) -> Value {
    confirmed(
        json!({"action":"confirm","id":id,"expected_revision":rev,"actual_min":min,"evidence":"休憩と会議を差し引いた"}),
    )
}
fn policy(v: &Value, action: &str, m: Option<i64>) -> Value {
    confirmed(
        json!({"date":v["date"],"action":action,"revision":v["suggestion"]["revision"],
        "expected_revision":v["policy"]["revision"],"minutes":m,"reason":"通常の照合時間を見込む"}),
    )
}
#[test]
fn a_personal_correction_is_bound_to_measured_minutes_and_does_not_overwrite_the_plan() {
    let h = Home::new();
    let s = h.open();
    let id = complete(&h, &s, 1, 20, 35);
    let v = view(&s);
    assert_eq!(v["days"], 28);
    assert_eq!(v["stats"]["comparable"], 0);
    assert_eq!(v["samples"][0]["estimate_min"], 20);
    assert_eq!(v["samples"][0]["status"], "pending");
    assert!(v["samples"][0]["actual_min"].is_null());
    for m in [0, 36] {
        reject(&s, "work_time_review", review(&id, 0, m));
    }
    let mut unconfirmed = review(&id, 0, 30);
    unconfirmed["confirmed"] = json!(false);
    reject(&s, "work_time_review", unconfirmed);
    let args = review(&id, 0, 30);
    let r = call(&s, "work_time_review", args.clone());
    assert_eq!(r["sample"]["delta_min"], 10);
    assert_eq!(call(&s, "work_time_review", args), r);
    reject(&s, "work_time_review", review(&id, 0, 29));
    call(&s, "work_time_review", review(&id, 1, 28));
    assert_eq!(view(&s)["stats"]["median_delta_min"], 8);
    write(
        &s,
        "work_time_review",
        json!({"id":id,"action":"exclude","expected_revision":2,"evidence":"別の会議もあった"}),
    );
    let v = view(&s);
    assert_eq!(v["stats"]["excluded"], 1);
    assert!(v["stats"]["median_delta_min"].is_null());
    assert_eq!(s.get_task(&id).unwrap().estimate_min, Some(2));
}
#[test]
fn small_or_unverified_samples_cannot_enable_an_allowance_and_only_the_shown_revision_is_accepted()
{
    let h = Home::new();
    let s = h.open();
    let mut ids = vec![];
    for (i, m) in [19, 24, 27, 27, 50].into_iter().enumerate() {
        let id = complete(&h, &s, i as i64, 20, m);
        ids.push(id.clone());
        if i < 4 {
            call(&s, "work_time_review", review(&id, 0, m));
        }
    }
    let a = view(&s);
    assert_eq!(a["stats"]["comparable"], 4);
    assert!(a["suggestion"]["minutes"].is_null());
    reject(&s, "work_allowance", policy(&a, "edit", Some(5)));
    call(&s, "work_time_review", review(&ids[4], 0, 50));
    let b = view(&s);
    assert_eq!(b["suggestion"]["minutes"], 7, "{b}");
    assert_eq!(b["policy"]["enabled"], false);
    reject(&s, "work_allowance", policy(&b, "adopt", Some(8)));
    let stale = policy(&b, "adopt", Some(7));
    call(&h.open(), "work_time_review", review(&ids[4], 1, 48));
    reject(&s, "work_allowance", stale);
    let input = policy(&view(&s), "adopt", Some(7));
    let adopted = call(&s, "work_allowance", input.clone());
    assert_eq!(adopted["policy"]["minutes"], 7);
    assert_eq!(call(&s, "work_allowance", input), adopted);
    let shown = view(&s);
    let changed = call(&s, "work_allowance", policy(&shown, "edit", Some(10)));
    assert_eq!(changed["policy"]["minutes"], 10);
    reject(&s, "work_allowance", policy(&shown, "stop", None));
    let stopped = call(&s, "work_allowance", policy(&view(&s), "stop", None));
    assert_eq!(stopped["policy"]["enabled"], false);
    assert_eq!(
        call(&h.open(), "work_timing", json!({}))["policy"],
        stopped["policy"]
    );
    for id in ids {
        assert_eq!(s.get_task(&id).unwrap().estimate_min, Some(2));
    }
}
#[test]
fn a_missing_endpoint_or_unestimated_sample_never_contributes_to_an_estimate() {
    let h = Home::new();
    let s = h.open();
    let id = complete(&h, &s, 1, 0, 20);
    call(&s, "work_time_review", review(&id, 0, 20));
    let missing = task(&s, "着手記録なし", 20, &period());
    s.transition(&missing, State::Done, None, None).unwrap();
    reject(&s, "work_time_review", review(&missing, 0, 20));
    let v = call(&s, "work_insights", json!({}));
    assert_eq!(v["stats"]["missing"], 1);
    assert_eq!(v["stats"]["comparable"], 0);
    assert_eq!(v["stats"]["confirmed"], 1);
}
#[test]
fn a_successor_uses_the_first_estimate_and_only_the_two_work_intervals() {
    let h = Home::new();
    let s = h.open();
    let t = task(&s, "資料準備", 45, DAY);
    s.start(&t, None).unwrap();
    let c = s.carry_over(&t, "no_time", "2099-01-06", None).unwrap();
    s.adjust_estimate(&c.id, 15, Some(45), "planned").unwrap();
    s.start(&c.id, None).unwrap();
    s.transition(&c.id, State::Done, None, None).unwrap();
    let db = h.sql();
    let last = Local::now().date_naive().pred_opt().unwrap();
    for (id, date, m) in [(&t, last.pred_opt().unwrap(), 30), (&c.id, last, 20)] {
        let a = date
            .and_hms_opt(10, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .single()
            .unwrap();
        let b = a + Duration::minutes(m);
        db.execute(
            "UPDATE work_intervals SET started_at=?1,ended_at=?2 WHERE task_id=?3",
            rusqlite::params![a.to_rfc3339(), b.to_rfc3339(), id],
        )
        .unwrap();
        db.execute(
            "UPDATE tasks SET created_at=?1,closed_at=?2 WHERE id=?3",
            rusqlite::params![a.to_rfc3339(), b.to_rfc3339(), id],
        )
        .unwrap();
    }
    let result = call(&s, "work_time_review", review(&c.id, 0, 50));
    assert_eq!(result["sample"]["estimate_min"], 45);
    assert_eq!(result["sample"]["delta_min"], 5);
    assert_eq!(result["sample"]["intervals"].as_array().unwrap().len(), 2);
    assert_eq!(view(&s)["stats"]["completed"], 1);
}

#[test]
fn a_repeat_start_does_not_claim_to_restart_a_paused_clock_or_steal_another_clock() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "作業A", 10, DAY);
    let b = task(&s, "作業B", 10, DAY);
    s.start(&a, None).unwrap();
    let before = call(&s, "work_timing", json!({}));
    s.start(&a, None).unwrap();
    assert_eq!(before, call(&s, "work_timing", json!({})));
    s.start(&b, None).unwrap();
    reject(&s, "start_task", json!({"id":a}));
    assert_eq!(call(&s, "work_timing", json!({}))["running"]["task_id"], b);
}

#[test]
fn a_failed_time_review_rolls_back_snapshot_and_operation_receipt() {
    let h = Home::new();
    let s = h.open();
    let t = complete(&h, &s, 0, 15, 20);
    let db = h.sql();
    db.execute_batch(
        "CREATE TRIGGER fail_review BEFORE INSERT ON work_changes WHEN NEW.kind='actual'
        BEGIN SELECT RAISE(ABORT,'test'); END;",
    )
    .unwrap();
    let args = review(&t, 0, 20);
    reject(&s, "work_time_review", args.clone());
    assert_eq!(view(&s)["samples"][0]["status"], "pending");
    let n: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM work_operations WHERE op_id=?1",
            [args["op_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}
