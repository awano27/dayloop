//! Timer and task state must agree across CLI/MCP operations and restarts.
//! Only the task and interval timestamps of the test ledger are shifted;
//! the system clock and external calendars are never touched.
mod work_support;
use chrono::{Local, Utc};
use dayloop::{model::State, store::Store};
use rusqlite::params;
use serde_json::{json, Value};
use work_support::*;

fn timing(s: &Store) -> Value {
    let v = call(s, "work_timing", json!({}));
    assert!(v["revision"].is_i64(), "{v}");
    v
}
fn args(s: &Store, id: &str, action: &str) -> Value {
    confirmed(json!({"id":id,"action":action,"expected_revision":timing(s)["revision"]}))
}
fn clock(s: &Store, id: &str, action: &str) {
    call(s, "work_clock", args(s, id, action));
}
fn start(s: &Store, id: &str) {
    call(s, "start_task", json!({"id":id}));
    let t = timing(s);
    assert_eq!(t["running"]["task_id"], id, "{t}");
    assert!(t["running"]["start"].is_string());
}
fn finish(s: &Store, id: &str) {
    call(s, "finish_task", json!({"id":id}));
}
fn intervals(h: &Home, id: &str) -> i64 {
    h.sql()
        .query_row(
            "SELECT COUNT(*) FROM work_intervals WHERE task_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}
fn sample<'a>(v: &'a Value, id: &str) -> &'a Value {
    v["samples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["task_id"] == id)
        .unwrap_or_else(|| panic!("missing sample for {id}: {v}"))
}
fn missing(v: &Value, id: &str) {
    let r = sample(v, id);
    assert_eq!(r["status"], "missing", "{r}");
    assert!(
        r["measured_min"].is_null() && r["actual_min"].is_null(),
        "{r}"
    );
    assert!(r["reason"].as_str().is_some_and(|s| !s.is_empty()), "{r}");
}

// Preserve the actual stop kinds and the estimates observed by the production
// entry points. Move the event instants together to a fixed local workday so
// these cases are independent of the test runner's time of day.
fn replay(h: &Home, id: &str, spans: &[(String, String)], closed: &str) {
    let db = h.sql();
    let mut query = db
        .prepare("SELECT seq FROM work_intervals WHERE task_id=?1 ORDER BY seq")
        .unwrap();
    let ids = query
        .query_map([id], |r| r.get::<_, i64>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(ids.len(), spans.len());
    for (seq, (a, b)) in ids.iter().zip(spans) {
        assert_eq!(
            db.execute(
                "UPDATE work_intervals SET started_at=?1,ended_at=?2 WHERE seq=?3",
                params![a, b, seq]
            )
            .unwrap(),
            1
        );
    }
    assert_eq!(
        db.execute(
            "UPDATE tasks SET created_at=?1, closed_at=?2 WHERE id=?3",
            params![spans[0].0, closed, id]
        )
        .unwrap(),
        1
    );
}
fn yesterday() -> String {
    Local::now().date_naive().pred_opt().unwrap().to_string()
}

#[test]
fn only_work_before_and_after_the_reply_is_measured() {
    let h = Home::new();
    let s = h.open();
    let d = yesterday();
    let id = task(&s, "顧客への返答を準備", 45, &d);
    start(&s, &id);
    let c = wait(&s, &id, None);
    assert!(timing(&s)["running"].is_null());
    reject(&s, "work_clock", args(&s, &id, "start"));
    write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "received_items":["納期"],"occurred_at":Utc::now().to_rfc3339(),"evidence":"先方に確認"}),
    );
    assert!(
        timing(&s)["running"].is_null(),
        "a reply is not evidence of work"
    );
    s.adjust_estimate(&id, 20, Some(45), "in_progress").unwrap();
    clock(&s, &id, "start");
    finish(&s, &id);
    assert!(timing(&s)["running"].is_null());
    replay(
        &h,
        &id,
        &[
            (at(&d, "09:00"), at(&d, "09:10")),
            (at(&d, "10:40"), at(&d, "11:00")),
        ],
        &at(&d, "11:00"),
    );
    let v = call(&s, "work_insights", json!({}));
    let r = sample(&v, &id);
    assert_eq!(r["intervals"].as_array().unwrap().len(), 2);
    assert_eq!(
        r["estimate_min"], 45,
        "changing remaining work must not change the initial estimate"
    );
    assert_eq!(r["measured_min"], 30, "90 minutes waiting: {r}");
    assert_eq!(r["status"], "pending");
    assert!(
        r["actual_min"].is_null(),
        "measurement still requires human review"
    );
}

#[test]
fn stale_pause_cannot_stop_another_session_and_replay_cannot_restart_it() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "金額を確認", 25, DAY);
    let b = task(&s, "金額を確認", 25, DAY);
    reject(&s, "work_clock", args(&s, &a, "start"));
    start(&s, &a);
    let stale = args(&s, &a, "pause");
    let other = h.open();
    start(&other, &b);
    reject(&s, "work_clock", stale);
    assert_eq!(timing(&s)["running"]["task_id"], b);
    let pause = args(&s, &b, "pause");
    let older_revision = args(&other, &b, "pause");
    let mut cancel = pause.clone();
    cancel["confirmed"] = json!(false);
    reject(&s, "work_clock", cancel);
    let saved = call(&s, "work_clock", pause.clone());
    assert!(timing(&s)["running"].is_null());
    let resume = args(&s, &b, "start");
    let reopened = call(&s, "work_clock", resume.clone());
    reject(&other, "work_clock", older_revision);
    let mut changed = pause.clone();
    changed["expected_revision"] = timing(&other)["revision"].clone();
    reject(&other, "work_clock", changed);
    assert_eq!(call(&other, "work_clock", pause), saved);
    assert_eq!(timing(&other)["running"]["task_id"], b);
    finish(&s, &b);
    assert_eq!(call(&other, "work_clock", resume), reopened);
    assert!(timing(&other)["running"].is_null());
    assert_eq!((intervals(&h, &a), intervals(&h, &b)), (1, 2));
    assert_eq!(
        h.sql()
            .query_row(
                "SELECT COUNT(*) FROM work_intervals WHERE ended_at IS NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn a_wait_only_stops_the_work_that_needs_the_missing_item() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "金額を確認", 25, DAY);
    let b = task(&s, "金額を確認", 25, DAY);
    start(&s, &a);
    let prior = timing(&s);
    wait(&s, &b, None);
    assert_eq!(timing(&s)["revision"], prior["revision"]);
    assert_eq!(timing(&s)["running"], prior["running"]);
    let c = call(
        &s,
        "commitment_register",
        json!({"op_id":uid(),"request":"金額と納期の確認",
        "counterparty":"調達","source":"manual","evidence":"打合せ","next_check":at(DAY,"16:00"),
        "requirements":[{"name":"金額","task_ids":[a]},{"name":"納期","task_ids":[a]}]}),
    )["commitment"]
        .clone();
    assert!(timing(&s)["running"].is_null());
    let partial = write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "received_items":["金額"],"occurred_at":Utc::now().to_rfc3339(),"evidence":"金額のみ回答"}),
    );
    assert_eq!(partial["commitment"]["status"], "waiting");
    reject(&s, "work_clock", args(&s, &a, "start"));
    assert!(timing(&s)["running"].is_null());
    assert_eq!(intervals(&h, &a), 1);
}

#[test]
fn dependency_and_carry_end_the_timer_without_starting_another_one() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "結果を連絡", 15, DAY);
    let pre = task(&s, "集計", 15, DAY);
    start(&s, &a);
    write(
        &s,
        "work_dependency",
        json!({"task_id":a,"expected_revision":0,
        "predecessor_ids":[pre],"continuous":true,"evidence":"先に集計が必要"}),
    );
    assert!(timing(&s)["running"].is_null());
    reject(&s, "work_clock", args(&s, &a, "start"));
    finish(&s, &pre);
    assert!(timing(&s)["running"].is_null());
    clock(&s, &a, "start");
    let child = s.carry_over(&a, "no_time", "2099-01-06", None).unwrap();
    assert!(timing(&s)["running"].is_null());
    assert_eq!(intervals(&h, &child.id), 0);
    assert_eq!(intervals(&h, &a), 2);
}

#[test]
fn accepting_an_interruption_closes_the_interval_and_resume_opens_one_after_restart() {
    let h = Home::new();
    let s = h.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let id = task(&s, "原稿を作る", 45, DAY);
    start(&s, &id);
    let request = json!({"date":DAY,"title":"追加レビュー","start":"15:00",
        "requested_by":"16:00","full_min":30,"brief_min":15,"later":"16:30",
        "pause":{"task_id":id,"remaining_min":20}});
    let v = call(&s, "work_compare", json!({"request":request}));
    assert_eq!(timing(&s)["running"]["task_id"], id);
    let accepted = write(
        &s,
        "work_accept",
        json!({"request":request,"revision":v["revision"],
        "choice":"full","resume_note":{"next_step":"第2章から"}}),
    );
    assert!(timing(&s)["running"].is_null());
    reject(&s, "work_clock", args(&s, &id, "start"));
    let review = accepted["task"]["id"].as_str().unwrap();
    start(&s, review);
    finish(&s, review);
    drop(s);
    let reopened = h.open();
    assert!(timing(&reopened)["running"].is_null());
    let pending = call(&reopened, "work_resumes", json!({}));
    let args = confirmed(json!({"id":id,"expected_revision":pending["items"][0]["revision"]}));
    let result = call(&reopened, "work_resume", args.clone());
    assert_eq!(call(&reopened, "work_resume", args), result);
    assert_eq!(timing(&reopened)["running"]["task_id"], id);
    assert_eq!((intervals(&h, &id), intervals(&h, review)), (2, 1));
}

#[test]
fn no_start_or_no_final_interval_is_missing_even_if_the_person_marks_done() {
    let h = Home::new();
    let s = h.open();
    let d = yesterday();
    let a = task(&s, "過去の仕事", 15, &d);
    finish(&s, &a);
    let b = task(&s, "途中で休憩", 25, &d);
    start(&s, &b);
    clock(&s, &b, "pause");
    finish(&s, &b);
    replay(
        &h,
        &b,
        &[(at(&d, "09:00"), at(&d, "09:10"))],
        &at(&d, "10:30"),
    );
    let v = call(&s, "work_insights", json!({}));
    missing(&v, &a);
    missing(&v, &b);
}

#[test]
fn overnight_and_overlapping_intervals_do_not_become_personal_baselines() {
    let h = Home::new();
    let s = h.open();
    let d = yesterday();
    let earlier = dayloop::util::parse_date(&d)
        .unwrap()
        .pred_opt()
        .unwrap()
        .to_string();
    let mut jobs = vec![];
    for (day, begin, end) in [
        (&earlier, "23:50", "00:20"),
        (&d, "09:00", "09:30"),
        (&d, "09:10", "09:45"),
    ] {
        let id = task(&s, "照合", 30, &d);
        start(&s, &id);
        finish(&s, &id);
        replay(&h, &id, &[(at(day, begin), at(&d, end))], &at(&d, end));
        jobs.push(id);
    }
    let v = call(&s, "work_insights", json!({}));
    for id in jobs {
        missing(&v, &id);
    }
}

#[test]
fn consecutive_jobs_may_share_a_boundary_but_not_a_minute() {
    let h = Home::new();
    let s = h.open();
    let d = yesterday();
    let a = task(&s, "確認", 20, &d);
    let b = task(&s, "再確認", 30, &d);
    for (id, begin, end) in [(&a, "09:00", "09:20"), (&b, "09:20", "09:50")] {
        start(&s, id);
        finish(&s, id);
        replay(&h, id, &[(at(&d, begin), at(&d, end))], &at(&d, end));
    }
    let v = call(&s, "work_insights", json!({}));
    assert_eq!(sample(&v, &a)["measured_min"], 20);
    assert_eq!(sample(&v, &b)["measured_min"], 30);
}

#[test]
fn a_failed_clock_switch_rolls_back_the_task_and_the_previous_interval() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "既存作業", 15, DAY);
    let b = task(&s, "追加作業", 25, DAY);
    start(&s, &a);
    let before = timing(&s);
    h.sql()
        .execute_batch(
            "CREATE TRIGGER refuse_interval BEFORE INSERT ON work_intervals
      BEGIN SELECT RAISE(ABORT,'synthetic interval failure'); END;",
        )
        .unwrap();
    reject(&s, "start_task", json!({"id":b}));
    assert_eq!(timing(&s)["running"]["start"], before["running"]["start"]);
    assert_eq!(timing(&s)["revision"], before["revision"]);
    assert_eq!(s.get_task(&b).unwrap().state, State::Planned);
    assert_eq!((intervals(&h, &a), intervals(&h, &b)), (1, 0));
}
