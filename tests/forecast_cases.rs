//! A forward-looking plan must not invent time on an unknown day or move
//! work without the exact reviewed proposal. No live calendars are involved.
mod work_support;
use dayloop::{model::Event, store::Store};
use serde_json::{json, Value};
use work_support::*;

const TUE: &str = "2099-01-06";
const WED: &str = "2099-01-07";
const THU: &str = "2099-01-08";
const FRI: &str = "2099-01-09";
const SAT: &str = "2099-01-10";
const SUN: &str = "2099-01-11";
const NEXT: &str = "2099-01-12";

fn forecast(s: &Store) -> Value {
    let v = call(s, "work_forecast", json!({"date":DAY}));
    assert_eq!(v["date"], DAY);
    assert!(v["revision"].as_str().is_some_and(|r| !r.is_empty()));
    v
}
fn rows<'a>(view: &'a Value, key: &str) -> &'a [Value] {
    view[key]
        .as_array()
        .unwrap_or_else(|| panic!("missing {key} in {view}"))
}
fn on<'a>(v: &'a Value, date: &str) -> &'a Value {
    rows(v, "days")
        .iter()
        .find(|r| r["date"] == date)
        .unwrap_or_else(|| panic!("missing {date} in {v}"))
}
fn placed<'a>(v: &'a Value, id: &str) -> Vec<&'a Value> {
    rows(v, "days")
        .iter()
        .flat_map(|d| rows(d, "slots"))
        .filter(|x| x["task_id"] == id)
        .collect()
}
fn version(reader: &rusqlite::Connection) -> i64 {
    reader
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .unwrap()
}
fn busy(start: &str, end: &str) -> Value {
    json!([{"start":start,"end":end,"subject":"打合せ"}])
}
fn wed_work(s: &Store) -> String {
    day(s, WED, "15:00", "16:30", busy("15:00", "16:30"));
    let t = s
        .add_task(
            "水曜の提出資料",
            Some(WED),
            Some(90),
            "manual",
            None,
            Some(WED),
        )
        .unwrap();
    delivery(s, &[&t.id], &at(WED, "16:30"), 0, true);
    t.id
}

fn prepare(s: &Store) -> (String, Value, Value) {
    day(s, TUE, "09:00", "10:30", json!([]));
    let id = wed_work(s);
    let v = forecast(s);
    let choice = rows(&v, "suggestions")
        .iter()
        .find(|p| p["task_id"] == id && p["to"] == TUE)
        .unwrap_or_else(|| panic!("no Tuesday slot: {v}"));
    assert_eq!(choice["kind"], "move");
    assert_eq!(choice["from"], WED);
    assert_eq!(choice["minutes"], 90);
    assert_eq!(choice["start"], "09:00");
    assert_eq!(choice["end"], "10:30");
    assert!(choice["reason"].as_str().is_some_and(|s| !s.is_empty()));
    let args = confirmed(
        json!({"date":DAY,"revision":v["revision"],"suggestion_id":choice["id"],"reason":"水曜の会議前に準備する"}),
    );
    (id, v, args)
}

#[test]
fn a_ninety_minute_wednesday_gap_can_be_filled_on_tuesday_exactly_once() {
    let home = Home::new();
    let s = home.open();
    let (id, v, args) = prepare(&s);
    let reader = home.sql();
    let before = version(&reader);
    assert_eq!(on(&v, WED)["shortage_min"], 90);
    assert_eq!(on(&v, TUE)["remaining_min"], 90);
    assert!(rows(&v, "risks")
        .iter()
        .any(|r| r["task_id"] == id && r["date"] == WED));
    assert_eq!(forecast(&s)["revision"], v["revision"]);
    let mut canceled = args.clone();
    canceled["confirmed"] = json!(false);
    reject(&s, "work_advance", canceled);
    assert!(s.tasks_for_day(TUE).unwrap().is_empty());
    assert_eq!(
        version(&reader),
        before,
        "a preview or cancellation wrote to the ledger"
    );

    let result = call(&s, "work_advance", args.clone());
    assert_eq!(result["task"]["id"], id);
    assert_eq!(result["from"], WED);
    assert_eq!(result["to"], TUE);
    assert_eq!(s.get_task(&id).unwrap().plan_date.as_deref(), Some(TUE));
    assert_eq!(s.get_task(&id).unwrap().due.as_deref(), Some(WED));
    assert_eq!(s.get_task(&id).unwrap().carried_count, 0);
    assert_eq!(s.tasks_for_day(TUE).unwrap().len(), 1);
    assert!(s.tasks_for_day(WED).unwrap().is_empty());
    let after = version(&reader);
    assert_eq!(call(&s, "work_advance", args.clone()), result);
    let mut different = args.clone();
    different["reason"] = json!("別の判断");
    reject(&s, "work_advance", different);
    let mut repeated = args;
    repeated["op_id"] = json!(uid());
    reject(&s, "work_advance", repeated);
    assert_eq!(version(&reader), after);
    let fresh = forecast(&home.open());
    assert_eq!(on(&fresh, WED)["shortage_min"], 0);
    assert_eq!(on(&fresh, TUE)["remaining_min"], 0);
    assert_eq!(placed(&fresh, &id).len(), 1);
    assert!(rows(&fresh, "suggestions")
        .iter()
        .all(|p| p["task_id"] != id));
}

#[test]
fn a_new_meeting_on_the_target_day_invalidates_an_offer_seen_in_another_window() {
    let home = Home::new();
    let s = home.open();
    let (id, v, args) = prepare(&s);
    let other = home.open();
    day(&other, TUE, "09:00", "10:30", busy("09:00", "09:01"));
    reject(&s, "work_advance", args);
    assert_eq!(s.get_task(&id).unwrap().plan_date.as_deref(), Some(WED));
    let now = forecast(&s);
    assert_ne!(now["revision"], v["revision"]);
    assert_eq!(on(&now, TUE)["remaining_min"], 89);
    assert!(rows(&now, "suggestions").iter().all(|p| p["task_id"] != id));
}

#[test]
fn a_failed_move_record_rolls_back_the_task_and_the_receipt() {
    let home = Home::new();
    let s = home.open();
    let (id, v, args) = prepare(&s);
    let reader = home.sql();
    reader
        .execute_batch(
            "CREATE TRIGGER stop_advance BEFORE INSERT ON work_records
        WHEN NEW.kind='advance' BEGIN SELECT RAISE(ABORT,'test advance failure'); END;",
        )
        .unwrap();
    let before = version(&reader);
    reject(&s, "work_advance", args.clone());
    assert_eq!(version(&reader), before);
    assert_eq!(s.get_task(&id).unwrap().plan_date.as_deref(), Some(WED));
    assert!(s.tasks_for_day(TUE).unwrap().is_empty());
    assert_eq!(forecast(&s)["revision"], v["revision"]);
    let receipts: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM work_operations WHERE op_id=?1",
            [args["op_id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(receipts, 0);
}

#[test]
fn coverage_excludes_unknown_partial_failed_closed_and_off_days_but_allows_working_saturday() {
    let home = Home::new();
    let s = home.open();
    s.replace_calendar(TUE, vec![], "sample", "partial")
        .unwrap();
    s.replace_calendar(WED, vec![], "sample", "failed").unwrap();
    write(
        &s,
        "work_day",
        json!({"date":THU,"expected_revision":0,"start":"09:00","end":"18:00","off":true,"busy":[]}),
    );
    day(&s, FRI, "09:00", "18:00", json!([]));
    assert!(s.close_day_status(FRI).unwrap().closed);
    day(&s, SAT, "11:00", "12:00", json!([]));
    day(&s, NEXT, "09:00", "10:00", busy("09:00", "10:00"));
    let t = task(&s, "来週月曜の連絡資料", 60, NEXT);
    let v = forecast(&s);
    assert_eq!(v["through"], "2099-01-18");
    assert_eq!(rows(&v, "days").len(), 14);
    assert_eq!(on(&v, SUN)["week"], "this");
    assert_eq!(on(&v, NEXT)["week"], "next");
    for (d, status) in [
        (DAY, "unknown"),
        (TUE, "partial"),
        (WED, "failed"),
        (THU, "off"),
        (FRI, "closed"),
        (SUN, "off"),
    ] {
        let entry = on(&v, d);
        assert_eq!(entry["status"], status, "{entry}");
        assert!(rows(entry, "free").is_empty());
        assert!(rows(entry, "slots").is_empty());
        if matches!(status, "unknown" | "partial" | "failed") {
            assert!(
                entry["available_min"].is_null() && entry["remaining_min"].is_null(),
                "{entry}"
            );
        }
    }
    assert_eq!(on(&v, SAT)["available_min"], 60);
    assert_eq!(on(&v, SAT)["status"], "confirmed");
    let changes: Vec<_> = rows(&v, "suggestions")
        .iter()
        .filter(|p| p["task_id"] == t)
        .collect();
    assert!(!changes.is_empty(), "{v}");
    assert!(changes.iter().all(|p| p["to"] == SAT));
}

fn event(day: &str, start: String, end: String) -> Event {
    Event {
        date: day.into(),
        entry_id: uid(),
        subject: "架空の会議".into(),
        start,
        end,
        location: None,
        organizer: None,
        is_organizer: false,
        source: "local".into(),
        synced_at: at(DAY, "08:00"),
    }
}

#[test]
fn overlapping_and_overnight_events_are_clipped_once_and_boundary_minutes_are_usable() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", json!([]));
    day(&s, TUE, "09:00", "12:00", json!([]));
    for date in [DAY, TUE] {
        let mut events = vec![event(date, at(DAY, "17:00"), at(TUE, "09:15"))];
        if date == DAY {
            events.push(event(date, at(DAY, "16:45"), at(DAY, "17:30")));
        } else {
            events.push(event(date, at(TUE, "09:10"), at(TUE, "09:30")));
        }
        s.upsert_events(date, events).unwrap();
    }
    let before = task(&s, "会議の開始まで", 105, DAY);
    let after = task(&s, "会議の終了から", 150, TUE);
    let v = forecast(&s);
    assert_eq!(on(&v, DAY)["busy_min"], 75);
    assert_eq!(on(&v, TUE)["busy_min"], 30);
    for (date, id, a, b) in [
        (DAY, before, "15:00", "16:45"),
        (TUE, after, "09:30", "12:00"),
    ] {
        let slot = placed(&v, &id);
        assert_eq!(slot.len(), 1, "{v}");
        assert_eq!(slot[0]["start"], a);
        assert_eq!(slot[0]["end"], b);
        assert_eq!(on(&v, date)["remaining_min"], 0);
        assert_eq!(on(&v, date)["shortage_min"], 0);
    }
}

#[test]
fn only_explicitly_divisible_work_can_use_two_short_intervals() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "11:00", busy("09:45", "10:15"));
    let id = task(&s, "分割できるか確認", 90, DAY);
    let original = forecast(&s);
    assert_eq!(on(&original, DAY)["available_min"], 90);
    assert!(placed(&original, &id).is_empty());
    assert!(rows(&original, "risks").iter().any(|r| r["task_id"] == id));
    write(
        &s,
        "work_dependency",
        json!({"task_id":id,"predecessor_ids":[],"continuous":false,
        "expected_revision":0,"evidence":"節ごとに進めてよい"}),
    );
    let allowed = forecast(&s);
    let parts = placed(&allowed, &id);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["start"], "09:00");
    assert_eq!(parts[0]["end"], "09:45");
    assert_eq!(parts[1]["start"], "10:15");
    assert_eq!(parts[1]["end"], "11:00");
    assert_eq!(on(&allowed, DAY)["shortage_min"], 0);
    delivery(&s, &[&id], &at(DAY, "11:00"), 0, true);
    assert!(
        placed(&forecast(&s), &id).is_empty(),
        "a continuous submission still requires a single slot"
    );
}

#[test]
fn a_predecessor_on_wednesday_cannot_be_bypassed_by_a_tuesday_move() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "09:00", "10:30", json!([]));
    day(&s, WED, "09:00", "10:00", json!([]));
    let first = task(&s, "承認手順を確認", 60, WED);
    let next = task(&s, "承認後の処理", 90, WED);
    write(
        &s,
        "work_dependency",
        json!({"task_id":next,"predecessor_ids":[first],"continuous":true,
        "expected_revision":0,"evidence":"手順確認が先"}),
    );
    let v = forecast(&s);
    assert_eq!(placed(&v, &first).len(), 1);
    assert!(rows(&v, "risks").iter().any(|r| r["task_id"] == next));
    assert!(
        rows(&v, "suggestions").iter().all(|p| p["task_id"] != next),
        "{v}"
    );
    assert_eq!(s.get_task(&next).unwrap().plan_date.as_deref(), Some(WED));
}

#[test]
fn waiting_capacity_is_reserved_once_and_is_not_available_for_another_move() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "09:00", "11:00", json!([]));
    let waiting = task(&s, "受領後の提案書", 60, TUE);
    wait(&s, &waiting, Some(&at(TUE, "09:30")));
    delivery(&s, &[&waiting], &at(TUE, "10:30"), 0, true);
    let extra = wed_work(&s);
    day(&s, THU, "09:00", "12:00", json!([]));
    let v = forecast(&s);
    let reserved = placed(&v, &waiting);
    assert_eq!(reserved.len(), 1, "{v}");
    assert_eq!(reserved[0]["tentative"], true);
    assert_eq!(reserved[0]["start"], "09:30");
    assert_eq!(reserved[0]["end"], "10:30");
    assert_eq!(on(&v, TUE)["reserved_min"], 60);
    assert_eq!(on(&v, TUE)["remaining_min"], 60);
    assert_eq!(on(&v, THU)["remaining_min"], 180);
    assert!(
        rows(&v, "suggestions")
            .iter()
            .all(|p| p["task_id"] != extra),
        "{v}"
    );
}

#[test]
fn missing_release_never_turns_a_held_interval_into_a_move_target() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "09:00", "10:30", json!([]));
    let t = task(&s, "先方の回答待ち", 90, TUE);
    wait(&s, &t, None);
    delivery(&s, &[&t], &at(TUE, "10:30"), 0, true);
    wed_work(&s);
    let v = forecast(&s);
    assert!(on(&v, TUE)["remaining_min"].is_null());
    assert_eq!(on(&v, TUE)["reserved_min"], 90);
    assert_eq!(placed(&v, &t).len(), 1);
    assert!(rows(&v, "suggestions").is_empty());
}

#[test]
fn an_approved_partial_move_preserves_the_total_and_requires_the_first_part() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "10:00", "11:30", json!([]));
    day(&s, WED, "14:00", "15:30", json!([]));
    let id = task(&s, "資料を準備", 180, WED);
    let d = delivery(&s, &[&id], &at(WED, "16:00"), 0, false);
    let v = forecast(&s);
    let p = &v["suggestions"][0];
    assert_eq!(p["kind"], "part", "{v}");
    assert_eq!(p["minutes"], 90);
    let result = write(
        &s,
        "work_advance",
        json!({"date":DAY,"revision":v["revision"],
        "suggestion_id":p["id"],"reason":"準備を二日に分ける"}),
    );
    let part = &result["task"];
    assert_eq!(part["estimate_min"], 90);
    assert_eq!(part["plan_date"], TUE);
    assert_eq!(s.get_task(&id).unwrap().estimate_min, Some(90));
    let after = forecast(&s);
    assert_eq!(on(&after, WED)["shortage_min"], 0);
    assert_eq!(on(&after, WED)["reserved_min"], 90);
    let updated = call(&s, "work_portfolio", json!({}))["deliveries"][0].clone();
    assert_eq!(d["deadline"], updated["deadline"]);
    assert!(updated["task_ids"]
        .as_array()
        .unwrap()
        .contains(&part["id"]));
    reject(&s, "start_task", json!({"id":id}));
    call(&s, "finish_task", json!({"id":part["id"]}));
    call(&s, "start_task", json!({"id":id}));
}

#[test]
fn same_cutoff_accumulates_the_deficit_even_when_afternoon_is_free() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "09:00", "18:00", json!([]));
    for n in 1..=3 {
        let id = task(&s, &format!("午前の提出{n}"), 60, TUE);
        delivery(&s, &[&id], &at(TUE, "10:00"), 0, true);
    }
    let v = forecast(&s);
    assert_eq!(on(&v, TUE)["shortage_min"], 120);
    assert_eq!(rows(&v, "risks").len(), 2);
}

#[test]
fn a_split_never_takes_the_only_unbroken_hour_from_another_task() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "09:00", "10:30", json!([]));
    day(&s, WED, "09:00", "11:00", busy("10:00", "10:30"));
    let a = task(&s, "分けられる資料", 120, WED);
    write(
        &s,
        "work_dependency",
        json!({"task_id":a,"predecessor_ids":[],"continuous":false,
        "expected_revision":0,"evidence":"章ごとに分けられる"}),
    );
    let b = task(&s, "通しの確認", 60, WED);
    let v = forecast(&s);
    let p = &v["suggestions"][0];
    assert_eq!(p["minutes"], 90, "{v}");
    write(
        &s,
        "work_advance",
        json!({"date":DAY,"revision":v["revision"],
        "suggestion_id":p["id"],"reason":"最初の章を先に作る"}),
    );
    let after = forecast(&s);
    assert!(rows(&after, "risks").is_empty(), "{after}");
    assert_eq!(placed(&after, &b)[0]["start"], "09:00");
    assert_eq!(placed(&after, &a)[0]["start"], "10:30");
}

#[test]
fn a_successors_deadline_protects_its_preparation_time() {
    let home = Home::new();
    let s = home.open();
    day(&s, TUE, "09:00", "12:00", json!([]));
    let other = task(&s, "短い作業", 10, TUE);
    let first = task(&s, "集計", 30, TUE);
    let last = task(&s, "提出", 30, TUE);
    delivery(&s, &[&last], &at(TUE, "10:00"), 0, true);
    write(
        &s,
        "work_dependency",
        json!({"task_id":last,"predecessor_ids":[first],"continuous":true,
        "expected_revision":0,"evidence":"集計結果が必要"}),
    );
    let v = forecast(&s);
    assert_eq!(placed(&v, &first)[0]["start"], "09:00");
    assert_eq!(placed(&v, &other)[0]["start"], "10:00");
    assert!(rows(&v, "risks").is_empty());
}

#[test]
fn a_completed_import_on_saturday_still_needs_an_explicit_shift() {
    let home = Home::new();
    let s = home.open();
    s.replace_calendar(SAT, vec![], "fixture", "complete")
        .unwrap();
    let cal = call(&s, "work_calendar", json!({"date":SAT}));
    assert_eq!(cal["status"], "off");
    assert_eq!(cal["import_status"], "complete");
    let req = json!({"request":{"date":SAT,"title":"レビュー","start":"15:00",
           "requested_by":"16:00","full_min":30,"brief_min":15,"later":"16:30"}});
    let closed = call(&s, "work_compare", req.clone());
    assert!(rows(&closed, "options")
        .iter()
        .all(|o| o["can_apply"] == false));
    day(&s, SAT, "09:00", "17:00", json!([]));
    let open = call(&s, "work_compare", req);
    assert!(rows(&open, "options")
        .iter()
        .any(|o| o["can_apply"] == true));
}

#[test]
fn delayed_booking_holds_the_remaining_minutes_but_does_not_release_its_successor() {
    let home = Home::new();
    let s = home.open();
    let (id, _, args) = prepare(&s);
    call(&s, "work_advance", args);
    let other = task(&s, "提出後の共有", 20, TUE);
    write(
        &s,
        "work_dependency",
        json!({"task_id":other,"predecessor_ids":[id],"continuous":true,
        "expected_revision":0,"evidence":"決裁後に連絡"}),
    );
    day(&s, TUE, "09:40", "12:00", json!([]));
    for started in [false, true] {
        if started {
            call(&s, "start_task", json!({"id":id}));
        }
        let v = forecast(&s);
        assert!(placed(&v, &id).is_empty());
        assert!(placed(&v, &other).is_empty());
        assert_eq!(on(&v, TUE)["reserved_min"], 50);
        assert!(on(&v, TUE)["shortage_min"].is_null());
    }
}

#[test]
fn a_shorter_horizon_starts_at_the_requested_day_without_reopening_earlier_days() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "11:00", json!([]));
    let extra = wed_work(&s);
    let v = call(&s, "work_forecast", json!({"date":WED}));
    assert_eq!(v["through"], "2099-01-18");
    assert_eq!(rows(&v, "days").len(), 12);
    assert_eq!(rows(&v, "days")[0]["date"], WED);
    assert!(rows(&v, "suggestions")
        .iter()
        .all(|p| p["task_id"] != extra));
}
