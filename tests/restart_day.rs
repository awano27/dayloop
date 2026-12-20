//! Returning after an absence and confirming today's intentions are distinct
//! from resolving prior work, completing a task, or closing a journal.
mod work_support;
use dayloop::{
    engine,
    model::{Event, State},
    store::Store,
};
use serde_json::{json, Value};
use work_support::*;

fn brief(s: &Store) -> Value {
    call(s, "work_brief", json!({"date": DAY}))
}

fn answer(s: &Store, id: &str) -> Value {
    let summary = brief(s);
    let check = &summary["brief"]["checks"][id];
    assert_eq!(check["answered"], false, "{summary}");
    assert!(check["revision"].as_str().is_some_and(|r| !r.is_empty()));
    let view = engine::check_view(s, DAY).unwrap();
    let q = view["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["kind"] == "check_task" && q["target_id"] == id)
        .unwrap_or_else(|| panic!("no question for {id}: {view}"));
    let option = &q["options"][0];
    assert_eq!(option["tool"], "work_check");
    assert_eq!(option["args"]["date"], DAY);
    assert_eq!(option["args"]["task_id"], id);
    assert_eq!(option["args"]["revision"], check["revision"]);
    confirmed(option["args"].clone())
}

fn asked(s: &Store, id: &str) -> bool {
    let view = engine::check_view(s, DAY).unwrap();
    view["questions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|q| q["kind"] == "check_task" && q["target_id"] == id)
}

fn data_version(reader: &rusqlite::Connection) -> i64 {
    reader
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn previewing_a_new_day_does_not_start_a_journal_or_create_unanswered_work() {
    let home = Home::new();
    let s = home.open();
    let reader = home.sql();
    let before = data_version(&reader);
    let summary = brief(&s);
    assert_eq!(summary["tasks"], json!([]));
    assert_eq!(summary["brief"]["previous"], json!([]));
    assert_eq!(summary["brief"]["checks"], json!({}));
    assert!(s.get_day(DAY).unwrap().is_none());
    assert_eq!(data_version(&reader), before);
}

#[test]
fn a_read_only_brief_and_comparison_are_available_after_several_missed_days() {
    let home = Home::new();
    let s = home.open();
    let oldest = task(&s, "連絡内容を確認", 10, "2099-01-01");
    let second = task(&s, "連絡内容を確認", 10, "2099-01-02");
    day(&s, DAY, "09:00", "18:00", meeting());
    let id = task(&s, "今日の提出準備", 30, DAY);
    let reader = home.sql();
    let before = data_version(&reader);
    let summary = brief(&s);
    assert_eq!(summary["next_task"]["id"], id);
    let previous = summary["brief"]["previous"].as_array().unwrap();
    assert_eq!(previous.len(), 2);
    for (date, id) in [("2099-01-01", &oldest), ("2099-01-02", &second)] {
        let row = previous.iter().find(|r| r["date"] == date).unwrap();
        assert_eq!(row["open"].as_array().unwrap().len(), 1);
        assert_eq!(row["open"][0]["id"], id.as_str());
    }
    let compared = call(
        &s,
        "work_compare",
        json!({"request":{
            "date":DAY,"title":"追加のレビュー","start":"15:00","requested_by":"16:00",
            "full_min":30,"brief_min":15,"later":"16:30"
        }}),
    );
    assert_eq!(compared["options"].as_array().unwrap().len(), 4);
    assert_eq!(data_version(&reader), before);
    let confirm = || s.confirm_plan(DAY, Some(&s.plan_revision(DAY).unwrap()));
    assert!(confirm().is_err());
    for (date, id) in [("2099-01-01", &oldest), ("2099-01-02", &second)] {
        assert!(!s.close_day_status(date).unwrap().closed);
        assert!(confirm().is_err());
        s.transition(id, State::Done, None, None).unwrap();
        assert!(s.close_day_status(date).unwrap().closed);
    }
    assert_eq!(brief(&s)["brief"]["previous"], json!([]));
    confirm().unwrap();
}

#[test]
fn a_midday_answer_survives_restart_without_dismissing_the_end_of_day_question() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "確認する", 20, DAY);
    let other = task(&s, "確認する", 20, DAY);
    call(&s, "work_check", answer(&s, &id));
    drop(s);
    let s = home.open();
    task(&s, "確認する", 20, "2099-01-06");
    assert_eq!(brief(&s)["brief"]["checks"][&id]["answered"], true);
    assert!(!asked(&s, &id));
    assert!(asked(&s, &other));
    let view = engine::check_view(&s, DAY).unwrap();
    assert!(view["untouched"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == id));
    assert_eq!(s.get_task(&id).unwrap().state, State::Planned);
    s.transition(&other, State::Done, None, None).unwrap();
    let status = s.close_day_status(DAY).unwrap();
    assert!(!status.closed);
    assert_eq!(status.open.len(), 1);
    assert_eq!(status.open[0].id, id);
    let closure = engine::close_view(&s, DAY).unwrap();
    assert!(closure["questions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|q| q["target_id"] == id));
}

#[test]
fn recording_a_choice_requires_the_same_work_and_the_same_preconditions() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "18:00", json!([]));
    let id = task(&s, "発注", 15, DAY);
    let shown = answer(&s, &id);
    let mut no = shown.clone();
    no["confirmed"] = json!(false);
    reject(&s, "work_check", no);
    let mut wrong_day = shown.clone();
    wrong_day["date"] = json!("2099-01-06");
    reject(&s, "work_check", wrong_day);
    let result = call(&s, "work_check", shown.clone());
    let reader = home.sql();
    let before = data_version(&reader);
    assert_eq!(call(&s, "work_check", shown.clone()), result);
    let mut conflict = shown.clone();
    conflict["revision"] = json!("different");
    reject(&s, "work_check", conflict);
    assert_eq!(data_version(&reader), before);
    let editor = home.open();
    editor
        .adjust_estimate(&id, 40, Some(15), "planned")
        .unwrap();
    let changed = answer(&s, &id);
    assert_ne!(shown["revision"], changed["revision"]);
    reject(&s, "work_check", confirmed(shown));
    call(&s, "work_check", changed.clone());
    assert!(!asked(&s, &id));
    day(&editor, DAY, "09:00", "15:00", json!([]));
    reject(&s, "work_check", confirmed(changed));
    assert!(asked(&s, &id));
}

#[test]
fn resyncing_the_same_meeting_does_not_reask_but_moving_it_does() {
    let home = Home::new();
    let s = home.open();
    let meeting = |start: &str, synced: &str| Event {
        entry_id: "source-meeting".into(),
        date: DAY.into(),
        start: at(DAY, start),
        end: at(DAY, "16:30"),
        subject: "定例".into(),
        organizer: None,
        location: None,
        is_organizer: false,
        source: "local".into(),
        synced_at: at(DAY, synced),
    };
    s.upsert_events(DAY, vec![meeting("16:00", "09:00")])
        .unwrap();
    let id = task(&s, "作業", 80, DAY);
    call(&s, "work_check", answer(&s, &id));
    s.upsert_events(DAY, vec![meeting("16:00", "09:30")])
        .unwrap();
    assert!(!asked(&s, &id));
    s.upsert_events(DAY, vec![meeting("15:00", "10:00")])
        .unwrap();
    assert!(asked(&s, &id));
}

#[test]
fn a_new_deadline_reopens_the_question_and_a_wait_prevents_answering_it() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "提案書", 45, DAY);
    call(&s, "work_check", answer(&s, &id));
    assert!(!asked(&s, &id));
    delivery(&s, &[&id], &at(DAY, "17:00"), 0, true);
    let shown = answer(&s, &id);
    wait(&s, &id, Some(&at(DAY, "15:15")));
    assert!(!asked(&s, &id));
    reject(&s, "work_check", shown);
    assert_eq!(s.get_task(&id).unwrap().state, State::Planned);
    assert!(!s.close_day_status(DAY).unwrap().closed);
}

#[test]
fn an_outdated_question_cannot_write_after_end_of_day() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "伝票の確認", 5, DAY);
    let shown = answer(&s, &id);
    s.transition(&id, State::Done, None, None).unwrap();
    let closed = s.close_day_status(DAY).unwrap();
    assert!(closed.closed);
    let reader = home.sql();
    let before = data_version(&reader);
    reject(&s, "work_check", shown);
    assert!(!asked(&s, &id));
    assert_eq!(brief(&s)["day"]["closed_at"], json!(closed.closed_at));
    assert_eq!(data_version(&reader), before);
}

#[test]
fn receiving_another_item_in_the_same_request_preserves_a_separate_deliverable_choice() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "18:00", json!([]));
    let a = task(&s, "金額の比較", 15, DAY);
    let b = task(&s, "納期を追記して提出", 30, DAY);
    delivery(&s, &[&a], &at(DAY, "16:00"), 0, true);
    delivery(&s, &[&b], &at(DAY, "17:00"), 0, true);
    let c = call(
        &s,
        "commitment_register",
        json!({
            "op_id":uid(),"request":"金額と納期","counterparty":"仕入先",
            "source":"manual","next_check":at(DAY,"15:05"),"reply_due":at(DAY,"15:15"),
            "requirements":[{"name":"金額","task_ids":[a]},{"name":"納期","task_ids":[b]}],
            "evidence":"両方をまとめて依頼"
        }),
    )["commitment"]
        .clone();
    let receive = |c: &Value, item: &str| {
        call(
            &s,
            "record_reply",
            confirmed(json!({
                "commitment_id":c["id"],"expected_revision":c["revision"],
                "received_items":[item],"occurred_at":chrono::Utc::now().to_rfc3339(),
                "evidence":format!("{item}を受領")
            })),
        )["commitment"]
            .clone()
    };
    let partial = receive(&c, "金額");
    assert_eq!(partial["missing_items"], json!(["納期"]));
    assert!(!asked(&s, &b));
    call(&s, "work_check", answer(&s, &a));
    let revision = brief(&s)["brief"]["checks"][&a]["revision"].clone();
    receive(&partial, "納期");
    assert!(asked(&s, &b));
    assert!(!asked(&s, &a));
    assert_eq!(brief(&s)["brief"]["checks"][&a]["revision"], revision);
}

#[test]
fn reask_only_when_the_estimate_belongs_to_the_same_delivery() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "18:00", json!([]));
    let a = task(&s, "比較表を作成", 30, DAY);
    let b = task(&s, "見直して提出", 15, DAY);
    let other = task(&s, "見直して提出", 15, DAY);
    let later = task(&s, "見直して提出", 15, "2099-01-06");
    delivery(&s, &[&a, &b], &at(DAY, "16:00"), 0, true);
    delivery(&s, &[&other], &at(DAY, "16:00"), 0, true);
    call(&s, "work_check", answer(&s, &a));
    for id in [&later, &other] {
        s.adjust_estimate(id, 45, Some(15), "planned").unwrap();
        assert!(
            !asked(&s, &a),
            "unrelated edit of {id} reopened the question"
        );
    }
    s.adjust_estimate(&b, 45, Some(15), "planned").unwrap();
    assert!(asked(&s, &a));
}

#[test]
fn a_future_check_before_the_receipt_limit_allows_ready_work_to_stay_first() {
    let home = Home::new();
    // The isolated demo clock is 15:00. Vary only the working hours to
    // exercise the first two hours and the final hour of a shift.
    std::fs::write(home.path.join(".demo"), "synthetic clock").unwrap();
    let s = home.open();
    let date = chrono::Local::now().date_naive().to_string();
    let ready = task(&s, "会議の準備", 10, &date);
    let blocked = task(&s, "納期を反映", 15, &date);
    delivery(&s, &[&blocked], &at(&date, "15:55"), 0, true);
    call(
        &s,
        "commitment_register",
        json!({
            "op_id":uid(),"request":"納期","counterparty":"仕入先","source":"manual",
            "next_check":at(&date,"15:05"),"reply_due":at(&date,"15:20"),
            "requirements":[{"name":"納期","task_ids":[blocked]}],"evidence":"確認予定"
        }),
    );
    for (start, end, period) in [("14:00", "19:00", "morning"), ("09:00", "16:00", "evening")] {
        day(&s, &date, start, end, json!([]));
        let result = call(&s, "work_brief", json!({"date":date}));
        assert_eq!(result["brief"]["period"], period);
        assert_eq!(result["capacity"]["deadlines"][0]["latest"], "15:40");
        assert_eq!(result["brief"]["decision"]["kind"], "next", "{result}");
        assert_eq!(result["brief"]["decision"]["id"], ready);
    }
}
