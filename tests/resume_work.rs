//! An interruption and the place to return to are a single decision.
mod work_support;
use dayloop::{model::State, store::Store};
use serde_json::{json, Value};
use work_support::*;

const TITLE: &str = "提案書を仕上げる";

fn running(s: &Store) -> String {
    day(s, DAY, "15:00", "18:00", meeting());
    let original = task(s, TITLE, 45, DAY);
    call(s, "start_task", json!({"id":original}));
    original
}

fn request(id: &str) -> Value {
    json!({"date":DAY, "title":"仕様書のレビュー","start":"15:00",
        "requested_by":"16:00","full_min":30,"brief_min":15,"later":"16:30",
        "pause":{"task_id":id,"remaining_min":25}})
}

fn note() -> Value {
    json!({"next_step":"3ページの金額を照合する","memo":"表の2行目まで完了",
        "reference":"資料A / <添付> #3"})
}

fn preview(s: &Store, r: &Value) -> Value {
    call(s, "work_compare", json!({"request":r}))
}

fn full(v: &Value) -> &Value {
    v["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["choice"] == "full")
        .unwrap()
}

fn acceptance(s: &Store, r: &Value) -> Value {
    let shown = preview(s, r);
    assert_eq!(full(&shown)["can_apply"], true, "{shown}");
    confirmed(
        json!({"request":r,"revision":shown["revision"],"choice":"full","resume_note":note()}),
    )
}

fn paused(s: &Store, id: &str) -> Value {
    let view = call(s, "work_resumes", json!({}));
    let mut matching = view["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["id"] == id && row["status"] == "paused");
    let row = matching
        .next()
        .unwrap_or_else(|| panic!("missing pause for {id}: {view}"));
    assert!(matching.next().is_none(), "duplicate pause: {view}");
    assert_eq!(row["task_id"], id);
    assert!(row["revision"].as_i64().is_some_and(|n| n > 0));
    row.clone()
}

fn resume_args(row: &Value) -> Value {
    confirmed(json!({"id":row["id"],"expected_revision":row["revision"]}))
}

fn version(reader: &rusqlite::Connection) -> i64 {
    reader
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_invalid_interruption_slot_never_releases_the_paused_delivery_or_its_successor() {
    let home = Home::new();
    let s = home.open();
    let original = running(&s);
    let d = delivery(&s, &[&original], &at(DAY, "17:30"), 0, true);
    let args = acceptance(&s, &request(&original));
    call(&s, "work_accept", args);
    let next = task(&s, "次の処理", 15, DAY);
    write(
        &s,
        "work_dependency",
        json!({"task_id":next,"predecessor_ids":[original],"continuous":true,
        "expected_revision":0,"evidence":"提出後に次へ"}),
    );
    day(&s, DAY, "15:20", "18:00", json!([]));
    let plan = dayloop::capacity::plan(&s, DAY).unwrap();
    assert!(plan.overflow.contains(&next));
    assert!(plan
        .deadlines
        .iter()
        .any(|r| r.id == d["id"] && r.finish.is_none()));
    let v = call(&s, "work_forecast", json!({"date":DAY}));
    for id in [original, next] {
        assert!(
            v["risks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|risk| risk["task_id"] == id && risk["shortage_min"].is_null()),
            "{v}"
        );
    }
}

#[test]
fn a_remaining_estimate_affects_the_comparison_without_pausing_the_original() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    delivery(&s, &[&id], &at(DAY, "17:00"), 0, true);
    let reader = home.sql();
    let before = version(&reader);
    let mut r = request(&id);
    let shortened = preview(&s, &r);
    assert_eq!(full(&shortened)["deadlines"][0]["finish"], "15:55");
    assert_eq!(full(&shortened)["safe"], true);
    r["pause"]["remaining_min"] = json!(45);
    let whole = preview(&s, &r);
    assert_eq!(full(&whole)["deadlines"][0]["finish"], "17:15");
    assert_eq!(full(&whole)["deadlines"][0]["late_min"], 15);
    assert_ne!(whole["revision"], shortened["revision"]);
    let task = s.get_task(&id).unwrap();
    assert_eq!(
        (task.state, task.estimate_min),
        (State::InProgress, Some(45))
    );
    assert_eq!(call(&s, "work_resumes", json!({}))["items"], json!([]));
    assert_eq!(version(&reader), before);
}

#[test]
fn reopening_after_the_interruption_resumes_exactly_the_selected_task_once() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let other = task(&s, TITLE, 10, DAY);
    let untouched = s.get_task(&other).unwrap();
    let args = acceptance(&s, &request(&id));
    let result = call(&s, "work_accept", args.clone());
    let review = &result["task"]["id"];
    let old = s.get_task(&id).unwrap();
    assert_eq!((old.state, old.estimate_min), (State::Planned, Some(25)));
    let pending = paused(&s, &id);
    assert_eq!(pending["interruption_id"], *review);
    assert_eq!(pending["ready"], false);
    assert_eq!(pending["remaining_min"], 25);
    for k in ["next_step", "memo", "reference"] {
        assert_eq!(pending[k], note()[k]);
    }
    let reader = home.sql();
    let after = version(&reader);
    assert_eq!(call(&s, "work_accept", args.clone()), result);
    let mut different = args;
    different["resume_note"]["memo"] = json!("別の操作");
    reject(&s, "work_accept", different);
    reject(&s, "work_resume", resume_args(&pending));
    reject(&s, "start_task", json!({"id":id}));
    assert_eq!(version(&reader), after);
    assert_eq!(s.tasks_for_day(DAY).unwrap().len(), 3);
    call(&s, "finish_task", json!({"id":review}));
    drop(reader);
    drop(s);

    let restarted = home.open();
    let ready = paused(&restarted, &id);
    assert_eq!(ready["ready"], true);
    for k in [
        "next_step",
        "memo",
        "reference",
        "interruption_id",
        "remaining_min",
    ] {
        assert_eq!(ready[k], pending[k]);
    }
    let mut stale = resume_args(&ready);
    stale["expected_revision"] = json!(ready["revision"].as_i64().unwrap() + 1);
    reject(&restarted, "work_resume", stale);
    let mut unconfirmed = resume_args(&ready);
    unconfirmed["confirmed"] = json!(false);
    reject(&restarted, "work_resume", unconfirmed);
    let resume = resume_args(&ready);
    let resumed = call(&restarted, "work_resume", resume.clone());
    assert_eq!(resumed["task"]["id"], id);
    assert_eq!(resumed["task"]["state"], "in_progress");
    assert_eq!(resumed["task"]["estimate_min"], 25);
    assert_eq!(restarted.get_task(&other).unwrap(), untouched);
    assert_eq!(
        restarted.get_task(review.as_str().unwrap()).unwrap().state,
        State::Done
    );
    let reader = home.sql();
    let after = version(&reader);
    assert_eq!(call(&restarted, "work_resume", resume), resumed);
    reject(&restarted, "work_resume", resume_args(&ready));
    assert_eq!(version(&reader), after);
}

#[test]
fn a_wait_that_arrived_during_review_must_be_resolved_before_resuming() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let mut args = acceptance(&s, &request(&id));
    args["resume_note"] = json!({"next_step":"照合を続ける"});
    let review = call(&s, "work_accept", args);
    let c = wait(&s, &id, Some(&at(DAY, "15:40")));
    call(&s, "finish_task", json!({"id":review["task"]["id"]}));
    let pending = paused(&s, &id);
    assert_eq!(pending["ready"], false);
    reject(&s, "work_resume", resume_args(&pending));
    assert_eq!(s.get_task(&id).unwrap().state, State::Planned);
    write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "received_items":["納期"],"occurred_at":chrono::Utc::now().to_rfc3339(),"evidence":"納期を確認"}),
    );
    let ready = paused(&s, &id);
    assert_eq!(ready["ready"], true);
    assert_eq!(ready["next_step"], "照合を続ける");
    call(&s, "work_resume", resume_args(&ready));
    assert_eq!(s.get_task(&id).unwrap().state, State::InProgress);
}

#[test]
fn invalid_or_unpaired_resume_details_never_change_either_task() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let planned = task(&s, "まだ始めていない作業", 10, DAY);
    let tomorrow = task(&s, TITLE, 10, "2099-01-06");
    call(&s, "start_task", json!({"id":tomorrow}));
    let reader = home.sql();
    let before = version(&reader);
    for wrong in [&planned[..], &tomorrow[..], &id[..8]] {
        reject(&s, "work_compare", json!({"request":request(wrong)}));
    }
    for invalid in [json!(0), json!(-1), json!("15")] {
        let mut r = request(&id);
        r["pause"]["remaining_min"] = invalid;
        reject(&s, "work_compare", json!({"request":r}));
    }
    let args = acceptance(&s, &request(&id));
    for invalid in [
        json!({}),
        json!({"next_step":"  "}),
        json!({"next_step":123}),
    ] {
        let mut bad = args.clone();
        bad["resume_note"] = invalid;
        reject(&s, "work_accept", bad);
    }
    let mut missing = args;
    missing.as_object_mut().unwrap().remove("resume_note");
    reject(&s, "work_accept", missing);
    let mut orphan = request(&id);
    orphan.as_object_mut().unwrap().remove("pause");
    reject(&s, "work_accept", acceptance(&s, &orphan));
    assert_eq!(version(&reader), before);
    assert_eq!(s.get_task(&id).unwrap().state, State::InProgress);
}

#[test]
fn changing_the_remaining_work_or_editing_through_another_connection_invalidates_the_offer() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let args = acceptance(&s, &request(&id));
    let mut changed = args.clone();
    changed["request"]["pause"]["remaining_min"] = json!(26);
    reject(&s, "work_accept", changed);
    let other = home.open();
    other
        .adjust_estimate(&id, 35, Some(45), "in_progress")
        .unwrap();
    reject(&s, "work_accept", args);
    let original = other.get_task(&id).unwrap();
    assert_eq!(
        (original.state, original.estimate_min),
        (State::InProgress, Some(35))
    );
    assert_eq!(s.tasks_for_day(DAY).unwrap().len(), 1);
    assert_eq!(call(&s, "work_resumes", json!({}))["items"], json!([]));
}

#[test]
fn a_failed_note_write_keeps_the_original_running_and_the_inbox_candidate_open() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let before_task = s.get_task(&id).unwrap();
    let c = s
        .add_candidate("仕様書のレビュー", "meeting", Some("sample:inbox"))
        .unwrap()
        .unwrap();
    let mut r = request(&id);
    r.as_object_mut().unwrap().remove("title");
    r["candidate_id"] = json!(c.id);
    let args = acceptance(&s, &r);
    let reader = home.sql();
    reader
        .execute_batch(
            "CREATE TRIGGER fail_resume_note BEFORE INSERT ON work_records
        WHEN NEW.kind='resume' BEGIN SELECT RAISE(ABORT,'test resume write failure'); END;",
        )
        .unwrap();
    let before = version(&reader);
    reject(&s, "work_accept", args);
    assert_eq!(version(&reader), before);
    assert_eq!(s.get_task(&id).unwrap(), before_task);
    assert_eq!(s.get_candidate(&c.id).unwrap().status, "open");
    assert_eq!(s.tasks_for_day(DAY).unwrap().len(), 1);
    assert_eq!(call(&s, "work_resumes", json!({}))["items"], json!([]));
}

#[test]
fn changing_the_paused_estimate_requires_a_fresh_resume_confirmation() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let review = call(&s, "work_accept", acceptance(&s, &request(&id)));
    call(&s, "finish_task", json!({"id":review["task"]["id"]}));
    let first = paused(&s, &id);
    let other = home.open();
    other.adjust_estimate(&id, 18, Some(25), "planned").unwrap();
    reject(&s, "work_resume", resume_args(&first));
    let fresh = paused(&s, &id);
    assert_eq!(fresh["remaining_min"], 18);
    assert_eq!(fresh["next_step"], first["next_step"]);
    assert_ne!(fresh["revision"], first["revision"]);
    let result = call(&s, "work_resume", resume_args(&fresh));
    assert_eq!(result["task"]["estimate_min"], 18);
    assert_eq!(result["task"]["state"], "in_progress");
}

#[test]
fn the_note_follows_a_single_carry_without_touching_the_closed_day() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let review = call(&s, "work_accept", acceptance(&s, &request(&id)));
    call(&s, "finish_task", json!({"id":review["task"]["id"]}));
    let parent = paused(&s, &id);
    let choices = call(&s, "work_carry_preview", json!({"id":id}));
    assert_eq!(choices["next"]["date"], "2099-01-06");
    let carried = write(&s, "work_carry", json!({"id":id,"to":"2099-01-06",
        "reason":"no_time","revision":choices["next"]["revision"]}));
    let child = s.get_task(carried["task"]["id"].as_str().unwrap()).unwrap();
    assert!(s.close_day_with_journal(DAY).unwrap().closed);
    let path = home.path.join("days").join(format!("{DAY}.md"));
    let before = std::fs::read(&path).unwrap();
    drop(s);
    let restarted = home.open();
    let current = paused(&restarted, &child.id);
    assert_eq!(current["ready"], true);
    assert_eq!(current["from"], id);
    assert_eq!(current["date"], "2099-01-06");
    for key in [
        "interruption_id",
        "remaining_min",
        "next_step",
        "memo",
        "reference",
    ] {
        assert_eq!(current[key], parent[key]);
    }
    assert_eq!(
        call(&restarted, "work_resumes", json!({}))["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    reject(&restarted, "work_resume", resume_args(&parent));
    let result = call(&restarted, "work_resume", resume_args(&current));
    assert_eq!(result["task"]["id"], child.id);
    assert_eq!(restarted.get_task(&id).unwrap().state, State::Carried);
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn urgent_work_stays_first_and_the_active_note_tracks_the_new_remaining_time() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let result = call(&s, "work_accept", acceptance(&s, &request(&id)));
    call(&s, "finish_task", json!({"id":result["task"]["id"]}));
    let urgent = task(&s, "先に15分で提出", 15, DAY);
    delivery(&s, &[&urgent], &at(DAY, "15:15"), 0, true);
    let view = call(&s, "work_brief", json!({"date":DAY}));
    assert_eq!(view["brief"]["decision"]["id"], urgent);
    assert_eq!(view["resumes"]["items"][0]["id"], id);
    call(&s, "work_resume", resume_args(&paused(&s, &id)));
    s.adjust_estimate(&id, 10, Some(25), "in_progress").unwrap();
    assert_eq!(
        call(&s, "work_resumes", json!({}))["active"][0]["remaining_min"],
        10
    );
}

#[test]
fn failed_ordinary_start_does_not_schedule_a_paused_waiting_successor() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let result = call(&s, "work_accept", acceptance(&s, &request(&id)));
    let c = wait(&s, &id, Some(&at(DAY, "15:40")));
    let links = dayloop::commitment::blockers(&s).unwrap();
    let child = s.continue_waiting(&id, &links[&id]).unwrap();
    call(&s, "finish_task", json!({"id":result["task"]["id"]}));
    write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "received_items":["納期"],"occurred_at":chrono::Utc::now().to_rfc3339(),"evidence":"納期確認"}),
    );
    let old = paused(&s, &child.id);
    reject(&s, "start_task", json!({"id":child.id,"date":DAY}));
    assert!(s.get_task(&child.id).unwrap().plan_date.is_none());
    assert_eq!(paused(&s, &child.id), old);
    s.schedule(&child.id, DAY).unwrap();
    let new = paused(&s, &child.id);
    assert_eq!(new["ready"], true);
    call(&s, "work_resume", resume_args(&new));
}

#[test]
fn increasing_the_remaining_time_uses_the_same_order_before_and_after_acceptance() {
    let home = Home::new();
    let s = home.open();
    day(
        &s,
        DAY,
        "15:00",
        "16:30",
        json!([{"start":"15:45","end":"16:15","subject":"会議"}]),
    );
    let id = task(&s, "元作業", 10, DAY);
    call(&s, "start_task", json!({"id":id}));
    task(&s, "別作業", 15, DAY);
    let mut r = request(&id);
    r["pause"]["remaining_min"] = json!(30);
    let shown = preview(&s, &r);
    let brief = shown["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["choice"] == "brief")
        .unwrap();
    let args = confirmed(
        json!({"request":r,"revision":shown["revision"],"choice":"brief","resume_note":note(),"acknowledge_risk":true}),
    );
    call(&s, "work_accept", args);
    let plan = dayloop::capacity::plan(&s, DAY).unwrap();
    assert_eq!(brief["safe"], plan.overflow.is_empty());
    assert_eq!(
        brief["displaced"].as_array().unwrap().len(),
        plan.overflow.len()
    );
}

#[test]
fn a_failed_restart_does_not_consume_the_saved_note() {
    let home = Home::new();
    let s = home.open();
    let id = running(&s);
    let review = call(&s, "work_accept", acceptance(&s, &request(&id)));
    call(&s, "finish_task", json!({"id":review["task"]["id"]}));
    let ready = paused(&s, &id);
    let reader = home.sql();
    reader
        .execute_batch(
            "CREATE TRIGGER fail_resume_start BEFORE UPDATE OF state ON tasks
        WHEN NEW.state='in_progress' BEGIN SELECT RAISE(ABORT,'test task restart failure'); END;",
        )
        .unwrap();
    let before = version(&reader);
    reject(&s, "work_resume", resume_args(&ready));
    assert_eq!(version(&reader), before);
    assert_eq!(s.get_task(&id).unwrap().state, State::Planned);
    assert_eq!(paused(&s, &id), ready);
}

#[test]
fn a_reopened_interrupted_task_can_still_be_resumed() {
    let home = Home::new();
    let s = home.open();
    let original = running(&s);
    let other = task(&s, "並行した仕事", 10, DAY);
    call(&s, "start_task", json!({"id":other}));
    let accepted = call(&s, "work_accept", acceptance(&s, &request(&original)));
    call(&s, "finish_task", json!({"id":original}));
    call(&s, "reopen_task", json!({"id":original}));
    assert_eq!(s.get_task(&original).unwrap().state, State::Planned);
    call(&s, "finish_task", json!({"id":accepted["task"]["id"]}));
    call(&s, "work_resume", resume_args(&paused(&s, &original)));
    assert_eq!(s.get_task(&original).unwrap().state, State::InProgress);
}
