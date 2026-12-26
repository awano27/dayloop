//! Isolated durable-ledger invariants; no Outlook, Teams, Jev, or user data.
use dayloop::{
    commitment::{self, dispatch},
    model::State,
    store::Store,
};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Mutex};
static LOCK: Mutex<()> = Mutex::new(());
struct Home {
    dir: PathBuf,
    old: Option<String>,
    _guard: std::sync::MutexGuard<'static, ()>,
}
impl Home {
    fn new() -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old = std::env::var("DAYLOOP_HOME").ok();
        let dir = std::env::temp_dir().join(format!("dayloop-commitment-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("DAYLOOP_HOME", &dir);
        Self {
            dir,
            old,
            _guard: guard,
        }
    }
    fn store(&self) -> Store {
        Store::open().unwrap()
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        match &self.old {
            Some(v) => std::env::set_var("DAYLOOP_HOME", v),
            None => std::env::remove_var("DAYLOOP_HOME"),
        };
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
fn register(store: &Store, op: &str, extra: Value) -> Value {
    let mut args = json!({"op_id":op,"request":"レビュー依頼","counterparty":"担当者","reply_due":"2099-01-05T12:00:00+09:00","next_check":"2099-01-05T12:00:00+09:00","source":"manual","source_ref":"request-A","evidence":"依頼原文"});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    dispatch(store, "commitment_register", &args).unwrap()["commitment"].clone()
}
fn ingest(store: &Store, id: &str, event: &str, kind: &str, when: &str, extra: Value) -> Value {
    let mut args = json!({"source":"fixture","external_id":event,"kind":kind,"occurred_at":when,"commitment_id":id,"source_ref":format!("sample/{event}"),"evidence":format!("原文 {event}")});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    dispatch(store, "commitment_ingest", &args).unwrap()["update"].clone()
}
fn apply(store: &Store, op: &str, update: &Value, revision: i64) -> Value {
    dispatch(
        store,
        "commitment_apply",
        &json!({"op_id":op,"update_id":update["id"],"expected_revision":revision,"confirmed":true}),
    )
    .unwrap()["commitment"]
        .clone()
}

#[test]
fn past_daily_cutoff_includes_afternoon_and_excludes_next_midnight() {
    let home = Home::new();
    let store = home.store();
    let afternoon = register(&store, "past-afternoon", json!({"next_check":"2020-01-06T15:00:00+09:00"}));
    register(&store, "next-midnight", json!({"next_check":"2020-01-07T00:00:00+09:00"}));
    let at = commitment::day_cutoff("2020-01-06").unwrap();
    let questions = commitment::due_questions(&store, &at).unwrap();
    assert_eq!(questions.len(), 1, "past day must include its afternoon only: {at}");
    assert_eq!(questions[0]["target_id"], afternoon["id"]);
}

#[test]
fn future_daily_cutoff_does_not_advance_the_real_clock() {
    let before = chrono::Utc::now();
    let at = chrono::DateTime::parse_from_rfc3339(&commitment::day_cutoff("2100-01-01").unwrap()).unwrap().with_timezone(&chrono::Utc);
    let after = chrono::Utc::now();
    assert!(before <= at && at <= after, "future day must use the actual instant: {at}");
}

#[test]
fn todays_daily_cutoff_is_due_exactly_at_the_confirmation_instant() {
    let home = Home::new();
    let store = home.store();
    let c = register(&store, "today-boundary", json!({"next_check":"2026-10-03T15:00:00+09:00"}));
    for (instant, expected_count) in [
        ("2026-10-03T05:59:59.999999999Z", 0),
        ("2026-10-03T06:00:00Z", 1),
        ("2026-10-03T06:00:00.000000001Z", 1),
    ] {
        let at = chrono::DateTime::parse_from_rfc3339(instant).unwrap().with_timezone(&chrono::Utc);
        let cutoff = commitment::day_cutoff_at("2026-10-03", at).unwrap();
        assert_eq!(chrono::DateTime::parse_from_rfc3339(&cutoff).unwrap().with_timezone(&chrono::Utc), at);
        let questions = commitment::due_questions(&store, &cutoff).unwrap();
        assert_eq!(questions.len(), expected_count, "instant={instant}");
        if expected_count == 1 {
            assert_eq!(questions[0]["target_id"], c["id"]);
        }
        // Looking at tomorrow must not bring tomorrow's clock forward either.
        let future = commitment::day_cutoff_at("2026-10-04", at).unwrap();
        assert_eq!(future, cutoff);
    }
}

#[test]
fn past_jst_day_includes_its_final_nanosecond_only() {
    let home = Home::new();
    let store = home.store();
    let last = register(&store, "last-nanosecond", json!({"next_check":"2026-10-03T23:59:59.999999999+09:00"}));
    register(&store, "next-midnight", json!({"next_check":"2026-10-04T00:00:00+09:00"}));
    let at = chrono::DateTime::parse_from_rfc3339("2026-10-03T15:00:00Z").unwrap().with_timezone(&chrono::Utc);
    let cutoff = commitment::day_cutoff_at("2026-10-03", at).unwrap();
    assert_eq!(cutoff, "2026-10-03T14:59:59.999999999Z");
    let questions = commitment::due_questions(&store, &cutoff).unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0]["target_id"], last["id"]);
    assert!(commitment::day_cutoff_at("invalid", at).is_err());
}

#[test]
fn ledger_plan_confirmation_refuses_unanswered_commitments() {
    let home = Home::new();
    let store = home.store();
    register(&store, "pending-plan", json!({"next_check":"2020-01-06T00:00:00+09:00"}));
    let revision = store.plan_revision("2020-01-06").unwrap();
    assert!(store.confirm_plan("2020-01-06", Some(&revision)).is_err(), "ledger must enforce confirmation prerequisites itself");
    assert!(store.get_day("2020-01-06").unwrap().is_none());
}

#[test]
fn ledger_plan_confirmation_refuses_unanswered_source_proposals() {
    let home = Home::new();
    let store = home.store();
    let c = register(&store, "future-plan", json!({}));
    ingest(&store, c["id"].as_str().unwrap(), "unapproved-deadline", "deadline_change", "2026-01-01T00:00:00Z", json!({"next_check":"2100-01-01T09:00:00+09:00"}));
    let revision = store.plan_revision("2020-01-06").unwrap();
    assert!(store.confirm_plan("2020-01-06", Some(&revision)).is_err(), "pending proposal must block confirmation even with a future wait");
    assert!(store.get_day("2020-01-06").unwrap().is_none());
}
#[test]
fn lifecycle_persists_closure_restart_and_does_not_complete_work() {
    let home = Home::new();
    let store = home.store();
    let day = "2020-01-06";
    let work = store
        .add_task("レビューに依存する仕事", None, None, "manual", None, None)
        .unwrap();
    let registered = register(
        &store,
        "register",
        json!({"related_task_ids":[work.id],"blocked_task_ids":[work.id]}),
    );
    let id = registered["id"].as_str().unwrap();
    assert!(commitment::blocked_task_ids(&store)
        .unwrap()
        .contains(&work.id));
    assert!(
        commitment::due_questions(&store, "2099-01-05T11:59:59+09:00")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        commitment::due_count(&store, "2099-01-05T12:00:00+09:00").unwrap(),
        1
    );
    let change = ingest(
        &store,
        id,
        "deadline",
        "deadline_change",
        "2020-01-07T09:00:00Z",
        json!({"reply_due":"2099-01-08T12:00:00+09:00","next_check":"2099-01-08T12:00:00+09:00"}),
    );
    // Even future promises surface incoming proposals, but never auto-apply.
    assert_eq!(
        commitment::due_count(&store, "2020-01-07T10:00:00Z").unwrap(),
        1
    );
    let changed = apply(&store, "apply-deadline", &change, 1);
    assert_eq!(changed["revision"], 2);
    assert!(commitment::due_questions(&store, "2099-01-08T02:59:59Z")
        .unwrap()
        .is_empty());
    let q = commitment::due_questions(&store, "2099-01-08T03:00:00Z").unwrap();
    assert_eq!(q.len(), 1);
    assert!(q[0]["options"][0]["tool"].is_null());
    store.close_day(day).unwrap().unwrap();
    let closed = store.get_day(day).unwrap().unwrap().closed_at;
    drop(store);
    let store = home.store();
    let reopened = dispatch(
        &store,
        "commitment_list",
        &json!({"at":"2099-01-07T00:00:00Z"}),
    )
    .unwrap();
    assert_eq!(reopened["commitments"][0]["id"], id);
    assert_eq!(
        reopened["commitments"][0]["next_check"],
        changed["next_check"]
    );
    let reply = ingest(
        &store,
        id,
        "reply",
        "reply",
        "2020-01-08T09:00:00Z",
        json!({"request":"修正箇所をご確認ください"}),
    );
    let replied = apply(&store, "apply-reply", &reply, 2);
    assert_eq!(replied["status"], "replied");
    assert_eq!(store.get_task(&work.id).unwrap().state, State::Backlog);
    assert!(commitment::blocked_task_ids(&store).unwrap().is_empty());
    let next = store
        .add_task("修正を反映する", None, None, "manual", None, None)
        .unwrap();
    let checked=dispatch(&store,"commitment_check",&json!({"op_id":"review-reply","commitment_id":id,"expected_revision":3,"confirmed":true,"action":"acknowledge","evidence":"返答の内容を確認","next_check":"2099-01-09T12:00:00+09:00","next_task_id":next.id})).unwrap();
    assert_eq!(checked["commitment"]["status"], "replied");
    assert_eq!(store.get_task(&next.id).unwrap().state, State::Backlog);
    let settled=dispatch(&store,"commitment_check",&json!({"op_id":"settle","commitment_id":id,"expected_revision":4,"confirmed":true,"action":"settle","evidence":"修正完了と相手の了承"})).unwrap();
    assert_eq!(settled["commitment"]["status"], "settled");
    assert_eq!(store.get_day(day).unwrap().unwrap().closed_at, closed);
    let history = dispatch(&store, "commitment_history", &json!({"commitment_id":id})).unwrap();
    assert_eq!(history["decisions"].as_array().unwrap().len(), 5);
    assert_eq!(
        history["decisions"][1]["before"]["next_check"],
        registered["next_check"]
    );
    assert_eq!(
        history["decisions"][1]["after"]["next_check"],
        changed["next_check"]
    );
}
#[test]
fn source_and_operation_identities_are_idempotent_and_conflict_checked() {
    let home = Home::new();
    let store = home.store();
    let first = register(&store, "reg", json!({}));
    let again = register(&store, "reg", json!({}));
    assert_eq!(first, again);
    let conflict = json!({"op_id":"reg","request":"別の仕事","counterparty":"担当者","next_check":"2099-01-01T00:00:00Z","source":"manual","evidence":"原文"});
    assert!(dispatch(&store, "commitment_register", &conflict).is_err());
    let id = first["id"].as_str().unwrap();
    let a = ingest(
        &store,
        id,
        "event",
        "deadline_change",
        "2020-01-01T09:00:00Z",
        json!({"next_check":"2099-02-01T09:00:00Z"}),
    );
    let b = ingest(
        &store,
        id,
        "event",
        "deadline_change",
        "2020-01-01T09:00:00Z",
        json!({"next_check":"2099-02-01T09:00:00Z"}),
    );
    assert_eq!(a, b);
    let args = json!({"op_id":"apply","update_id":a["id"],"expected_revision":1,"confirmed":true});
    let applied = dispatch(&store, "commitment_apply", &args).unwrap();
    assert_eq!(
        applied,
        dispatch(&store, "commitment_apply", &args).unwrap()
    );
    let conflict = json!({"source":"fixture","external_id":"event","kind":"deadline_change","occurred_at":"2020-01-01T09:00:00Z","commitment_id":id,"next_check":"2099-03-01T09:00:00Z","evidence":"違う原文"});
    assert!(dispatch(&store, "commitment_ingest", &conflict).is_err());
    assert_eq!(
        dispatch(&store, "commitment_history", &json!({"commitment_id":id})).unwrap()["decisions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
#[test]
fn stale_question_and_old_source_update_are_rejected_atomically() {
    let home = Home::new();
    let store = home.store();
    let first = register(&store, "reg", json!({"next_check":"2020-01-01T00:00:00Z"}));
    let id = first["id"].as_str().unwrap();
    let stale = commitment::due_questions(&store, "2020-01-01T00:00:00Z").unwrap()[0]["options"][2]
        ["args"]
        .clone();
    let newer = ingest(
        &store,
        id,
        "new",
        "deadline_change",
        "2020-01-03T00:00:00Z",
        json!({"next_check":"2099-02-01T00:00:00Z"}),
    );
    apply(&store, "new", &newer, 1);
    let mut stale = stale;
    stale["confirmed"] = json!(true);
    stale["evidence"] = json!("古い画面");
    assert!(dispatch(&store, "commitment_check", &stale)
        .unwrap_err()
        .to_string()
        .contains("stale"));
    let old = ingest(
        &store,
        id,
        "old",
        "deadline_change",
        "2020-01-02T00:00:00Z",
        json!({"next_check":"2099-01-01T00:00:00Z"}),
    );
    let args = json!({"op_id":"old","update_id":old["id"],"expected_revision":2,"confirmed":true});
    assert!(dispatch(&store, "commitment_apply", &args)
        .unwrap_err()
        .to_string()
        .contains("old"));
    let mut reject = args;
    reject["action"] = json!("reject");
    reject["evidence"] = json!("既に新しい期限で確定している");
    let rejected = dispatch(&store, "commitment_apply", &reject).unwrap();
    assert_eq!(
        rejected["commitment"]["next_check"],
        "2099-02-01T00:00:00.000000000Z"
    );
    assert_eq!(rejected["commitment"]["revision"], 3);
}
#[test]
fn older_source_cannot_replace_manual_confirmation_schedule() {
    let home = Home::new();
    let store = home.store();
    let c = register(&store, "reg", json!({}));
    let id = c["id"].as_str().unwrap();
    dispatch(&store,"commitment_check",&json!({"op_id":"defer","commitment_id":id,"expected_revision":1,"confirmed":true,"action":"defer","evidence":"最新の判断","next_check":"2099-03-01T00:00:00Z"})).unwrap();
    let old = ingest(
        &store,
        id,
        "old",
        "deadline_change",
        "2020-01-01T00:00:00Z",
        json!({"next_check":"2099-01-01T00:00:00Z"}),
    );
    assert!(dispatch(
        &store,
        "commitment_apply",
        &json!({"op_id":"old","update_id":old["id"],"expected_revision":2,"confirmed":true})
    )
    .unwrap_err()
    .to_string()
    .contains("manual"));
    assert_eq!(
        dispatch(&store, "commitment_list", &json!({})).unwrap()["commitments"][0]["next_check"],
        "2099-03-01T00:00:00.000000000Z"
    );
}
#[test]
fn equal_titles_remain_distinct_and_unlinked_updates_need_manual_selection() {
    let home = Home::new();
    let store = home.store();
    let a = register(&store, "A", json!({"source_ref":"A"}));
    let b = register(&store, "B", json!({"source_ref":"B"}));
    assert_ne!(a["id"], b["id"]);
    let update=dispatch(&store,"commitment_ingest",&json!({"source":"fixture","external_id":"unlinked","kind":"reply","request":"レビュー依頼","occurred_at":"2020-01-01T00:00:00Z","evidence":"返答"})).unwrap();
    assert_eq!(update["candidates"].as_array().unwrap().len(), 2);
    let args = json!({"op_id":"link","update_id":update["update"]["id"],"expected_revision":1,"confirmed":true});
    assert!(dispatch(&store, "commitment_apply", &args)
        .unwrap_err()
        .to_string()
        .contains("ambiguous"));
    let mut chosen = args;
    chosen["commitment_id"] = a["id"].clone();
    dispatch(&store, "commitment_apply", &chosen).unwrap();
    let list = dispatch(&store, "commitment_list", &json!({})).unwrap();
    let commitments = list["commitments"].as_array().unwrap();
    assert_eq!(
        commitments.iter().find(|v| v["id"] == b["id"]).unwrap()["status"],
        "waiting"
    );
}
#[test]
fn carry_descendants_preserve_promise_identity_without_task_writes() {
    let home = Home::new();
    let store = home.store();
    let task = store
        .add_task(
            "依存する仕事",
            None,
            None,
            "manual",
            None,
            Some("2020-01-01"),
        )
        .unwrap();
    let c = register(
        &store,
        "reg",
        json!({"related_task_ids":[task.id],"blocked_task_ids":[task.id]}),
    );
    let carried = store
        .carry_over(&task.id, "相手待ち", "2020-01-02", None)
        .unwrap();
    let list = dispatch(&store, "commitment_list", &json!({})).unwrap();
    assert_eq!(list["commitments"][0]["id"], c["id"]);
    assert!(list["commitments"][0]["related_task_ids"]
        .as_array()
        .unwrap()
        .contains(&json!(carried.id)));
    assert!(commitment::blocked_task_ids(&store)
        .unwrap()
        .contains(&carried.id));
    assert_eq!(store.get_task(&task.id).unwrap().state, State::Carried);
}
#[test]
fn unavailable_and_partial_sync_never_mean_absence_or_erase_due_work() {
    let home = Home::new();
    let store = home.store();
    register(&store, "reg", json!({"next_check":"2020-01-01T00:00:00Z"}));
    for status in ["unavailable", "partial", "failed"] {
        dispatch(&store,"commitment_sync",&json!({"op_id":status,"source":"fixture","status":status,"at":"2020-01-02T00:00:00Z","evidence":"取得できた範囲は不明"})).unwrap();
    }
    let list = dispatch(
        &store,
        "commitment_list",
        &json!({"at":"2020-01-02T00:00:00Z"}),
    )
    .unwrap();
    assert_eq!(list["commitments"][0]["status"], "waiting");
    assert_eq!(list["questions"].as_array().unwrap().len(), 1);
    assert_eq!(list["sync"].as_array().unwrap().len(), 3);
}
#[test]
fn new_request_and_cancellation_are_explicit_and_input_validation_is_strict() {
    let home = Home::new();
    let store = home.store();
    let args = json!({"source":"fixture","external_id":"new","kind":"new_request","occurred_at":"2020-01-01T00:00:00Z","request":"レビュー","counterparty":"同僚","next_check":"2099-01-01T09:00:00+09:00","evidence":"依頼"});
    let update = dispatch(&store, "commitment_ingest", &args).unwrap();
    assert!(
        dispatch(&store, "commitment_list", &json!({})).unwrap()["commitments"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let mut apply_args =
        json!({"op_id":"apply","update_id":update["update"]["id"],"expected_revision":0});
    assert!(dispatch(&store, "commitment_apply", &apply_args).is_err());
    apply_args["confirmed"] = json!(true);
    let c = dispatch(&store, "commitment_apply", &apply_args).unwrap()["commitment"].clone();
    assert_eq!(c["next_check"], "2099-01-01T00:00:00.000000000Z");
    let cancel = ingest(
        &store,
        c["id"].as_str().unwrap(),
        "cancel",
        "cancellation",
        "2020-01-02T00:00:00Z",
        json!({}),
    );
    assert_eq!(
        dispatch(&store, "commitment_list", &json!({})).unwrap()["commitments"][0]["status"],
        "waiting"
    );
    let cancelled = apply(&store, "cancel", &cancel, 1);
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled["next_check"].is_null());
    let mut invalid = args.clone();
    invalid["external_id"] = json!("invalid");
    invalid["next_check"] = json!("2099-01-01");
    assert!(dispatch(&store, "commitment_ingest", &invalid).is_err());
    invalid["next_check"] = Value::Null;
    assert!(dispatch(&store, "commitment_ingest", &invalid).is_err());
    invalid["next_check"] = json!("2099-01-01T00:00:00Z");
    invalid["surprise"] = json!(true);
    assert!(dispatch(&store, "commitment_ingest", &invalid).is_err());
}
#[test]
fn populated_legacy_migration_is_additive_and_repeatable() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE tasks(id TEXT PRIMARY KEY,title TEXT);INSERT INTO tasks VALUES('old','既存仕事');CREATE TABLE days(date TEXT PRIMARY KEY,closed_at TEXT);INSERT INTO days VALUES('2020-01-01','closed');").unwrap();
    commitment::migrate(&conn).unwrap();
    commitment::migrate(&conn).unwrap();
    assert_eq!(
        conn.query_row("SELECT title FROM tasks WHERE id='old'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "既存仕事"
    );
    assert_eq!(
        conn.query_row("SELECT closed_at FROM days", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "closed"
    );
}
#[test]
fn failing_migration_rolls_back_all_new_objects_and_preserves_legacy() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE tasks(id TEXT PRIMARY KEY,title TEXT);INSERT INTO tasks VALUES('old','既存仕事');CREATE VIEW commitment_updates AS SELECT 1 AS id;").unwrap();
    assert!(commitment::migrate(&conn).is_err());
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name='commitments'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row("SELECT title FROM tasks", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "既存仕事"
    );
}

#[test]
fn source_events_decisions_and_sync_history_cannot_be_rewritten() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    commitment::migrate(&conn).unwrap();
    conn.execute_batch("INSERT INTO commitment_updates VALUES('event','fixture','external',NULL,'2020-01-01T00:00:00Z','{}'); INSERT INTO commitment_decisions VALUES('decision','promise','event','reply',NULL,'{}','verified','2020-01-02T00:00:00Z'); INSERT INTO commitment_syncs VALUES('sync','fixture','failed','2020-01-01T00:00:00Z','unavailable'); INSERT INTO commitment_rejections VALUES('other-event','no matching request','2020-01-02T00:00:00Z');").unwrap();
    for table in [
        "commitment_updates",
        "commitment_decisions",
        "commitment_syncs",
        "commitment_rejections",
    ] {
        assert!(conn.execute(&format!("DELETE FROM {table}"), []).is_err());
        let id_column = if table == "commitment_rejections" {
            "update_id"
        } else {
            "id"
        };
        assert!(conn
            .execute(&format!("UPDATE {table} SET {id_column}='replacement'"), [])
            .is_err());
        assert_eq!(
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

#[test]
fn unlinked_no_match_rejection_is_auditable_and_does_not_create_a_promise() {
    let home = Home::new();
    let store = home.store();
    let input = json!({"source":"fixture","external_id":"unknown-change","kind":"deadline_change","occurred_at":"2020-01-01T00:00:00Z","next_check":"2099-01-01T00:00:00Z","evidence":"対象の依頼が存在しない変更"});
    let update = dispatch(&store, "commitment_ingest", &input).unwrap();
    let questions = commitment::due_questions(&store, "2020-01-02T00:00:00Z").unwrap();
    assert_eq!(questions.len(), 1);
    let mut reject = questions[0]["options"][2]["args"].clone();
    assert_eq!(reject["expected_revision"], 0);
    assert!(reject.get("commitment_id").is_none());
    reject["confirmed"] = json!(true);
    reject["evidence"] = json!("本人が追跡対象なしと確認");
    let rejected = dispatch(&store, "commitment_apply", &reject).unwrap();
    assert_eq!(rejected["update"]["status"], "rejected");
    assert_eq!(rejected["update"]["id"], update["update"]["id"]);
    assert_eq!(
        rejected,
        dispatch(&store, "commitment_apply", &reject).unwrap()
    );
    assert_eq!(
        commitment::due_count(&store, "2020-01-02T00:00:00Z").unwrap(),
        0
    );
    let list = dispatch(&store, "commitment_list", &json!({})).unwrap();
    assert!(list["commitments"].as_array().unwrap().is_empty());
    assert_eq!(list["rejected_updates"].as_array().unwrap().len(), 1);
    assert_eq!(
        dispatch(&store, "commitment_ingest", &input).unwrap()["update"]["status"],
        "rejected"
    );
}

#[test]
fn old_reply_without_explicit_schedule_preserves_newer_manual_schedule() {
    let home = Home::new();
    let store = home.store();
    let c = register(&store, "reg", json!({}));
    let id = c["id"].as_str().unwrap();
    dispatch(&store,"commitment_check",&json!({"op_id":"defer","commitment_id":id,"expected_revision":1,"confirmed":true,"action":"defer","evidence":"本人が最新の確認日時を指定","next_check":"2099-03-01T00:00:00Z"})).unwrap();
    let reply = ingest(
        &store,
        id,
        "historic-reply",
        "reply",
        "2020-01-01T00:00:00Z",
        json!({"request":"以前の返答の内容"}),
    );
    let c = apply(&store, "historic-reply", &reply, 2);
    assert_eq!(c["status"], "replied");
    assert_eq!(c["next_check"], "2099-03-01T00:00:00.000000000Z");
}

#[test]
fn monitor_reports_only_recent_polling_on_the_same_ledger_and_method() {
    use dayloop::reminders::{reserve,snooze,status,tick,watch_tick};
    let h=Home::new();
    let store=h.store();
    let c=register(&store,"monitor",json!({}));
    let now=chrono::DateTime::parse_from_rfc3339("2099-01-05T12:00:00+09:00").unwrap().to_utc();
    let minute=chrono::Duration::minutes(1);
    let state=|t| status(&store,"file",t).unwrap()["state"].clone();
    assert_eq!(state(now),"unknown");
    let args=json!({"id":c["id"],"expected_revision":c["revision"],"expected_next_check":c["next_check"],"expected_notice":null});
    let saved=reserve(&store,&args,"file",now).unwrap();
    assert_eq!(saved["monitor"]["state"],"unknown");
    assert!(reserve(&store,&args,"file",now+minute).is_err());
    assert_eq!(tick(&store,"file",now+minute).unwrap(),0);
    assert_eq!(state(now+minute),"unknown");
    assert_eq!(watch_tick(&store,"file",now+minute*2).unwrap(),0);
    assert_eq!(state(now+minute),"unknown");
    assert_eq!(state(now+minute*4),"running");
    assert_eq!(status(&store,"toast",now+minute*3).unwrap()["state"],"unknown");
    assert_eq!(state(now+minute*4+chrono::Duration::seconds(1)),"unknown");
    assert_eq!(status(&store,"none",now+minute*3).unwrap()["state"],"disabled");
    std::env::set_var("DAYLOOP_HOME",h.dir.join("other"));
    assert_eq!(status(&Store::open().unwrap(),"file",now+minute*3).unwrap()["state"],"unknown");
    std::env::set_var("DAYLOOP_HOME",&h.dir);
    assert_eq!(watch_tick(&store,"file",now+minute*29).unwrap(),0);
    assert!(!dayloop::paths::notify_file_path().exists());
    assert_eq!(watch_tick(&h.store(),"file",now+minute*30).unwrap(),1);
    assert_eq!(watch_tick(&store,"file",now+minute*31).unwrap(),0);
    let mut again=args.clone();
    again["expected_notice"]=status(&store,"file",now+minute*31).unwrap()["requests"][c["id"].as_str().unwrap()].clone();
    assert_eq!(reserve(&store,&again,"file",now+minute*31).unwrap()["monitor"]["state"],"running");
    snooze(&store,None,60,now+minute*32).unwrap();
    assert_eq!(state(now+minute*33),"paused");
    assert_eq!(watch_tick(&store,"file",now+minute*62).unwrap(),0);
    assert_eq!(watch_tick(&store,"none",now+minute*92).unwrap(),0);
    assert_eq!(state(now+minute*92),"unknown");
    assert_eq!(watch_tick(&h.store(),"file",now+minute*100).unwrap(),1);
    assert_eq!(watch_tick(&h.store(),"file",now+minute*101).unwrap(),0);
    assert_eq!(std::fs::read_to_string(dayloop::paths::notify_file_path()).unwrap().lines().count(),2);
    let current=&dayloop::tools::dispatch(&store,"get_today",&json!({"date":"2099-01-05"}))["commitments"];
    assert_eq!(current[0]["next_check"],c["next_check"]);
    assert_eq!(current[0]["reply_due"],c["reply_due"]);
    assert_eq!(current[0]["revision"],c["revision"]);
}

#[test]
fn a_rejected_delivery_write_never_touches_the_notification_sink() {
    let h=Home::new();
    let s=h.store();
    register(&s,"rejected-notice",json!({}));
    let now=chrono::DateTime::parse_from_rfc3339("2099-01-05T12:00:00+09:00").unwrap().to_utc();
    let db=rusqlite::Connection::open(h.dir.join("dayloop.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_reminder BEFORE INSERT ON reminder_delivery
        BEGIN SELECT RAISE(ABORT,'simulated failure'); END;").unwrap();
    assert!(dayloop::reminders::watch_tick(&s,"file",now).is_err());
    assert!(!dayloop::paths::notify_file_path().exists());
    db.execute_batch("DROP TRIGGER fail_reminder;").unwrap();
    assert_eq!(dayloop::reminders::watch_tick(&s,"file",now).unwrap(),1);
    assert_eq!(dayloop::reminders::watch_tick(&h.store(),"file",now).unwrap(),0);
    assert_eq!(std::fs::read_to_string(dayloop::paths::notify_file_path()).unwrap().lines().count(),1);
}

#[test]
fn simultaneous_pollers_deliver_a_due_appointment_once() {
    use dayloop::reminders::watch_tick;
    let h=Home::new();
    let store=h.store();
    register(&store,"parallel-monitor",json!({}));
    let now=chrono::DateTime::parse_from_rfc3339("2099-01-05T12:00:00+09:00").unwrap().to_utc();
    let gate=std::sync::Arc::new(std::sync::Barrier::new(2));
    let threads:Vec<_>=(0..2).map(|_|{
        let gate=gate.clone();
        std::thread::spawn(move||{
            let s=Store::open().unwrap();
            gate.wait();
            watch_tick(&s,"file",now).unwrap()
        })
    }).collect();
    assert_eq!(threads.into_iter().map(|t| t.join().unwrap()).sum::<usize>(),1);
    assert_eq!(std::fs::read_to_string(dayloop::paths::notify_file_path()).unwrap().lines().count(),1);
}

#[test]
fn reminder_boundary_restart_sleep_snooze_and_reschedule() {
    use dayloop::reminders::{snooze, tick};
    let h = Home::new();
    let store = h.store();
    let c = register(&store, "notice", json!({}));
    let now = chrono::DateTime::parse_from_rfc3339("2099-01-05T12:00:00+09:00")
        .unwrap()
        .to_utc();
    let minute = chrono::Duration::minutes(1);
    assert_eq!(tick(&store, "file", now - minute).unwrap(), 0);
    assert_eq!(tick(&store, "none", now).unwrap(), 0);
    assert_eq!(tick(&store, "file", now).unwrap(), 1);
    assert_eq!(tick(&h.store(), "file", now + minute).unwrap(), 0);
    snooze(&store, c["id"].as_str(), 30, now).unwrap();
    assert_eq!(tick(&store, "file", now + minute * 29).unwrap(), 0);
    assert_eq!(tick(&store, "file", now + minute * 30).unwrap(), 1);
    dispatch(&store,"commitment_check",&json!({"op_id":"notice-defer","commitment_id":c["id"],
        "expected_revision":1,"confirmed":true,"action":"defer","next_check":"2099-01-05T13:00:00+09:00",
        "evidence":"new time"})).unwrap();
    snooze(&store, None, 90, now).unwrap();
    assert_eq!(tick(&store, "file", now + minute * 61).unwrap(), 0);
    assert_eq!(tick(&h.store(), "file", now + minute * 200).unwrap(), 1);
    assert_eq!(tick(&store, "file", now + minute * 201).unwrap(), 0);
    let text = std::fs::read_to_string(dayloop::paths::notify_file_path()).unwrap();
    assert_eq!(text.lines().count(), 3);
    assert!(text.contains("レビュー依頼"));
    assert_eq!(
        commitment::due_count(&store, "2099-01-05T14:00:00+09:00").unwrap(),
        1
    );
}

#[test]
fn failed_reminder_retries_and_settled_promises_are_quiet() {
    let h = Home::new();
    let s = h.store();
    let c = register(&s, "notice", json!({}));
    let now = chrono::DateTime::parse_from_rfc3339("2099-01-05T14:00:00+09:00")
        .unwrap()
        .to_utc();
    let path = dayloop::paths::notify_file_path();
    std::fs::create_dir(&path).unwrap();
    assert!(dayloop::reminders::watch_tick(&s, "file", now).is_err());
    assert_eq!(dayloop::reminders::status(&s,"file",now).unwrap()["state"],"unknown");
    std::fs::remove_dir(path).unwrap();
    assert_eq!(dayloop::reminders::tick(&s, "file", now).unwrap(), 1);
    dayloop::reminders::snooze(&s, c["id"].as_str(), 0, now).unwrap();
    dispatch(
        &s,
        "commitment_check",
        &json!({"op_id":"notice-settle","commitment_id":c["id"],
        "expected_revision":1,"confirmed":true,"action":"settle","evidence":"finished"}),
    )
    .unwrap();
    assert_eq!(dayloop::reminders::tick(&s, "file", now).unwrap(), 0);
}

#[test]
fn privacy_scopes_destinations_and_audit_are_separate() {
    use dayloop::{jev, privacy};
    let h = Home::new();
    let mut p = privacy::Permissions::default();
    p.sources.insert("github".into());
    p.save().unwrap();
    assert!(privacy::allows("github"));
    assert!(!privacy::allows("teams"));
    assert!(!privacy::ai_allowed("", false));
    p.ai_endpoint = Some(jev::TYPESAFE_ROUTE.into());
    p.save().unwrap();
    assert!(privacy::ai_allowed("", false));
    assert!(!privacy::ai_allowed("", true));
    assert!(!privacy::ai_allowed("https://example.invalid", false));
    p.body = true;
    p.save().unwrap();
    assert!(privacy::ai_allowed("", true));
    privacy::log_ai("title", "attempt").unwrap();
    let history = privacy::history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["destination"], "https://api.typesafe.ai");
    assert_eq!(history[0].as_object().unwrap().len(), 4);
    std::fs::write(h.dir.join("permissions.toml"), "bad").unwrap();
    assert!(!privacy::ai_allowed("", false));
    assert!(!privacy::allows("github"));
}

#[test]
fn remaining_time_packs_work_without_rewriting_the_ledger() {
    use chrono::{Local, TimeZone};
    use dayloop::{capacity, config::Schedule, model::Event};
    let h = Home::new();
    let store = h.store();
    let date = "2026-12-14";
    let now = Local.with_ymd_and_hms(2026, 12, 14, 16, 0, 0).unwrap();
    let task = |s: &str, m| {
        store
            .add_task(s, None, m, "manual", None, Some(date))
            .unwrap()
    };
    let tasks = [
        task("長い作業", Some(90)),
        task("短い作業", Some(30)),
        task("報告", Some(45)),
        task("未見積", None),
        task("待ち", Some(60)),
    ];
    let event = |a: &str, b: &str| Event {
        entry_id: a.into(),
        date: date.into(),
        start: a.into(),
        end: b.into(),
        subject: "test".into(),
        location: None,
        organizer: None,
        is_organizer: false,
        source: "fixture".into(),
        synced_at: date.into(),
    };
    let events = [
        event("09:00", "10:00"),
        event("16:30", "16:50"),
        event("16:35", "17:15"),
        event("bad", "end"),
    ];
    let blocked = vec![tasks[4].id.clone()];
    let calc = |events: &[Event], at| {
        capacity::calculate(date, &tasks, events, &blocked, at, &Schedule::default()).unwrap()
    };
    let p = calc(&events, now.naive_local());
    assert_eq!((p.free_min, p.busy_min, p.largest_gap_min), (75, 45, 45));
    assert_eq!(
        (
            p.estimated_min,
            p.shortage_min,
            p.waiting_count,
            p.invalid_events
        ),
        (165, 90, 1, 1)
    );
    assert_eq!(p.unestimated, [tasks[3].id.clone()]);
    assert_eq!(p.overflow, [tasks[0].id.clone()]);
    assert_eq!(p.first(&tasks, &blocked).unwrap().id, tasks[1].id);
    assert_eq!(p.slots[1].start, "17:15");
    assert_eq!(p.slots[1].end, "18:00");
    assert_eq!(calc(&[], now.naive_local()).free_min, 120);
    assert_eq!(
        calc(&[], now.naive_local() + chrono::Duration::hours(3)).free_min,
        0
    );
    let overnight = event(
        &now.to_utc().to_rfc3339(),
        &(now + chrono::Duration::hours(10)).to_rfc3339(),
    );
    assert_eq!(calc(&[overnight], now.naive_local()).free_min, 0);
    assert_eq!(store.open_tasks_for_day(date).unwrap().len(), 5);
}

#[test]
fn followup_draft_is_read_only_and_manual_reply_is_atomic() {
    use dayloop::followup::{draft, record_reply};
    let h = Home::new();
    let s = h.store();
    let c = register(&s, "reply-manual", json!({}));
    let before = dispatch(&s, "commitment_list", &json!({})).unwrap();
    let text = draft(&s, c["id"].as_str().unwrap()).unwrap();
    assert_eq!(text["sent"], false);
    assert!(text["draft"].as_str().unwrap().contains("レビュー依頼"));
    let mut args = json!({"op_id":"reply-op","confirmed":true,"commitment_id":c["id"],"expected_revision":9,
        "occurred_at":chrono::Utc::now().to_rfc3339(),"evidence":"received feedback"});
    assert!(record_reply(&s, &args).is_err());
    assert_eq!(dispatch(&s, "commitment_list", &json!({})).unwrap(), before);
    args["expected_revision"] = json!(1);
    let result = record_reply(&s, &args).unwrap();
    assert_eq!(result["commitment"]["status"], "replied");
    assert_eq!(result, record_reply(&s, &args).unwrap());
    assert!(draft(&s, c["id"].as_str().unwrap()).is_err());
}

#[test]
fn local_detection_needs_identity_time_and_context_and_preserves_ambiguity() {
    use dayloop::followup::detect;
    let h = Home::new();
    let store = h.store();
    let c = register(
        &store,
        "one",
        json!({"counterparty":"田中さん","request":"見積書の回答"}),
    );
    let at = (chrono::Utc::now() + chrono::Duration::seconds(1)).to_rfc3339();
    let ingest = |id: &str, from: &str, title: &str, when: &str| {
        detect(&store, "fixture-mail", id, from, title, when, None)
    };
    assert!(!ingest("wrong-sender", "佐藤", "RE: 見積書", &at).unwrap());
    assert!(!ingest("wrong-time", "田中", "RE: 見積書", "2020-01-01T00:00:00Z").unwrap());
    assert!(!ingest("wrong-title", "田中", "RE: 設計書", &at).unwrap());
    assert!(ingest("unique", "田中", "RE: 見積書", &at).unwrap());
    assert!(!ingest("unique", "田中", "RE: 見積書", &at).unwrap());
    assert!(ingest("unique", "田中", "RE: 見積書（修正版）", &at).is_err());
    register(
        &store,
        "two",
        json!({"counterparty":"田中","request":"見積書の回答"}),
    );
    assert!(ingest("ambiguous", "田中", "RE: 見積書", &at).unwrap());
    let list = dispatch(&store, "commitment_list", &json!({})).unwrap();
    let updates = list["pending_updates"].as_array().unwrap();
    assert_eq!(updates.len(), 2);
    assert_eq!(
        updates
            .iter()
            .find(|u| u["external_id"] == "unique")
            .unwrap()["commitment_id"],
        c["id"]
    );
    assert!(updates
        .iter()
        .find(|u| u["external_id"] == "ambiguous")
        .unwrap()["commitment_id"]
        .is_null());
    assert!(list["commitments"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["status"] == "waiting"));
}

#[test]
fn mail_and_teams_propose_replies_without_completing_work() {
    use dayloop::{chat, graph_office, intake};
    let h = Home::new();
    let s = h.store();
    let task = s
        .add_task(
            "レビュー結果を反映",
            None,
            None,
            "manual",
            None,
            Some("2099-01-05"),
        )
        .unwrap();
    let c = register(
        &s,
        "mail",
        json!({"request":"見積書","counterparty":"田中","blocked_task_ids":[task.id]}),
    );
    let now = chrono::Local::now();
    let at = (now + chrono::Duration::seconds(1)).to_rfc3339();
    let messages = json!({"value":[{"id":"msg1","receivedDateTime":at,"subject":"RE: 見積書",
        "from":{"emailAddress":{"name":"田中"}}}]});
    let mails = graph_office::parse_messages(&messages.to_string()).unwrap();
    let loaded = graph_office::Loaded {
        mails,
        events: vec![],
    };
    for dry_run in [true, false, false] {
        intake::ingest(
            &s,
            &loaded,
            &Default::default(),
            now - chrono::Duration::days(1),
            now,
            dry_run,
        )
        .unwrap();
        assert_eq!(
            commitment::due_count(&s, &at).unwrap(),
            usize::from(!dry_run)
        );
    }
    let batch = chat::parse_batch(
        &json!({"value":[{"id":"19:chat","topic":"見積書",
        "lastMessagePreview":{"id":"m1","from":{"user":{"displayName":"田中"}},
          "createdDateTime":at,"body":{"content":"見積書をお送りします","contentType":"text"}}}]})
        .to_string(),
    )
    .unwrap();
    intake::chat_live::ingest_with_replies(&s, &batch).unwrap();
    let list = dispatch(&s, "commitment_list", &json!({})).unwrap();
    assert_eq!(
        list["pending_updates"].as_array().unwrap().len(),
        2,
        "{list}"
    );
    assert_eq!(list["commitments"][0]["status"], "waiting");
    assert_eq!(list["pending_updates"][0]["commitment_id"], c["id"]);
    assert_eq!(s.get_task(&task.id).unwrap().state, State::Planned);
}

#[test]
fn rules_expose_reuse_allow_pause_and_count_only_reviewed_errors() {
    use dayloop::{graph, learning, util};
    let h = Home::new();
    let s = h.store();
    let date = util::today();
    let task = |day: &str| {
        s.add_task("朝の確認", None, None, "manual", None, Some(day))
            .unwrap()
    };
    let first = task("2020-01-06");
    s.transition(&first.id, State::InProgress, None, None)
        .unwrap();
    let second = task(&date);
    assert_eq!(graph::apply_known_tasks(&s, &date).unwrap(), 1);
    assert_eq!(graph::apply_known_tasks(&s, &date).unwrap(), 0);
    let v = learning::view(&s, &date).unwrap();
    assert_eq!(v["metrics"]["reuse"], 1);
    assert!(v["metrics"]["error_pct"].is_null());
    assert_eq!(v["activity"][0]["entity_id"], second.id);
    let r = v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "title")
        .unwrap();
    let feedback = json!({"activity_id":v["activity"][0]["id"],"correct":false,"confirmed":true});
    learning::review(&s, &feedback).unwrap();
    assert!(learning::review(&s, &feedback).is_err());
    let mut change = json!({"confirmed":true,"edge_id":r["edge_id"],"support":r["support"],"choice":"done","reason":"要確認"});
    assert!(learning::edit(&s, &change).is_err());
    change["choice"] = json!("ask");
    learning::edit(&s, &change).unwrap();
    assert!(learning::edit(&s, &change).is_err());
    let newer = task(&date);
    assert_eq!(graph::apply_known_tasks(&s, &date).unwrap(), 0);
    assert_eq!(s.get_task(&newer.id).unwrap().state, State::Planned);
    assert_eq!(s.get_task(&second.id).unwrap().state, State::InProgress);
    let view = learning::view(&s, &date).unwrap();
    assert_eq!(view["metrics"]["reviewed"], 1);
    assert_eq!(view["metrics"]["error_pct"], 100);
    assert_eq!(view["metrics"]["edit"], 1);
    assert_eq!(view["metrics"]["correction_pct"], 100);
    s.transition(&newer.id, State::Dropped, Some("不要"), None)
        .unwrap();
    let fresh = task(&date);
    assert_eq!(graph::apply_known_tasks(&s, &date).unwrap(), 0);
    assert_eq!(s.get_task(&fresh.id).unwrap().state, State::Planned);
    assert!(view["inactive"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["edge_id"] == r["edge_id"]));
}

#[test]
fn ai_decisions_report_confidence_and_obey_minimum_and_completion_guards() {
    use dayloop::{jev, learning, util};
    struct Fixed(&'static str, f64);
    impl jev::Decider for Fixed {
        fn decide(&mut self, _: &str, _: &[String]) -> jev::JevOutcome {
            jev::JevOutcome::Answer {
                choice: self.0.into(),
                confidence: self.1,
            }
        }
    }
    let h = Home::new();
    let s = h.store();
    let d = util::today();
    let t = s
        .add_task("調査", None, None, "manual", None, Some(&d))
        .unwrap();
    assert_eq!(jev::grow(&s, &d, &mut Fixed("done", 0.99), 0.5).unwrap(), 0);
    assert_eq!(
        jev::grow(&s, &d, &mut Fixed("start", 0.68), 0.5).unwrap(),
        0
    );
    assert_eq!(s.get_task(&t.id).unwrap().state, State::Planned);
    assert_eq!(
        jev::grow(&s, &d, &mut Fixed("start", 0.91), 0.5).unwrap(),
        1
    );
    let v = learning::view(&s, &d).unwrap();
    assert_eq!(v["metrics"]["jev"], 1);
    assert_eq!(v["activity"][0]["confidence"], 0.91);
    assert_eq!(v["metrics"]["jev_reviewed"], 0);
}

#[test]
fn new_wait_targets_only_the_selected_branch_and_rejects_finished_ids() {
    let h = Home::new();
    let s = h.store();
    let day = "2026-10-05";
    let parent = s
        .add_task("計画", None, None, "manual", None, Some(day))
        .unwrap();
    let parts = s
        .split(&parent.id, &["調べる".into(), "書く".into()], "分ける", day)
        .unwrap();
    let c = register(&s, "one", json!({"blocked_task_ids":[parts[0].id]}));
    assert_eq!(c["blocked_task_ids"], json!([parts[0].id]));
    s.transition(&parts[1].id, State::Done, None, None).unwrap();
    assert!(dispatch(&s,"commitment_register",&json!({"op_id":"past","blocked_task_ids":[parts[1].id],
        "next_check":"2027-09-09T10:00:00+09:00","source":"manual","request":"確認","counterparty":"上司","evidence":"連絡した"})).is_err());
    let newer = s
        .split(
            &parts[0].id,
            &["調べるA".into(), "調べるB".into()],
            "詳細化",
            day,
        )
        .unwrap();
    let ids = commitment::blocked_task_ids(&s).unwrap();
    assert!(newer.iter().all(|t| ids.contains(&t.id)));
    assert!(!ids.contains(&parts[1].id));
}

#[test]
fn matching_context_alone_does_not_discard_other_work_or_inbox_items() {
    use dayloop::{graph, learning, util};
    let h = Home::new();
    let s = h.store();
    let day = util::today();
    let task = |name: &str| {
        s.add_task(name, None, None, "manual", None, Some(&day))
            .unwrap()
    };
    let a = task("方針A");
    let b = task("方針B");
    s.transition(&a.id, State::Dropped, Some("不要"), None)
        .unwrap();
    assert_eq!(graph::apply_known_tasks(&s, &day).unwrap(), 0);
    assert_eq!(s.get_task(&b.id).unwrap().state, State::Planned);
    let candidate = |name: &str, n: &str| s.add_candidate(name, "mail", Some(n)).unwrap().unwrap();
    let c = candidate("案内A", "1");
    let d = candidate("案内B", "2");
    s.reject_candidate(&c.id).unwrap();
    assert_eq!(graph::apply_known_candidates(&s, &day).unwrap(), 0);
    assert_eq!(s.get_candidate(&d.id).unwrap().status, "open");
    let v = learning::view(&s, &day).unwrap();
    let r = v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "title" && r["key"] == "案内A")
        .unwrap();
    learning::edit(&s,&json!({"confirmed":true,"edge_id":r["edge_id"],"support":r["support"],"choice":"ask","reason":"確認する"})).unwrap();
    s.reject_candidate(&candidate("案内A", "3").id).unwrap();
    let fresh = candidate("案内A", "4");
    assert_eq!(graph::apply_known_candidates(&s, &day).unwrap(), 0);
    assert_eq!(s.get_candidate(&fresh.id).unwrap().status, "open");
}

#[test]
fn stale_jev_answers_do_not_override_a_human_start_or_order() {
    use dayloop::{graph, jev, util};
    let h = Home::new();
    let s = h.store();
    let date = util::today();
    struct Concurrent<'a>(&'a Store, Option<String>);
    impl jev::Decider for Concurrent<'_> {
        fn decide(&mut self, _: &str, choices: &[String]) -> jev::JevOutcome {
            if let Some(id) = self.1.take() {
                self.0
                    .transition(&id, State::InProgress, None, None)
                    .unwrap();
                return jev::JevOutcome::Answer {
                    choice: "drop:not_needed".into(),
                    confidence: 0.99,
                };
            }
            if choices.len() == 2 {
                graph::record_order(self.0, &choices[0], &choices[1]).unwrap();
                return jev::JevOutcome::Answer {
                    choice: choices[1].clone(),
                    confidence: 0.94,
                };
            }
            jev::JevOutcome::Answer {
                choice: "ask".into(),
                confidence: 0.0,
            }
        }
    }
    let t = s
        .add_task("手動着手", None, None, "manual", None, Some(&date))
        .unwrap();
    let mut decider = Concurrent(&s, Some(t.id.clone()));
    assert_eq!(jev::grow(&s, &date, &mut decider, 0.7).unwrap(), 0);
    assert_eq!(s.get_task(&t.id).unwrap().state, State::InProgress);
    let b = s
        .add_task("もう一件", None, None, "manual", None, Some(&date))
        .unwrap();
    let first = dayloop::order::day_tasks(&s, &date).unwrap()[0]
        .title
        .clone();
    assert_eq!(jev::grow(&s, &date, &mut decider, 0.7).unwrap(), 0);
    assert_eq!(
        graph::saved_first(&s, &t.title, &b.title).unwrap(),
        Some(first)
    );
}

#[test]
fn weekly_stats_compare_real_decisions_handle_zero_and_protect_notes() {
    use dayloop::{engine, tools};
    let h = Home::new();
    let s = h.store();
    let empty = engine::retro_view(&s, "2020-07-08").unwrap();
    assert_eq!(empty["from"], "2020-07-06");
    assert_eq!(empty["previous"]["from"], "2020-06-29");
    assert!(empty["totals"]["done_rate_pct"].is_null());
    assert!(empty["totals"]["commitments"]["average_reply_min"].is_null());
    assert!(empty["totals"]["learning"]["correction_pct"].is_null());
    assert_eq!(empty["actions"], json!([]));
    let task = |name: &str, d: &str| {
        s.add_task(name, Some("2020-07-06"), Some(100), "manual", None, Some(d))
            .unwrap()
    };
    s.transition(&task("前週", "2020-07-02").id, State::Done, None, None)
        .unwrap();
    s.transition(&task("作業", "2020-07-07").id, State::Done, None, None)
        .unwrap();
    s.carry_over(
        &task("調査", "2020-07-07").id,
        "時間不足",
        "2020-07-13",
        None,
    )
    .unwrap();
    let t = task("待機", "2020-07-08");
    register(&s, "review", json!({"blocked_task_ids":[t.id]}));
    let blockers = commitment::blockers(&s).unwrap();
    let links = &blockers[&t.id];
    let pending = tools::dispatch(
        &s,
        "continue_waiting",
        &json!({"id":t.id,"expected_links":links,"confirmed":true}),
    );
    assert!(pending.get("error").is_none(), "{pending}");
    let report = tools::dispatch(&s, "retro_week", &json!({"date":"2020-07-12"}));
    assert_eq!(report["totals"]["waiting"], 1, "{report}");
    assert_eq!(report["totals"]["done_rate_pct"], 50);
    assert_eq!(report["totals"]["overdue"], 3);
    assert_eq!(report["previous"]["totals"]["done_rate_pct"], 100);
    assert!(report["actions"].to_string().contains("90分"));
    let mut args = json!({"date":"2020-07-12","note":"午前に調査","confirmed":true});
    assert_eq!(
        tools::dispatch(&s, "save_retro_note", &args)["note"],
        "午前に調査"
    );
    args["note"] = json!("古い画面から更新");
    assert!(tools::dispatch(&s, "save_retro_note", &args)
        .get("error")
        .is_some());
    assert_eq!(
        engine::retro_view(&s, "2020-07-06").unwrap()["note"],
        "午前に調査"
    );
}

#[test]
fn weekly_waiting_counts_actual_due_times_and_only_the_first_accepted_reply() {
    use dayloop::engine;
    let h = Home::new();
    let s = h.store();
    let db = rusqlite::Connection::open(dayloop::paths::db_path()).unwrap();
    let push = |id: &str, action: &str, at: &str, next: Option<&str>, reply: Option<&str>| {
        let snap = json!({"id":id,"status":if next.is_none(){"settled"}else if reply.is_some(){"replied"}else{"waiting"},
            "created_at":"2020-07-07T09:00:00+09:00","next_check":next,
            "reply":reply.map(|r|json!({"received_at":r}))});
        db.execute("INSERT INTO commitment_decisions(id,commitment_id,action,after_data,evidence,decided_at)
            VALUES (?1,?2,?3,?4,'sample',?5)",rusqlite::params![ulid::Ulid::new().to_string(),id,action,snap.to_string(),at]).unwrap();
    };
    let early = Some("2020-07-07T11:00:00+09:00");
    let later = Some("2020-07-08T11:00:00+09:00");
    push("a", "register", "2020-07-07T09:00:00+09:00", early, None);
    push("a", "defer", "2020-07-07T10:00:00+09:00", later, None);
    push(
        "a",
        "additional_info",
        "2020-07-08T13:00:00+09:00",
        later,
        None,
    );
    push(
        "a",
        "reply",
        "2020-07-08T14:00:00+09:00",
        later,
        Some("2020-07-07T02:30:00Z"),
    );
    push(
        "a",
        "reply",
        "2020-07-08T15:00:00+09:00",
        later,
        Some("2020-07-08T04:30:00Z"),
    );
    push("b", "register", "2020-07-07T09:00:00+09:00", early, None);
    push("b", "settle", "2020-07-07T12:00:00+09:00", None, None);
    push("a", "settle", "2020-07-14T12:00:00+09:00", None, None);
    let report = engine::retro_view(&s, "2020-07-10").unwrap();
    let waits = &report["totals"]["commitments"];
    assert_eq!(waits["due_checks"], 2);
    assert_eq!(waits["outstanding_checks"], 1);
    assert_eq!(waits["average_reply_min"], 150);
    assert_eq!(waits["first_replies"], 1);
    let next = engine::retro_view(&s, "2020-07-15").unwrap();
    assert_eq!(&next["previous"]["totals"]["commitments"], waits);
    assert_eq!(next["totals"]["commitments"]["outstanding_checks"], 0);
}

#[test]
fn adjusting_remaining_minutes_refreshes_the_plan_without_overwriting_newer_work() {
    use dayloop::{capacity, tools};
    let h = Home::new();
    let s = h.store();
    let date = "2099-07-07";
    let t = s
        .add_task("取込案件", None, None, "mail", Some("abc"), Some(date))
        .unwrap();
    let before = s.plan_revision(date).unwrap();
    assert_eq!(
        capacity::plan(&s, date).unwrap().unestimated,
        vec![t.id.clone()]
    );
    let edit = json!({"id":t.id,"state":"planned","estimate_min":50});
    assert_eq!(
        tools::dispatch(&s, "adjust_estimate", &edit)["estimate_min"],
        50
    );
    assert!(tools::dispatch(&s, "adjust_estimate", &edit)
        .get("error")
        .is_some());
    assert!(s.confirm_plan(date, Some(&before)).is_err());
    s.transition(&t.id, State::InProgress, None, None).unwrap();
    assert!(s.adjust_estimate(&t.id, 35, Some(50), "planned").is_err());
    assert!(s
        .adjust_estimate(&t.id, 0, Some(50), "in_progress")
        .is_err());
    s.adjust_estimate(&t.id, 35, Some(50), "in_progress")
        .unwrap();
    assert_eq!(capacity::plan(&s, date).unwrap().estimated_min, 35);
    s.transition(&t.id, State::Done, None, None).unwrap();
    assert!(s.adjust_estimate(&t.id, 48, Some(35), "done").is_err());
}

#[test]
fn cross_week_replies_follow_receipt_and_checks_follow_decision_time() {
    use dayloop::engine;
    let h = Home::new();
    let s = h.store();
    let db = rusqlite::Connection::open(dayloop::paths::db_path()).unwrap();
    let when = |d: &str| {
        chrono::NaiveDateTime::parse_from_str(d, "%Y-%m-%d %H:%M")
            .unwrap()
            .and_local_timezone(chrono::Local)
            .single()
            .unwrap()
            .to_rfc3339()
    };
    let created = when("2020-07-12 10:00");
    let due = when("2020-07-12 11:00");
    let reply = when("2020-07-12 23:30");
    let accepted = when("2020-07-13 08:00");
    for (action, at, snap) in [
        (
            "register",
            &created,
            json!({"id":"one","status":"waiting","created_at":created,"next_check":due}),
        ),
        (
            "reply",
            &accepted,
            json!({"id":"one","status":"replied","created_at":created,
            "next_check":when("2020-07-17 12:00"),"reply":{"received_at":reply}}),
        ),
    ] {
        db.execute("INSERT INTO commitment_decisions(id,commitment_id,action,after_data,evidence,decided_at)
            VALUES (?1,'one',?1,?2,'sample',?3)",rusqlite::params![action,snap.to_string(),at]).unwrap();
    }
    let report = engine::retro_view(&s, "2020-07-13").unwrap();
    let sunday = &report["previous"]["totals"]["commitments"];
    assert_eq!(sunday["outstanding_checks"], 1);
    assert_eq!(sunday["first_replies"], 1);
    assert_eq!(sunday["average_reply_min"], 810);
    assert_eq!(report["totals"]["commitments"]["first_replies"], 0);
}

#[test]
fn weekly_repeat_carries_follow_each_lineage_and_stop_at_sunday() {
    use dayloop::engine;
    let h = Home::new();
    let s = h.store();
    for _ in 0..2 {
        let thursday = s
            .add_task(
                "同じ案件名",
                None,
                Some(45),
                "manual",
                None,
                Some("2020-07-09"),
            )
            .unwrap();
        let friday = s
            .carry_over(&thursday.id, "時間不足", "2020-07-10", None)
            .unwrap();
        s.carry_over(&friday.id, "時間不足", "2020-07-13", None)
            .unwrap();
    }
    let friday = engine::retro_view(&s, "2020-07-10").unwrap();
    let rows = friday["repeat_offenders"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0]["id"], rows[1]["id"]);
    assert_eq!(rows[0]["carried_count"], 2);
    assert!(friday["actions"].to_string().contains("2回持ち越し"));
    let monday = engine::retro_view(&s, "2020-07-13").unwrap();
    assert_eq!(monday["repeat_offenders"], json!([]));
    assert_eq!(monday["totals"]["carried"], 0);
}
