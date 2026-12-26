//! Exercise the same comparison and acceptance boundary as the inbox and manual entry.
mod work_support;
use dayloop::{capacity, store::Store};
use serde_json::{json, Value};
use work_support::*;

fn proposal(s: &Store, reply: &str, minutes: i64) -> (String, Value, Value) {
    day(s, DAY, "15:00", "18:00", meeting());
    let id = task(s, "納期を反映して提出", minutes, DAY);
    let pending = wait(s, &id, Some(&at(DAY, reply)));
    let due = delivery(s, &[&id], &at(DAY, "17:00"), 0, true);
    (id, pending, due)
}

fn request() -> Value {
    json!({"date":DAY,"title":"レビュー","start":"15:00","requested_by":"16:00",
           "full_min":30,"brief_min":15,"later":"16:30"})
}

#[test]
fn an_entry_receipt_survives_a_lost_response_and_switching_forms() {
    for task_first in [true, false] {
        let home = Home::new();
        let s = home.open();
        let task = json!({"op_id":"entry-retry","confirmed":true,"date":DAY,"title":"契約の確認"});
        let wait = json!({"op_id":"entry-retry","request":"納期","counterparty":"仕入先",
            "source":"manual","next_check":at(DAY,"15:05"),"evidence":"合意"});
        let (first, second) = if task_first {
            (("work_entry", task), ("commitment_register", wait))
        } else {
            (("commitment_register", wait), ("work_entry", task))
        };
        let receipt = call(&s, first.0, first.1.clone());
        reject(&s, second.0, second.1);
        assert_eq!(call(&s, first.0, first.1), receipt);
    }
}

fn compare(s: &Store, r: &Value) -> Value {
    let view = call(s, "work_compare", json!({"request":r}));
    assert!(view["revision"].as_str().is_some_and(|v| !v.is_empty()));
    assert_eq!(view["options"].as_array().unwrap().len(), 4);
    view
}

fn option<'a>(view: &'a Value, name: &str) -> &'a Value {
    view["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["choice"] == name)
        .unwrap_or_else(|| panic!("{name}: {view}"))
}

fn accept(r: &Value, view: &Value, name: &str) -> Value {
    confirmed(json!({"request":r,"revision":view["revision"],"choice":name}))
}

// Keep a second connection open across each check. Even an UPDATE that leaves
// all row counts unchanged invalidates this connection's SQLite data version.
fn version(reader: &rusqlite::Connection) -> i64 {
    reader
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn an_end_of_day_task_waiting_for_a_reply_reserves_its_own_deadline() {
    for knows in [true, false] {
        let home = Home::new();
        let s = home.open();
        day(&s, DAY, "15:00", "16:00", json!([]));
        let t = s
            .add_task(
                "返答後に確認",
                Some(DAY),
                Some(45),
                "manual",
                None,
                Some(DAY),
            )
            .unwrap();
        let ready = at(DAY, "15:15");
        wait(&s, &t.id, knows.then_some(ready.as_str()));
        let v = compare(&s, &request());
        assert_eq!(option(&v, "full")["safe"], false, "{v}");
        assert_eq!(option(&v, "brief")["safe"], knows, "{v}");
        assert_eq!(capacity::plan(&s, DAY).unwrap().reserved_min, 45);
    }
}

#[test]
fn a_due_task_returned_to_backlog_cannot_disappear_from_intake_or_be_silently_scheduled() {
    for planned in [Some("2099-01-04"), Some("2099-01-06"), None] {
        let h = Home::new();
        let s = h.open();
        day(&s, DAY, "15:00", "16:00", json!([]));
        let t = s
            .add_task(
                "期限あり",
                Some(DAY),
                Some(45),
                "manual",
                None,
                planned.or(Some("2099-01-04")),
            )
            .unwrap();
        let w = wait(&s, &t.id, Some(&at(DAY, "15:15")));
        let before = if planned.is_none() {
            let links = dayloop::commitment::blockers(&s).unwrap();
            s.continue_waiting(&t.id, &links[&t.id]).unwrap()
        } else {
            t
        };
        let v = compare(&s, &request());
        assert_eq!(option(&v, "full")["safe"], false, "{v}");
        assert_eq!(option(&v, "brief")["safe"], false, "{v}");
        let plan = capacity::plan(&s, DAY).unwrap();
        assert_eq!(plan.reserved_min, 45);
        assert!(plan.uncertain.iter().any(|s| s.contains("作業日")));
        let brief = call(&s, "work_brief", json!({"date":DAY}));
        assert_eq!(brief["brief"]["decision"]["id"], w["id"], "{brief}");
        assert_eq!(s.get_task(&before.id).unwrap().plan_date, before.plan_date);
        write(
            &s,
            "record_reply",
            json!({"commitment_id":w["id"],"expected_revision":w["revision"],
            "occurred_at":chrono::Utc::now().to_rfc3339(),"received_items":["納期"],"evidence":"確定した回答を照合"}),
        );
        let after = call(&s, "work_brief", json!({"date":DAY}));
        let key = match planned {
            None => "restore",
            Some(d) if d < DAY => "prior",
            _ => "future",
        };
        assert_eq!(after["brief"]["decision"]["kind"], key, "{after}");
        assert_eq!(after["commitments"][0]["status"], "replied");
        assert_eq!(after["brief"]["can_confirm"], false);
        assert_eq!(s.get_task(&before.id).unwrap().plan_date, before.plan_date);
    }
}

#[test]
fn a_requested_response_is_not_a_work_deadline_in_the_brief() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", json!([]));
    for time in ["15:50", "15:05"] {
        write(&s, "work_entry", json!({"date":DAY,"title":time,"backlog":true,
            "estimate_min":10,"requested_at":format!("{DAY}T{time}")}));
    }
    let view = call(&s, "work_brief", json!({"date":DAY}));
    let reason = view["brief"]["decision"]["reason"].as_str().unwrap();
    assert!(reason.contains("15:05") && reason.contains("回答希望"), "{reason}");
    assert!(!reason.contains("期限") && reason.contains("未計画"), "{reason}");
}

#[test]
fn a_later_ordinary_slot_cannot_hide_the_first_held_slot_even_without_a_delivery() {
    for other in [15, 60] {
        let h = Home::new();
        let s = h.open();
        day(&s, DAY, "15:00", "17:30", json!([]));
        let t = s
            .add_task("当日中", Some(DAY), Some(45), "manual", None, Some(DAY))
            .unwrap();
        let w = wait(&s, &t.id, Some(&at(DAY, "15:15")));
        let free = task(&s, "別の仕事", other, DAY);
        let v = call(&s, "work_brief", json!({"date":DAY}));
        let next = dayloop::order::next_open(&s, DAY).unwrap();
        if other == 15 {
            assert_eq!(next.unwrap().id, free);
            assert_eq!(v["next_task"]["id"], free);
        } else {
            assert!(next.is_none());
            assert_eq!(v["next_task"], Value::Null);
            assert_eq!(v["brief"]["decision"]["kind"], "wait", "{v}");
            assert_eq!(v["brief"]["decision"]["id"], w["id"]);
        }
    }
}

#[test]
fn requester_and_delivery_clocks_are_independent_and_never_auto_shortened() {
    let home=Home::new();
    let s=home.open();
    proposal(&s,"15:15",45);
    let reader=home.sql();
    let before=version(&reader);
    let mut r=request();
    r["requested_by"]=json!("15:10");
    let v=compare(&s,&r);
    assert_eq!(v["max_safe_min"],10);
    assert_eq!(v["recommended"],"decline");
    for (key,end,over,finish,late) in [("full","15:30",20,"17:15",15),("brief","15:15",5,"16:00",0),("later","17:00",110,"16:00",0)] {
        let opt=option(&v,key);
        assert_eq!(opt["end"],end);
        assert_eq!(opt["answer_late_min"],over);
        assert_eq!(opt["safe"],false);
        assert_eq!(opt["deadlines"][0]["finish"],finish);
        assert_eq!(opt["deadlines"][0]["late_min"],late);
    }
    assert!(option(&v,"decline")["answer_late_min"].is_null());
    reject(&s,"work_accept",accept(&r,&v,"brief"));
    r["brief_min"]=json!(10);
    reject(&s,"work_accept",accept(&r,&v,"brief"));
    let shorter=compare(&s,&r);
    assert_eq!(shorter["recommended"],"brief");
    assert_eq!(option(&shorter,"brief")["end"],"15:10");
    assert_eq!(option(&shorter,"brief")["answer_late_min"],0);
    assert_eq!(option(&shorter,"brief")["deadlines"][0]["finish"],"16:00");
    r["provisional"]=json!(true);
    let tentative=compare(&s,&r);
    assert!(tentative["max_safe_min"].is_null());
    assert!(!tentative["options"].as_array().unwrap().iter().any(|o|o["safe"]==true || o["can_apply"]==true));
    assert_eq!(before,version(&reader));
    r.as_object_mut().unwrap().remove("provisional");
    let args=accept(&r,&shorter,"brief");
    let saved=call(&s,"work_accept",args.clone());
    assert_eq!(call(&s,"work_accept",args),saved);
    let times=call(&s,"work_portfolio",json!({}))["requested_at"].clone();
    assert_eq!(times[saved["task"]["id"].as_str().unwrap()],format!("{DAY}T15:10"));
}

#[test]
fn an_older_candidate_uses_the_receipt_day_and_the_agreed_change_is_explicit() {
    let home=Home::new();
    let s=home.open();
    proposal(&s,"15:15",45);
    let c=s.add_candidate("明日15時10分までに契約書を確認 30分","test",None).unwrap().unwrap();
    home.sql().execute("UPDATE candidates SET created_at=?1 WHERE id=?2", rusqlite::params![at("2099-01-04","14:00"),c.id]).unwrap();
    let t=s.accept_candidate(&c.id,None).unwrap();
    assert_eq!(t.due.as_deref(),Some(DAY));
    assert_eq!(t.estimate_min,Some(30));
    assert_eq!(t.title,"契約書を確認");
    assert_eq!(call(&s,"work_portfolio",json!({}))["requested_at"][&t.id],format!("{DAY}T15:10"));
    let r=request();
    let view=compare(&s,&r);
    let mut args=accept(&r,&view,"later");
    args["agreed_change"]=json!(true);
    args["acknowledge_risk"]=json!(true);
    let applied=call(&s,"work_accept",args);
    assert_eq!(applied["booking"]["request"]["requested_by"],"16:00");
    assert_eq!(applied["booking"]["agreed_change"],true);
    assert_eq!(call(&s,"work_portfolio",json!({}))["requested_at"][applied["task"]["id"].as_str().unwrap()], format!("{DAY}T17:00"));
}

#[test]
fn a_confirmed_request_time_survives_registration_and_changes_other_comparisons() {
    let home=Home::new();
    let s=home.open();
    day(&s,DAY,"15:00","18:00",meeting());
    let mut args=confirmed(json!({"title":"先約","date":DAY,"estimate_min":10,"requested_at":format!("{DAY}T15:20")}));
    let saved=call(&s,"work_entry",args.clone());
    assert!(saved["task"]["due"].is_null());
    assert_eq!(call(&s,"work_entry",args.clone()),saved);
    args["title"]=json!("二重");
    reject(&s,"work_entry",args);
    let v=compare(&s,&request());
    assert_eq!(v["max_safe_min"],10);
    assert_eq!(option(&v,"brief")["safe"],false);
    assert!(option(&v,"brief")["uncertain"][0].as_str().unwrap().contains("5分超過"));
    let before=call(&s,"work_portfolio",json!({}));
    reject(&s,"work_entry",confirmed(json!({"title":"失敗","date":DAY,"requested_at":"25:60"})));
    assert_eq!(before,call(&s,"work_portfolio",json!({})));
}

#[test]
fn starting_a_just_registered_job_requires_the_same_planned_task_today() {
    let home = Home::new();
    let s = home.open();
    let date = dayloop::util::today();
    let add = |backlog| {
        let entry = confirmed(json!({"title":"同じ仕事名","date":date,"backlog":backlog}));
        call(&s, "work_entry", entry)["task"]["id"].as_str().unwrap().to_owned()
    };
    let first = add(true);
    let second = add(false);
    reject(&s, "start_task", json!({"id":first,"expected_plan_date":date}));
    reject(&s, "start_task", json!({"id":second,"expected_plan_date":"2000-01-01"}));
    assert!(s.get_task(&first).unwrap().plan_date.is_none());
    assert_eq!(s.get_task(&second).unwrap().state.as_str(), "planned");
    let args = json!({"id":second,"expected_plan_date":date});
    assert_eq!(call(&s, "start_task", args.clone())["state"], "in_progress");
    reject(&s, "start_task", args);
}

#[test]
fn review_options_before_the_meeting_have_distinct_costs_and_do_not_write() {
    let home = Home::new();
    let s = home.open();
    let (_, _, due) = proposal(&s, "15:15", 45);
    let reader = home.sql();
    let before = version(&reader);
    let r = request();
    let view = compare(&s, &r);
    assert_eq!(view["baseline_late"], false);
    assert_eq!(view["max_safe_min"], 15);
    assert_eq!(view["earliest_safe"], "16:30");
    for (choice, start, end, finish, late) in [
        ("decline", None, None, "16:00", 0),
        ("full", Some("15:00"), Some("15:30"), "17:15", 15),
        ("brief", Some("15:00"), Some("15:15"), "16:00", 0),
        ("later", Some("16:30"), Some("17:00"), "16:00", 0),
    ] {
        let o = option(&view, choice);
        assert_eq!(o["start"], json!(start), "{o}");
        assert_eq!(o["end"], json!(end), "{o}");
        let d = &o["deadlines"][0];
        assert_eq!(d["id"], due["id"]);
        assert_eq!(d["recipient"], "A社");
        assert_eq!(d["artifact"], "提案書");
        assert_eq!(d["finish"], finish, "{o}");
        assert_eq!(d["late_min"], late, "{o}");
        assert!(o["draft"].as_str().is_some_and(|t| !t.trim().is_empty()));
    }
    assert_eq!(option(&view, "decline")["deadlines"][0]["latest"], "15:15");
    assert_eq!(option(&view, "full")["deadlines"][0]["status"], "late");
    let change = &option(&view, "full")["affected"][0];
    assert_eq!(change["id"], due["id"]);
    assert_eq!(change["before"], "16:00");
    assert_eq!(change["after"], "17:15");
    assert_eq!(change["delay_min"], 75);
    assert_eq!(change["late_min"], 15);
    assert_eq!(view["recommended"], "brief");
    reject(&s, "work_accept", accept(&r, &view, "decline"));
    reject(&s, "work_accept", accept(&r, &view, "full"));
    let mut canceled = accept(&r, &view, "brief");
    canceled["confirmed"] = json!(false);
    reject(&s, "work_accept", canceled);
    assert_eq!(version(&reader), before);
}

#[test]
fn late_information_makes_the_original_plan_late_even_if_the_review_is_declined() {
    let home = Home::new();
    let s = home.open();
    proposal(&s, "15:30", 45);
    let view = compare(&s, &request());
    let d = &option(&view, "decline")["deadlines"][0];
    assert_eq!(d["finish"], "17:15");
    assert_eq!(d["late_min"], 15);
    assert_eq!(view["baseline_late"], true);
    let advice = view["recommendation"].as_str().unwrap();
    assert!(
        advice.contains("提出先") && advice.contains("相談"),
        "{advice}"
    );
}

#[test]
fn shorter_proposal_can_follow_a_full_review_and_still_finish_by_the_meeting() {
    let home = Home::new();
    let s = home.open();
    proposal(&s, "15:30", 30);
    let view = compare(&s, &request());
    let d = &option(&view, "full")["deadlines"][0];
    assert_eq!(d["finish"], "16:00");
    assert_eq!(d["late_min"], 0);
    assert_eq!(view["baseline_late"], false);
}

#[test]
fn changed_assumptions_are_recomputed_to_the_minute_but_cannot_be_applied() {
    let home = Home::new();
    let s = home.open();
    let (id, _, _) = proposal(&s, "15:15", 45);
    let reader = home.sql();
    let before = version(&reader);
    let mut r = request();
    r["start"] = json!("15:07");
    r["brief_min"] = json!(12);
    r["overrides"] = json!([{"task_id":id,"ready_at":"15:18","minutes":41}]);
    let first = compare(&s, &r);
    let brief = option(&first, "brief");
    assert_eq!(brief["end"], "15:19");
    assert_eq!(brief["deadlines"][0]["finish"], "16:00");
    assert_eq!(brief["can_apply"], false);
    let mut apply = accept(&r, &first, "brief");
    apply["acknowledge_risk"] = json!(true);
    reject(&s, "work_accept", apply);
    r["overrides"][0]["ready_at"] = json!("15:20");
    let second = compare(&s, &r);
    assert_eq!(option(&second, "brief")["deadlines"][0]["finish"], "17:11");
    r["overrides"][0]["minutes"] = json!(39);
    let third = compare(&s, &r);
    assert_eq!(option(&third, "brief")["deadlines"][0]["finish"], "15:59");
    assert_eq!(s.get_task(&id).unwrap().estimate_min, Some(45));
    assert_eq!(version(&reader), before);
}

#[test]
fn stale_calendar_wait_and_changed_request_each_require_a_fresh_comparison() {
    let home = Home::new();
    let s = home.open();
    let (_, pending, _) = proposal(&s, "15:15", 45);
    let reader = home.sql();
    let r = request();
    let original = compare(&s, &r);
    let mut changed = accept(&r, &original, "brief");
    changed["request"]["brief_min"] = json!(14);
    let before = version(&reader);
    reject(&s, "work_accept", changed);
    assert_eq!(version(&reader), before);

    let mut busy = meeting();
    busy.as_array_mut()
        .unwrap()
        .push(json!({"start":"17:30","end":"17:45","subject":"面談"}));
    day(&s, DAY, "15:00", "18:00", busy);
    let before = version(&reader);
    reject(&s, "work_accept", accept(&r, &original, "brief"));
    assert_eq!(version(&reader), before);
    let revised = compare(&s, &r);
    assert_ne!(original["revision"], revised["revision"]);
    write(
        &s,
        "commitment_check",
        json!({"action":"defer","commitment_id":pending["id"],
        "expected_revision":pending["revision"],"next_check":at(DAY,"15:10"),
        "reply_due":at(DAY,"15:30"),"evidence":"先方の都合で変更"}),
    );
    let before = version(&reader);
    let mut stale = accept(&r, &revised, "brief");
    stale["acknowledge_risk"] = json!(true);
    reject(&s, "work_accept", stale);
    let latest = compare(&s, &r);
    assert_ne!(revised["revision"], latest["revision"]);
    assert_eq!(latest["baseline_late"], true);
    assert_eq!(version(&reader), before);
}

#[test]
fn recording_a_reply_is_explicit_private_idempotent_and_separate_from_the_booking() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let r = request();
    let view = compare(&s, &r);
    let draft = option(&view, "brief")["draft"].as_str().unwrap();
    let saved = call(&s, "work_accept", accept(&r, &view, "brief"));
    let b = &saved["booking"];
    assert!(b.get("draft").is_none());
    let id = b["id"].as_str().unwrap();
    let pending = call(&s, "work_portfolio", json!({}));
    assert_eq!(pending["replies"][0]["id"], id);
    assert!(pending["replies"][0]["recorded_at"].is_null());
    let reader = home.sql();
    let before = version(&reader);
    let args = confirmed(json!({"id":id,"expected_revision":b["revision"]}));
    for (key, bad) in [("id",json!(id[..8].to_string())),("expected_revision",json!(0)),
        ("confirmed",json!(false)),("body",json!("非公開の追記"))] {
        let mut wrong = args.clone();
        wrong[key]=bad;
        reject(&s,"work_reply_record",wrong);
    }
    assert_eq!(before,version(&reader));
    let result = call(&s,"work_reply_record",args.clone());
    assert_eq!(result["sent"],false);
    let committed = version(&reader);
    assert_eq!(result,call(&s,"work_reply_record",args.clone()));
    reject(&s,"work_reply_record",confirmed(args));
    assert_eq!(committed,version(&reader));
    let latest = call(&s, "work_portfolio", json!({}));
    assert!(latest["replies"][0]["recorded_at"].is_string());
    assert_eq!(pending["tasks"],latest["tasks"]);
    assert_eq!(pending["deliveries"],latest["deliveries"]);
    for table in ["work_records","work_changes","work_operations"] {
        let col=match table {"work_records"=>"data","work_changes"=>"after_data",_=>"payload || result"};
        let leaked:i64=reader.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE instr({col},?1)>0"),
            [draft],|r|r.get(0)).unwrap();
        assert_eq!(leaked,0);
    }
}

#[test]
fn inbox_acceptance_records_the_chosen_duration_once_without_reusing_reserved_time() {
    let home = Home::new();
    let s = home.open();
    let (id, _, _) = proposal(&s, "15:15", 45);
    let c = s
        .add_candidate("設計レビュー", "meeting", Some("meeting-A"))
        .unwrap()
        .unwrap();
    let mut r = request();
    r.as_object_mut().unwrap().remove("title");
    r["candidate_id"] = json!(c.id);
    let view = compare(&s, &r);
    assert_eq!(s.get_candidate(&c.id).unwrap().status, "open");
    let args = accept(&r, &view, "brief");
    let result = call(&s, "work_accept", args.clone());
    let task_id = result["task"]["id"].as_str().unwrap();
    assert_eq!(s.get_candidate(&c.id).unwrap().status, "accepted");
    let task = s.get_task(task_id).unwrap();
    assert!(task.title.contains(&c.title) && task.title.contains("要点"));
    assert_eq!(task.estimate_min, Some(15));
    assert_eq!(result["sent"], false);
    assert_eq!(result["booking"]["start"], "15:00");
    assert_eq!(result["booking"]["end"], "15:15");
    let reader = home.sql();
    let before = version(&reader);
    assert_eq!(call(&s, "work_accept", args.clone()), result);
    let mut different = args;
    different["choice"] = json!("later");
    reject(&s, "work_accept", different);
    reject(&s, "work_accept", accept(&r, &view, "brief"));
    assert_eq!(version(&reader), before);
    let plan = capacity::plan(&s, DAY).unwrap();
    assert_eq!(plan.reserved_min, 45);
    assert_eq!(plan.reservations.len(), 1);
    let held = &plan.reservations[0];
    assert_eq!(held.id, id);
    assert_eq!((held.start.as_str(), held.end.as_str()), ("15:15", "16:00"));
    assert_eq!(plan.slots.len(), 1);
    let review = &plan.slots[0];
    assert_eq!(review.id, task_id);
    assert_eq!(
        (review.start.as_str(), review.end.as_str()),
        ("15:00", "15:15")
    );
}

#[test]
fn manual_time_change_is_booked_once_and_a_second_review_cannot_take_the_same_slot() {
    let home = Home::new();
    let s = home.open();
    proposal(&s, "15:15", 45);
    let r = request();
    let view = compare(&s, &r);
    let result = call(&s, "work_accept", accept(&r, &view, "later"));
    assert_eq!(result["task"]["estimate_min"], 30);
    assert_eq!(result["task"]["plan_date"], DAY);
    assert_eq!(result["booking"]["start"], "16:30");
    assert_eq!(result["booking"]["end"], "17:00");
    assert_eq!(result["sent"], false);
    let mut second = request();
    second["title"] = json!("別のレビュー");
    let fresh = compare(&s, &second);
    assert_eq!(option(&fresh, "later")["can_apply"], false);
    reject(&s, "work_accept", accept(&second, &fresh, "later"));
    let plan = capacity::plan(&s, DAY).unwrap();
    assert_eq!(plan.slots.len(), 1);
    assert_eq!(plan.reserved_min, 45);
    assert_eq!(plan.reservations[0].end, "16:00");
}

#[test]
fn meeting_overlap_cannot_be_accepted_even_with_a_risk_acknowledgment() {
    let home = Home::new();
    let s = home.open();
    proposal(&s, "15:15", 45);
    let mut r = request();
    r["later"] = json!("16:15");
    let view = compare(&s, &r);
    assert_eq!(option(&view, "later")["can_apply"], false);
    let mut apply = accept(&r, &view, "later");
    apply["acknowledge_risk"] = json!(true);
    reject(&s, "work_accept", apply);
}

#[test]
fn unknown_calendar_cannot_support_a_promise_of_an_on_time_delivery() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "提案書を提出", 45, DAY);
    delivery(&s, &[&id], &at(DAY, "17:00"), 0, true);
    let view = compare(&s, &request());
    for o in view["options"].as_array().unwrap() {
        let d = &o["deadlines"][0];
        assert_eq!(d["status"], "unknown", "{o}");
        assert!(d["finish"].is_null() && d["latest"].is_null() && d["late_min"].is_null());
    }
    assert!(view["max_safe_min"].is_null() && view["earliest_safe"].is_null());
}

#[test]
fn failed_booking_rolls_back_the_task_and_inbox_decision_together() {
    let home = Home::new();
    let s = home.open();
    proposal(&s, "15:15", 45);
    let c = s
        .add_candidate("資料確認", "meeting", Some("meeting-B"))
        .unwrap()
        .unwrap();
    let mut r = request();
    r.as_object_mut().unwrap().remove("title");
    r["candidate_id"] = json!(c.id);
    let reader = home.sql();
    reader
        .execute_batch(
            "CREATE TRIGGER test_booking_failure BEFORE INSERT ON work_records
        WHEN NEW.kind='booking' BEGIN SELECT RAISE(ABORT, 'simulated booking failure'); END;",
        )
        .unwrap();
    let view = compare(&s, &r);
    assert_eq!(option(&view, "brief")["can_apply"], true);
    let before = version(&reader);
    reject(&s, "work_accept", accept(&r, &view, "brief"));
    assert_eq!(s.get_candidate(&c.id).unwrap().status, "open");
    assert_eq!(version(&reader), before);
}

#[test]
fn an_open_delivery_without_any_remaining_work_still_needs_submission_confirmation() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    delivery(&s, &[], &at(DAY, "17:00"), 0, true);
    let r = request();
    let view = compare(&s, &r);
    assert_eq!(option(&view, "decline")["deadlines"][0]["status"], "verify");
    assert!(view["max_safe_min"].is_null() && view["earliest_safe"].is_null());
    assert!(!view["warnings"].as_array().unwrap().is_empty());
    for choice in ["full", "brief", "later"] {
        let o = option(&view, choice);
        assert_eq!(o["safe"], false, "{o}");
        assert_eq!(o["risk"], true, "{o}");
        reject(&s, "work_accept", accept(&r, &view, choice));
    }
}

#[test]
fn revising_an_estimate_does_not_release_the_already_promised_time_slot() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let mut r = request();
    let view = compare(&s, &r);
    let accepted = call(&s, "work_accept", accept(&r, &view, "later"));
    let t = s
        .get_task(accepted["task"]["id"].as_str().unwrap())
        .unwrap();
    s.adjust_estimate(&t.id, 10, Some(30), t.state.as_str())
        .unwrap();
    let plan = capacity::plan(&s, DAY).unwrap();
    assert_eq!(plan.slots.len(), 1);
    assert_eq!(plan.slots[0].start, "16:30");
    assert_eq!(plan.slots[0].end, "16:40");
    assert_eq!(plan.booking_holds.len(), 1);
    assert_eq!(plan.booking_holds[0].start, "16:40");
    assert_eq!(plan.booking_holds[0].end, "17:00");
    assert_eq!(plan.reserved_min, 20);
    assert!(plan.booking_alerts.is_empty());
    r["title"] = json!("追加のレビュー");
    // Even the last 15 minutes remain reserved until the promise is changed.
    r["later"] = json!("16:45");
    r["full_min"] = json!(15);
    let revised = compare(&s, &r);
    assert_eq!(option(&revised, "later")["can_apply"], false);
    let mut apply = accept(&r, &revised, "later");
    apply["acknowledge_risk"] = json!(true);
    reject(&s, "work_accept", apply);
    s.adjust_estimate(&t.id, 45, Some(10), t.state.as_str())
        .unwrap();
    let invalid = capacity::plan(&s, DAY).unwrap();
    assert!(invalid.slots.is_empty());
    assert_eq!(invalid.overflow, vec![t.id.clone()]);
    assert!(!invalid.booking_alerts.is_empty());
}

#[test]
fn a_fixed_slot_prevents_suggesting_work_that_only_fits_after_it_or_not_at_all() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "16:00", json!([]));
    let mut r = request();
    r["later"] = json!("15:15");
    let result = compare(&s, &r);
    call(&s, "work_accept", accept(&r, &result, "later"));
    let extra = task(&s, "時間枠に入らない作業", 30, DAY);
    let view = call(&s, "work_brief", json!({"date":DAY}));
    assert_eq!(view["capacity"]["overflow"], json!([extra]));
    assert!(view["next_task"].is_null());
    assert_eq!(view["brief"]["decision"]["kind"], "slot");
    day(&s, DAY, "15:00", "17:00", json!([]));
    assert!(call(&s, "work_brief", json!({"date":DAY}))["next_task"].is_null());
    let fits = task(&s, "今できる作業", 15, DAY);
    assert_eq!(
        call(&s, "work_brief", json!({"date":DAY}))["next_task"]["id"],
        fits
    );
}

#[test]
fn other_work_on_the_same_delivery_can_fill_the_gap_before_the_reply() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let a = task(&s, "先方の納期を反映", 45, DAY);
    wait(&s, &a, Some(&at(DAY, "15:15")));
    let b = task(&s, "表紙を準備", 15, DAY);
    delivery(&s, &[&a, &b], &at(DAY, "16:00"), 0, true);
    let view = compare(&s, &request());
    let d = &option(&view, "decline")["deadlines"][0];
    assert_eq!(d["finish"], "16:00", "{d}");
    assert_eq!(d["latest"], "15:15", "{d}");
    assert_eq!(d["late_min"], 0);
    let plan = capacity::plan(&s, DAY).unwrap();
    assert_eq!(plan.slots[0].id, b);
    assert_eq!(plan.slots[0].end, "15:15");
    assert_eq!(plan.reservations[0].id, a);
    assert_eq!(plan.reservations[0].start, "15:15");
}

#[test]
fn attaching_a_new_booking_keeps_its_own_due_date_and_updates_the_delivery_forecast() {
    let home = Home::new();
    let s = home.open();
    let (existing, _, due) = proposal(&s, "15:15", 45);
    let mut r = request();
    r["delivery_id"] = due["id"].clone();
    r["expected_delivery_revision"] = json!(due["revision"].as_i64().unwrap()+1);
    reject(&s, "work_compare", json!({"request":r}));
    r["expected_delivery_revision"] = due["revision"].clone();
    r["due"] = json!("2099-01-06");
    let view = compare(&s, &r);
    assert_eq!(option(&view, "decline")["deadlines"][0]["finish"], "16:00");
    let later = option(&view, "later");
    assert_eq!(later["deadlines"][0]["finish"], "17:00", "{later}");
    let result = call(&s, "work_accept", accept(&r, &view, "later"));
    let t = s.get_task(result["task"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(t.plan_date.as_deref(), Some(DAY));
    assert_eq!(t.due.as_deref(), Some("2099-01-06"));
    let portfolio = call(&s, "work_portfolio", json!({}));
    let linked = &portfolio["deliveries"][0];
    assert_eq!(linked["id"], due["id"]);
    let ids = linked["task_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&json!(existing)) && ids.contains(&json!(t.id)));
    let plan = capacity::plan(&s, DAY).unwrap();
    assert_eq!(plan.slots.len(), 1);
    assert_eq!(plan.slots[0].id, t.id);
    assert_eq!(plan.slots[0].end, "17:00");
    assert_eq!(plan.deadlines[0].finish.as_deref(), Some("17:00"));
    assert_eq!(plan.deadlines[0].late_min, Some(0));
}
