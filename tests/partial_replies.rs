//! Confirmation, dependency and replay boundaries for itemized requests.
use chrono::{Duration, Utc};
use dayloop::{commitment, followup, model::State, store::Store, tools};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};

const DAY: &str = "2099-01-05";
const NEXT: &str = "2099-01-06";
static LOCK: Mutex<()> = Mutex::new(());

struct Sample {
    path: PathBuf,
    previous: Option<OsString>,
    _guard: MutexGuard<'static, ()>,
}
impl Sample {
    fn new() -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("dayloop-partial-{}", ulid::Ulid::new()));
        std::fs::create_dir(&path).unwrap();
        let previous = std::env::var_os("DAYLOOP_HOME");
        std::env::set_var("DAYLOOP_HOME", &path);
        Self {
            path,
            previous,
            _guard: guard,
        }
    }
}
impl Drop for Sample {
    fn drop(&mut self) {
        if let Some(old) = &self.previous {
            std::env::set_var("DAYLOOP_HOME", old);
        } else {
            std::env::remove_var("DAYLOOP_HOME");
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn ok(s: &Store, name: &str, body: &Value) -> Value {
    let result = tools::dispatch(s, name, body);
    assert!(result.get("error").is_none(), "{name} {result}");
    result
}
fn reject(s: &Store, name: &str, body: &Value) {
    let result = tools::dispatch(s, name, body);
    assert!(
        result["error"].is_string(),
        "unexpected success: {name} {result}"
    );
}
fn task(s: &Store, name: &str) -> String {
    s.add_task(name, Some(DAY), Some(30), "manual", None, Some(DAY))
        .unwrap()
        .id
}
fn draft() -> Value {
    json!({"op_id":"sample","request":"金額と納期","counterparty":"田中さん","source":"manual",
       "next_check":"2099-01-05T14:45:00+09:00","reply_due":"2099-01-05T15:15:00+09:00",
       "evidence":"定例会の依頼"})
}
fn register(s: &Store, compare: &str, proposal: &str) -> Value {
    let mut v = draft();
    v["requirements"] = json!([{"name":"金額","task_ids":[compare,proposal]},{"name":"納期","task_ids":[proposal]}]);
    ok(s, "commitment_register", &v)["commitment"].clone()
}
fn reply(c: &Value, op: &str, selected: Value) -> Value {
    json!({"commitment_id":c["id"],"expected_revision":c["revision"],"op_id":op,
         "received_items":selected,"confirmed":true,"occurred_at":Utc::now().to_rfc3339(),
         "evidence":"本人がメールを確認"})
}
fn check(c: &Value, action: &str) -> Value {
    json!({"op_id":action,"commitment_id":c["id"],"action":action,"expected_revision":c["revision"],
        "confirmed":true,"evidence":"追加確認"})
}
fn list(s: &Store) -> Value {
    ok(s, "commitment_list", &json!({}))
}

#[test]
fn amount_allows_comparison_only_then_delivery_reply_is_proposed_without_auto_completion() {
    let _sample = Sample::new();
    let s = Store::open().unwrap();
    let compare = task(&s, "金額を比較");
    let proposal = task(&s, "提案書を提出");
    let c = register(&s, &compare, &proposal);
    let links = commitment::blockers(&s).unwrap();
    assert_eq!(links[&compare][0]["missing_items"], json!(["金額"]));
    assert_eq!(
        links[&proposal][0]["missing_items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(links[&proposal][0]["reply_due"], c["reply_due"]);
    assert_eq!(links[&proposal][0]["next_check"], c["next_check"]);
    assert!(s
        .transition(&compare, State::InProgress, None, None)
        .is_err());

    let first = reply(&c, "price", json!(["金額"]));
    let part = ok(&s, "record_reply", &first);
    assert_eq!(part, ok(&s, "record_reply", &first));
    let c = &part["commitment"];
    assert_eq!(c["status"], "waiting");
    assert_eq!(c["requirements"][0]["evidence"], first["evidence"]);
    assert!(c["requirements"][0]["received_at"].is_string());
    assert!(c["requirements"][1]["received_at"].is_null());
    assert_eq!(c["missing_items"], json!(["納期"]));
    assert_eq!(c["blocked_task_ids"], json!([proposal]));
    assert_eq!(c["next_check"], "2099-01-05T05:45:00.000000000Z");
    assert_eq!(
        commitment::blockers(&s).unwrap()[&proposal][0]["missing_items"],
        json!(["納期"])
    );
    assert!(
        followup::draft(&s, c["id"].as_str().unwrap()).unwrap()["draft"]
            .as_str()
            .unwrap()
            .contains("未回答の「納期」")
    );
    assert!(s.continue_waiting(&proposal, &links[&proposal]).is_err());
    s.transition(&compare, State::InProgress, None, None)
        .unwrap();
    assert!(s.transition(&proposal, State::Done, None, None).is_err());

    let later = (Utc::now() + Duration::seconds(1)).to_rfc3339();
    for (who, subject) in [
        ("田中", "Re: 金額"),
        ("別人", "Re: 納期"),
        ("田中", "納期について質問"),
    ] {
        assert!(!followup::detect(&s, "test", "ignore", who, subject, &later, None).unwrap());
    }
    for first_attempt in [true, false] {
        assert_eq!(
            followup::detect(&s, "test", "delivery", "田中", "Re: 納期", &later, None).unwrap(),
            first_attempt
        );
    }
    let pending = list(&s);
    assert_eq!(pending["pending_updates"].as_array().unwrap().len(), 1);
    let op = &pending["questions"][0]["options"][1];
    assert!(op["needs"]
        .as_array()
        .unwrap()
        .contains(&json!("received_items")));
    let mut apply = op["args"].clone();
    apply["confirmed"] = json!(true);
    reject(&s, "commitment_apply", &apply);
    assert_eq!(s.get_task(&proposal).unwrap().state, State::Planned);
    apply["received_items"] = json!(["納期"]);
    let complete = ok(&s, "commitment_apply", &apply);
    assert_eq!(complete, ok(&s, "commitment_apply", &apply));
    let complete = &complete["commitment"];
    assert_eq!(complete["status"], "replied");
    assert_eq!(complete["missing_items"], json!([]));
    assert_eq!(complete["blocked_task_ids"], json!([]));
    assert_eq!(complete["requirements"][0], c["requirements"][0]);
    assert_eq!(complete["requirements"][1]["update_id"], apply["update_id"]);
    assert!(commitment::blockers(&s).unwrap().is_empty());
    assert_eq!(s.get_task(&proposal).unwrap().state, State::Planned);
    assert_eq!(s.get_task(&compare).unwrap().state, State::InProgress);
    let history = ok(&s, "commitment_history", &json!({"commitment_id":c["id"]}));
    assert_eq!(history["decisions"].as_array().unwrap().len(), 3);
    assert_eq!(history["updates"].as_array().unwrap().len(), 2);
}

#[test]
fn missing_unknown_duplicate_or_stale_receipts_are_atomic_and_do_not_leave_pending_imports() {
    let _sample = Sample::new();
    let s = Store::open().unwrap();
    let a = task(&s, "比較");
    let b = task(&s, "提出");
    let c = register(&s, &a, &b);
    for invalid in [
        json!(null),
        json!([]),
        json!(["不明"]),
        json!(["金額", "金額"]),
        json!(["金額", "不明"]),
        json!("金額"),
    ] {
        reject(&s, "record_reply", &reply(&c, "retry", invalid));
    }
    let mut body = reply(&c, "retry", json!(["金額", "納期"]));
    body["confirmed"] = json!(false);
    reject(&s, "record_reply", &body);
    body["confirmed"] = json!(true);
    let mut omitted = body.clone();
    omitted.as_object_mut().unwrap().remove("received_items");
    reject(&s, "record_reply", &omitted);
    reject(&s, "commitment_check", &check(&c, "settle"));
    let state = list(&s);
    assert_eq!(state["pending_updates"], json!([]));
    assert_eq!(state["commitments"][0], c);
    let both = ok(&s, "record_reply", &body);
    assert_eq!(both["commitment"]["status"], "replied");
    let mut conflict = body.clone();
    conflict["received_items"] = json!(["金額"]);
    reject(&s, "record_reply", &conflict);
    reject(&s, "record_reply", &reply(&c, "old", json!(["金額"])));
    reject(
        &s,
        "record_reply",
        &reply(&both["commitment"], "dup", json!(["金額"])),
    );
    assert_eq!(list(&s)["pending_updates"], json!([]));
    assert_eq!(list(&s)["commitments"][0], both["commitment"]);
}

#[test]
fn item_links_follow_carry_and_split_but_do_not_wait_on_an_unrelated_sibling() {
    let _sample = Sample::new();
    let s = Store::open().unwrap();
    let parent = task(&s, "原稿");
    let siblings = s
        .split(&parent, &["比較".into(), "別件".into()], "大きすぎる", DAY)
        .unwrap();
    let comparison = &siblings[0].id;
    let submission = task(&s, "提出");
    let c = register(&s, comparison, &submission);
    let carried = s.carry_over(comparison, "waiting", NEXT, None).unwrap();
    let parts = s
        .split(
            &submission,
            &["作成".into(), "提出".into()],
            "大きすぎる",
            NEXT,
        )
        .unwrap();
    let waits = commitment::blockers(&s).unwrap();
    assert!(!waits.contains_key(&siblings[1].id));
    assert!(!waits.contains_key(comparison));
    assert!(!waits.contains_key(&submission));
    assert!(waits.contains_key(&carried.id));
    for t in &parts {
        assert_eq!(waits[&t.id].len(), 1);
    }
    ok(&s, "record_reply", &reply(&c, "received", json!(["金額"])));
    drop(s);
    let s = Store::open().unwrap();
    let waits = commitment::blockers(&s).unwrap();
    assert!(!waits.contains_key(&carried.id));
    let view = list(&s);
    let related = view["commitments"][0]["related_task_ids"]
        .as_array()
        .unwrap();
    assert!(related.contains(&json!(carried.id)) && related.contains(&json!(submission)));
    assert_eq!(
        view["commitments"][0]["blocked_task_ids"]
            .as_array()
            .unwrap()
            .len(),
        parts.len()
    );
    assert!(!waits.contains_key(&siblings[1].id));
    for t in &parts {
        assert_eq!(waits[&t.id][0]["missing_items"], json!(["納期"]));
    }
    s.transition(&carried.id, State::InProgress, None, None)
        .unwrap();
    assert!(s
        .transition(&parts[0].id, State::InProgress, None, None)
        .is_err());
}

#[test]
fn editing_preserves_receipts_and_requires_an_explicit_release_or_cancellation() {
    let _sample = Sample::new();
    let s = Store::open().unwrap();
    let a = task(&s, "比較");
    let b = task(&s, "提出");
    let c = register(&s, &a, &b);
    let part = ok(&s, "record_reply", &reply(&c, "price", json!(["金額"])))["commitment"].clone();
    let accepted = &part["requirements"][0];
    let mut edit = check(&part, "requirements");
    edit["requirements"] = json!([]);
    reject(&s, "commitment_check", &edit);
    edit["requirements"] = json!([{"name":"納期","task_ids":[b]},{"name":"金額","task_ids":[]}]);
    reject(&s, "commitment_check", &edit);
    edit["requirements"] = json!([{"name":"納期","task_ids":[]},{"name":"条件","task_ids":[a]}]);
    reject(&s, "commitment_check", &edit);
    edit["confirm_release"] = json!(true);
    let changed = ok(&s, "commitment_check", &edit)["commitment"].clone();
    assert_eq!(changed["missing_items"], json!(["納期", "条件"]));
    assert!(changed["requirements"]
        .as_array()
        .unwrap()
        .contains(accepted));
    assert_eq!(changed["blocked_task_ids"], json!([a]));
    assert_eq!(ok(&s, "commitment_check", &edit)["commitment"], changed);
    reject(&s, "commitment_check", &check(&changed, "settle"));
    let mut cancel = check(&changed, "cancel");
    cancel["evidence"] = json!(" ");
    reject(&s, "commitment_check", &cancel);
    cancel["evidence"] = json!("先方から依頼取下げの電話");
    let ended = ok(&s, "commitment_check", &cancel);
    assert_eq!(ended["commitment"]["status"], "cancelled");
    assert!(ended["commitment"]["next_check"].is_null());
    assert!(commitment::blockers(&s).unwrap().is_empty());
    assert_eq!(s.get_task(&a).unwrap().state, State::Planned);
}

#[test]
fn legacy_waits_can_be_itemized_without_silently_releasing_the_original_dependency() {
    let _sample = Sample::new();
    let s = Store::open().unwrap();
    let t = task(&s, "提出");
    let mut plain = draft();
    plain["blocked_task_ids"] = json!([t]);
    let c = ok(&s, "commitment_register", &plain)["commitment"].clone();
    let mut edit = check(&c, "requirements");
    edit["requirements"] = json!([{"name":"納期","task_ids":[]}]);
    reject(&s, "commitment_check", &edit);
    edit["requirements"] = json!([{"name":"納期","task_ids":[t]},{"name":"金額","task_ids":[t]}]);
    let itemized = ok(&s, "commitment_check", &edit)["commitment"].clone();
    let update = json!({"source":"mail","external_id":"notice1","occurred_at":Utc::now().to_rfc3339(),
       "kind":"additional_info","commitment_id":c["id"],"evidence":"通知","blocked_task_ids":[]});
    let u = ok(&s, "commitment_ingest", &update);
    let mut apply = json!({"op_id":"apply","update_id":u["update"]["id"],
        "confirmed":true,"expected_revision":itemized["revision"]});
    reject(&s, "commitment_apply", &apply);
    apply["action"] = json!("reject");
    apply["evidence"] = json!("通知の内容が異なる");
    let reviewed = ok(&s, "commitment_apply", &apply);
    assert_eq!(reviewed["commitment"]["blocked_task_ids"], json!([t]));
    assert_eq!(
        reviewed["commitment"]["missing_items"],
        json!(["納期", "金額"])
    );
}

#[test]
fn untrusted_item_definitions_cannot_assert_a_receipt_or_erase_a_wait() {
    let _sample = Sample::new();
    let s = Store::open().unwrap();
    let t = task(&s, "比較");
    let mut input = draft();
    for invalid in [
        json!([{"name":"金額","task_ids":[t],"received_at":"2027-01-01T00:00:00Z"}]),
        json!([{"name":"納期","task_ids":[t],"evidence":"済み"}]),
        json!([{"name":"金額","task_ids":[t]},{"name":" 金額 ","task_ids":[]}]),
        json!([{"name":" ","task_ids":[]}]),
        json!([{"name":"金額","task_ids":["SHORT"]}]),
        json!([{"name":"金額"}]),
    ] {
        input["requirements"] = invalid;
        reject(&s, "commitment_register", &input);
    }
    input["requirements"] = json!([{"name":"金額","task_ids":[]}]);
    input["blocked_task_ids"] = json!([t]);
    reject(&s, "commitment_register", &input);
    s.transition(&t, State::Done, None, None).unwrap();
    input["requirements"] = json!([{"name":"金額","task_ids":[t]}]);
    reject(&s, "commitment_register", &input);
    let spoof = json!({"source":"mail","external_id":"raw","kind":"reply","evidence":"OK",
        "occurred_at":Utc::now().to_rfc3339(),"received_items":["金額"]});
    reject(&s, "commitment_ingest", &spoof);
    assert_eq!(list(&s)["commitments"], json!([]));
    assert_eq!(list(&s)["pending_updates"], json!([]));
}
