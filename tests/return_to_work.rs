//! The same snapshots and receipts are used by the dashboard and MCP.
mod work_support;
use dayloop::{commitment, model::State, store::Store, util};
use serde_json::{json, Value};
use work_support::*;

const NEXT: &str = "2099-01-06";
const AFTER: &str = "2099-01-07";
fn preview(s: &Store, id: &str) -> Value {
    call(s, "work_carry_preview", json!({"id":id}))
}
fn args(id: &str, o: &Value) -> Value {
    confirmed(json!({"id":id,"reason":"休暇から復帰","to":o["date"],"revision":o["revision"]}))
}
fn version(conn: &rusqlite::Connection) -> i64 {
    conn.query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap()
}
fn off(s: &Store, date: &str) {
    write(
        s,
        "work_day",
        json!({"date":date,"start":"09:00","end":"18:00","busy":[],
        "off":true,"expected_revision":0}),
    );
}

#[test]
fn preview_is_read_only_and_the_only_successor_inherits_all_obligations() {
    let home = Home::new();
    let s = home.open();
    day(&s, NEXT, "15:00", "18:00", meeting());
    let other = task(&s, "先約", 20, NEXT);
    let first = write(
        &s,
        "work_entry",
        json!({"title":"見積条件を確認する","date":DAY,
        "estimate_min":25,"due":NEXT,"requested_at":format!("{NEXT}T16:00")}),
    );
    let id = first["task"]["id"].as_str().unwrap();
    let d = delivery(&s, &[id], &at(NEXT, "17:00"), 0, true);
    let c = wait(&s, id, Some(&at(NEXT, "15:15")));
    let reader = home.sql();
    let before = version(&reader);
    let p = preview(&s, id);
    assert_eq!(p["default_target"], "next");
    let next = &p["next"];
    assert_eq!(next["date"], NEXT);
    assert_eq!(next["available_min"], 130, "{p}");
    for word in ["相手待ち", "A社", "提出期限", "回答希望", "16:00"] {
        assert!(next["warnings"].to_string().contains(word), "{p}");
    }
    assert_eq!(before, version(&reader));
    let v = args(id, next);
    let saved = call(&s, "work_carry", v.clone());
    assert_eq!(saved, call(&s, "work_carry", v));
    let child = saved["task"]["id"].as_str().unwrap();
    assert_ne!(id, child);
    assert_eq!(s.tasks_for_day(NEXT).unwrap().len(), 2);
    assert_eq!(s.get_task(&other).unwrap().state, State::Planned);
    let old = s.get_task(id).unwrap();
    assert_eq!(old.state, State::Carried);
    assert_eq!(old.state_reason.as_deref(), Some("休暇から復帰"));
    let t = s.get_task(child).unwrap();
    assert_eq!(t.carried_from.as_deref(), Some(id));
    assert_eq!(
        (t.carried_count, t.due.as_deref(), t.estimate_min),
        (1, Some(NEXT), Some(25))
    );
    assert_eq!(commitment::blockers(&s).unwrap()[child][0]["id"], c["id"]);
    let view = call(&s, "work_portfolio", json!({}));
    assert_eq!(view["requested_at"][child], first["requested_at"]);
    assert_eq!(view["deliveries"][0]["id"], d["id"]);
    assert!(view["deliveries"][0]["lineage_ids"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == child));
}

#[test]
fn no_automatic_past_destination_and_no_intermediate_days_in_legacy_tools() {
    let home = Home::new();
    let s = home.open();
    let today = util::today();
    day(&s, &today, "09:00", "18:00", json!([]));
    let old = task(&s, "以前の仕事", 25, "2000-01-03");
    let p = preview(&s, &old);
    assert_eq!(p["default_target"], "today");
    assert_eq!(p["today"]["date"], today);
    let result = call(&s, "carry_over", json!({"id":old,"reason":"復帰"}));
    assert_eq!(result["plan_date"], today);
    assert_eq!(result["carried_count"], 1);
    assert!(s.get_day("2000-01-04").unwrap().is_none());
    assert_eq!(s.tasks_for_day(&today).unwrap().len(), 1);
}

#[test]
fn revising_an_old_record_and_resuming_via_the_cli_have_distinct_dates() {
    let home = Home::new();
    let s = home.open();
    let today = util::today();
    day(&s, &today, "09:00", "18:00", json!([]));
    let old = task(&s, "記録の訂正", 20, "2000-01-03");
    let resume = task(&s, "再開する作業", 30, "2000-01-03");
    s.revise_task(&old, "carry", Some("waiting")).unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_dayloop"))
        .args(["revise", &resume, "carry", "--reason", "waiting"])
        .env("DAYLOOP_HOME", &home.path)
        .current_dir(&home.path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let recorded = s.tasks_for_day("2000-01-04").unwrap();
    let current = s.tasks_for_day(&today).unwrap();
    assert_eq!((recorded.len(), current.len()), (1, 1));
    assert_eq!(recorded[0].carried_from.as_ref(), Some(&old));
    assert_eq!(current[0].carried_from.as_ref(), Some(&resume));
    assert_eq!(current[0].carried_count, 1);
}

#[test]
fn rejected_and_failed_moves_leave_the_original_day_untouched() {
    let home = Home::new();
    let s = home.open();
    day(&s, NEXT, "09:00", "18:00", json!([]));
    let id = task(&s, "移動", 25, DAY);
    let shown = preview(&s, &id);
    let old = args(&id, &shown["next"]);
    day(&s, NEXT, "09:00", "09:10", json!([]));
    reject(&s, "work_carry", old);
    let now = preview(&s, &id);
    assert_eq!(now["next"]["shortage_min"], 15);
    let action = args(&id, &now["next"]);
    for (key, bad) in [
        ("to", json!("2000-01-04")),
        ("to", json!(AFTER)),
        ("reason", json!("   ")),
        ("confirmed", json!(false)),
    ] {
        let mut changed = action.clone();
        changed[key] = bad;
        reject(&s, "work_carry", changed);
    }
    let conn = home.sql();
    conn.execute_batch(
        "CREATE TRIGGER reject_receipt BEFORE INSERT ON work_operations
        BEGIN SELECT RAISE(ABORT,'simulated failure'); END;",
    )
    .unwrap();
    reject(&s, "work_carry", action.clone());
    assert_eq!(s.get_task(&id).unwrap().state, State::Planned);
    assert!(s.tasks_for_day(NEXT).unwrap().is_empty());
    conn.execute_batch("DROP TRIGGER reject_receipt").unwrap();
    call(&s, "work_carry", action);
    assert_eq!(s.tasks_for_day(NEXT).unwrap().len(), 1);
}

#[test]
fn closure_and_days_off_cannot_be_selected_even_by_replaying_an_earlier_preview() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "戻る", 25, DAY);
    let original = preview(&s, &id);
    off(&s, NEXT);
    day(&s, AFTER, "09:00", "18:00", json!([]));
    let done = task(&s, "処理済み", 10, AFTER);
    call(&s, "finish_task", json!({"id":done}));
    assert!(s.close_day_with_journal(AFTER).unwrap().closed);
    let path = home.path.join("days").join(format!("{AFTER}.md"));
    let old = std::fs::read(&path).unwrap();
    reject(&s, "work_carry", args(&id, &original["next"]));
    for (to, status) in [(NEXT, "off"), (AFTER, "closed"), (DAY, "past")] {
        let p = call(&s, "work_carry_preview", json!({"id":id,"to":to}));
        assert_eq!(p["next"]["date"], "2099-01-08", "{p}");
        assert_eq!(p["manual"]["status"], status);
        assert_eq!(p["manual"]["can_move"], false);
        assert!(s.carry_over(&id, "復帰", to, None).is_err());
    }
    assert_eq!(old, std::fs::read(path).unwrap());
    assert_eq!(s.get_task(&id).unwrap().state, State::Planned);
}

#[test]
fn the_limit_needs_an_actual_deadline_change() {
    let home = Home::new();
    let s = home.open();
    let mut t = s
        .add_task(
            "持ち越し上限",
            Some("2099-01-12"),
            Some(25),
            "manual",
            None,
            Some(DAY),
        )
        .unwrap();
    for d in [NEXT, AFTER, "2099-01-08"] {
        t = s.carry_over(&t.id, "復帰", d, None).unwrap();
    }
    let p = preview(&s, &t.id);
    assert_eq!(p["next"]["can_move"], false);
    reject(&s, "work_carry", args(&t.id, &p["next"]));
    assert!(s
        .carry_over(&t.id, "復帰", "2099-01-09", Some("2099-01-12"))
        .is_err());
    let revised = call(
        &s,
        "work_carry_preview",
        json!({"id":t.id,"reschedule_due":"2099-01-13"}),
    );
    let mut v = args(&t.id, &revised["next"]);
    v["reschedule_due"] = json!("2099-01-13");
    let result = call(&s, "work_carry", v);
    assert_eq!(result["task"]["carried_count"], 1);
    assert_eq!(result["task"]["due"], "2099-01-13");
    assert_eq!(
        s.get_task(&t.id).unwrap().due.as_deref(),
        Some("2099-01-12")
    );
}
