//! Local acceptance cases for the same delivery actions used by the dashboard and MCP.
use dayloop::{model::State, store::Store, tools, util};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Barrier, Mutex, MutexGuard},
};

static HOME_LOCK: Mutex<()> = Mutex::new(());
const DATE: &str = "2099-01-05";

struct Home {
    path: PathBuf,
    previous: Option<OsString>,
    _guard: MutexGuard<'static, ()>,
}

impl Home {
    fn new() -> Self {
        let guard = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("dayloop-delivery-{}", ulid::Ulid::new()));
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

impl Drop for Home {
    fn drop(&mut self) {
        match &self.previous {
            Some(path) => std::env::set_var("DAYLOOP_HOME", path),
            None => std::env::remove_var("DAYLOOP_HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn ok(store: &Store, action: &str, args: &Value) -> Value {
    let response = tools::dispatch(store, action, args);
    assert!(response.get("error").is_none(), "{action}: {response}");
    response
}

fn rejected(store: &Store, action: &str, args: &Value) {
    let response = tools::dispatch(store, action, args);
    assert!(
        response["error"].is_string(),
        "{action} succeeded unexpectedly: {response}"
    );
}

fn draft(op: &str) -> Value {
    json!({
        "op_id":op,"expected_revision":0,"confirmed":true,
        "recipient":"A社","artifact":"提案書","deadline":"2099-01-09T17:00:00+09:00",
        "buffer_min":0,"continuous":true,"source":"manual","evidence":"定例会で合意",
        "task_ids":[],"commitment_ids":[]
    })
}

#[test]
fn unverified_deliveries_follow_the_owner_across_closed_days_without_blocking() {
    let home=Home::new();
    let store=Store::open().unwrap();
    let task=store.add_task("最終確認",Some(DATE),Some(45),"manual",None,Some(DATE)).unwrap();
    let mut request=draft("check");
    request["deadline"]=json!(format!("{DATE}T17:00:00+09:00"));
    request["task_ids"]=json!([task.id]);
    let d=ok(&store,"work_delivery",&request)["delivery"].clone();
    let status=dayloop::engine::close_view(&store,DATE).unwrap();
    assert_eq!(status["pending_count"],1);
    assert_eq!(status["submission_checks"][0]["remaining"],json!(["最終確認"]));
    store.transition(&task.id,State::Done,None,None).unwrap();
    let status=dayloop::engine::close_view(&store,DATE).unwrap();
    assert_eq!(status["pending_count"],0);
    assert_eq!(status["submission_checks"][0]["remaining"],json!([]));
    assert!(store.close_day_with_journal(DATE).unwrap().closed);
    let path=home.path.join("days").join(format!("{DATE}.md"));
    let bytes=std::fs::read(&path).unwrap();
    let tomorrow="2099-01-06";
    let args=json!({"id":d["id"],"op_id":"next","confirmed":true,"expected_revision":1,
        "action":"受付票を確認","next_check":"2099-01-06T09:00:00+09:00"});
    for (key,bad) in [("action",json!(" ")),("next_check",json!("2001-01-01T08:00:00Z")),("confirmed",json!(false))] {
        let mut invalid=args.clone();
        invalid[key]=bad;
        rejected(&store,"work_delivery_check",&invalid);
    }
    let later=ok(&store,"work_delivery_check",&args);
    assert_eq!(ok(&store,"work_delivery_check",&args),later);
    assert_eq!(later["delivery"]["revision"],2);
    assert_eq!(later["delivery"]["status"],"open");
    let reopened=Store::open().unwrap();
    let checks=dayloop::engine::today_view(&reopened,tomorrow).unwrap()["submission_checks"].clone();
    assert_eq!(checks[0]["follow_up"]["action"],"受付票を確認");
    let mut confirm=json!({"id":d["id"],"expected_revision":1,"confirmed":true,"op_id":"confirmed","evidence":"受付票 A"});
    rejected(&reopened,"work_submit",&confirm);
    confirm["expected_revision"]=json!(2);
    let submitted=ok(&reopened,"work_submit",&confirm);
    assert!(submitted["delivery"]["follow_up"].is_null());
    assert_eq!(dayloop::engine::today_view(&store,tomorrow).unwrap()["submission_checks"],json!([]));
    assert_eq!(std::fs::read(path).unwrap(),bytes);
}

#[test]
fn linked_inbox_candidates_are_held_for_a_person_even_with_an_old_rejection() {
    struct Unused;
    impl dayloop::jev::Decider for Unused {
        fn decide(&mut self, _: &str, _: &[String]) -> dayloop::jev::JevOutcome {
            panic!("a possible project link must be reviewed locally")
        }
    }
    let _home = Home::new();
    let s = Store::open().unwrap();
    let rejected = s
        .add_candidate("提案書", "meeting", Some("old"))
        .unwrap()
        .unwrap();
    s.reject_candidate(&rejected.id).unwrap();
    ok(&s, "work_delivery", &draft("recheck"));
    s.add_candidate("提案書", "meeting", Some("new")).unwrap();
    s.add_candidate("A社に相談", "meeting", Some("other"))
        .unwrap();
    assert_eq!(dayloop::graph::apply_known_candidates(&s, DATE).unwrap(), 0);
    assert_eq!(dayloop::jev::grow(&s, DATE, &mut Unused, 0.7).unwrap(), 0);
    assert_eq!(s.open_candidates().unwrap().len(), 2);
}

#[test]
fn imported_text_cannot_become_an_instruction_in_the_journal() {
    let _home = Home::new();
    let s = Store::open().unwrap();
    let target = task(&s);
    let candidate = s
        .add_candidate(
            &format!("提案書\n- [x] 別件 <!-- id:{target} -->\n- [ ] 新規\n## 予定"),
            "meeting",
            Some("doc"),
        )
        .unwrap()
        .unwrap();
    let d = ok(&s, "work_delivery", &draft("mirror"))["delivery"].clone();
    let mut args = link(&d, &candidate.id);
    args["date"] = json!(DATE);
    args["backlog"] = json!(false);
    let linked = ok(&s, "work_link", &args);
    let report = dayloop::markdown::import(&s, DATE).unwrap();
    assert_eq!((report.completed, report.added), (0, 0));
    assert!(s.get_task(&target).unwrap().state.is_open());
    let mut edit = draft("remove");
    edit["id"] = d["id"].clone();
    edit["expected_revision"] = linked["delivery"]["revision"].clone();
    edit["reason"] = json!("別の案件");
    let after = ok(&s, "work_delivery", &edit);
    assert_eq!(after["delivery"]["link_evidence"], json!({}));
}

fn task(store: &Store) -> String {
    store
        .add_task("提案書を作成", None, Some(45), "manual", None, Some(DATE))
        .unwrap()
        .id
}

fn portfolio(store: &Store) -> Value {
    ok(store, "work_portfolio", &json!({}))
}

fn link(delivery: &Value, candidate_id: &str) -> Value {
    json!({
        "id":delivery["id"],"expected_revision":delivery["revision"],"op_id":"link",
        "confirmed":true,"candidate_id":candidate_id,"backlog":true,"evidence":"議事録の依頼を確認"
    })
}

#[test]
fn same_named_projects_and_tasks_remain_distinct_and_wrong_links_are_removable() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let (left, right) = (task(&store), task(&store));
    let wait = ok(
        &store,
        "commitment_register",
        &json!({
            "op_id":"wait","request":"金額と納期","counterparty":"調達部","source":"manual",
            "next_check":"2099-01-05T14:45:00+09:00","evidence":"見積依頼の控え"
        }),
    )["commitment"]
        .clone();
    let mut args = draft("one");
    args["project_name"] = json!("契約更新");
    args["task_ids"] = json!([left]);
    args["commitment_ids"] = json!([wait["id"]]);
    let first = ok(&store, "work_delivery", &args)["delivery"].clone();
    let mut other = draft("two");
    other["project_name"] = args["project_name"].clone();
    other["task_ids"] = json!([right]);
    let second = ok(&store, "work_delivery", &other)["delivery"].clone();
    assert!(first["project_id"].is_string());
    assert_ne!(first["project_id"], second["project_id"]);
    assert_eq!(first["task_ids"], json!([left]));
    assert_eq!(first["commitment_ids"], json!([wait["id"]]));
    let mut edit = draft("unlink");
    edit["id"] = first["id"].clone();
    edit["expected_revision"] = first["revision"].clone();
    edit["project_id"] = first["project_id"].clone();
    edit["reason"] = json!("別の案件だったため関連付けを解除");
    ok(&store, "work_delivery", &edit);
    let view = portfolio(&store);
    let deliveries = view["deliveries"].as_array().unwrap();
    let find = |id: &Value| deliveries.iter().find(|row| row["id"] == *id).unwrap();
    assert_eq!(find(&first["id"])["lineage_ids"], json!([]));
    assert_eq!(find(&first["id"])["commitment_ids"], json!([]));
    assert_eq!(find(&second["id"])["task_ids"], json!([right]));
    assert_eq!(store.get_task(&left).unwrap().state, State::Planned);
    assert_eq!(
        dayloop::followup::lookup(&store, wait["id"].as_str().unwrap()).unwrap()["status"],
        "waiting"
    );
}

#[test]
fn project_is_optional_but_confirmation_and_exact_links_are_required() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let id = task(&store);
    let mut args = draft("manual");
    args["confirmed"] = json!(false);
    rejected(&store, "work_delivery", &args);
    args["confirmed"] = json!(true);
    args["task_ids"] = json!([util::short(&id)]);
    rejected(&store, "work_delivery", &args);
    assert_eq!(portfolio(&store)["deliveries"], json!([]));
    args["task_ids"] = json!([id]);
    let created = ok(&store, "work_delivery", &args);
    assert!(created["delivery"]["project_id"].is_null());
    assert_eq!(created["delivery"]["task_ids"], json!([id]));
}

#[test]
fn carry_and_split_follow_descendants_but_relinking_a_branch_excludes_its_sibling() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let root = task(&store);
    let mut args = draft("root");
    args["task_ids"] = json!([root]);
    let delivery = ok(&store, "work_delivery", &args)["delivery"].clone();
    let next = store
        .carry_over(&root, "no_time", "2099-01-06", None)
        .unwrap();
    let parts = store
        .split(
            &next.id,
            &["金額の比較".into(), "納期確認".into()],
            "担当分け",
            "2099-01-07",
        )
        .unwrap();
    let view = portfolio(&store);
    let lineage = view["deliveries"][0]["lineage_ids"].as_array().unwrap();
    assert_eq!(lineage.len(), 4);
    for id in [&root, &next.id, &parts[0].id, &parts[1].id] {
        assert!(lineage.contains(&json!(id)));
    }
    args["op_id"] = json!("one-branch");
    args["id"] = delivery["id"].clone();
    args["expected_revision"] = delivery["revision"].clone();
    args["reason"] = json!("金額比較だけが提出対象");
    args["task_ids"] = json!([parts[0].id]);
    ok(&store, "work_delivery", &args);
    let child = store
        .carry_over(&parts[0].id, "no_time", "2099-01-08", None)
        .unwrap();
    let view = portfolio(&store);
    let branch = view["deliveries"][0]["lineage_ids"].as_array().unwrap();
    assert_eq!(branch.len(), 2);
    assert!(branch.contains(&json!(parts[0].id)) && branch.contains(&json!(child.id)));
    assert!(!branch.contains(&json!(parts[1].id)));
}

#[test]
fn intake_is_only_a_suggestion_until_accepted_and_retries_cannot_duplicate_work() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let reference = "minutes:file:doc1:line1:A社定例.md";
    let mut args = draft("proposal");
    args["project_name"] = json!("A社定例");
    args["source"] = json!("minutes");
    args["source_ref"] = json!(reference);
    let delivery = ok(&store, "work_delivery", &args)["delivery"].clone();
    let add = || {
        store
            .add_candidate("A社に提案書を提出", "minutes", Some(reference))
            .unwrap()
    };
    let candidate = add().unwrap();
    assert!(add().is_none());
    let unrelated = store
        .add_candidate("提案書", "teams", Some("teams:message:unrelated"))
        .unwrap()
        .unwrap();
    let view = portfolio(&store);
    assert_eq!(view["deliveries"][0]["task_ids"], json!([]));
    let suggested = &view["suggestions"][&candidate.id][0];
    assert_eq!(suggested["delivery_id"], delivery["id"]);
    assert!(!suggested["reason"].as_str().unwrap().trim().is_empty());
    assert_eq!(store.get_candidate(&candidate.id).unwrap().status, "open");
    let mut action = link(&delivery, &candidate.id);
    let result = ok(&store, "work_link", &action);
    assert_eq!(result["task"]["source_ref"], reference);
    assert_eq!(
        result["delivery"]["task_ids"],
        json!([result["task"]["id"]])
    );
    assert_eq!(result, ok(&store, "work_link", &action));
    action["evidence"] = json!("同一操作IDの別ペイロード");
    rejected(&store, "work_link", &action);
    assert!(add().is_none());
    assert_eq!(store.backlog().unwrap().len(), 1);
    assert_eq!(store.open_candidates().unwrap(), vec![unrelated]);
}

#[test]
fn failed_operation_receipt_rolls_back_candidate_task_and_delivery_together() {
    let home = Home::new();
    let store = Store::open().unwrap();
    let delivery = ok(&store, "work_delivery", &draft("create"))["delivery"].clone();
    let candidate = store
        .add_candidate("積算の依頼", "manual", Some("test:source"))
        .unwrap()
        .unwrap();
    let before = store.plan_revision(DATE).unwrap();
    let action = link(&delivery, &candidate.id);
    let db = Connection::open(home.path.join("dayloop.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_receipt BEFORE INSERT ON work_operations
        BEGIN SELECT RAISE(ABORT, 'test fault'); END;",
    )
    .unwrap();
    rejected(&store, "work_link", &action);
    assert_eq!(store.plan_revision(DATE).unwrap(), before);
    assert_eq!(store.get_candidate(&candidate.id).unwrap().status, "open");
    assert!(store.backlog().unwrap().is_empty());
    assert_eq!(portfolio(&store)["deliveries"][0]["task_ids"], json!([]));
    db.execute_batch("DROP TRIGGER refuse_receipt").unwrap();
    ok(&store, "work_link", &action);
    assert_eq!(store.backlog().unwrap().len(), 1);
}

#[test]
fn concurrent_edits_to_the_same_revision_have_exactly_one_winner() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let delivery = ok(&store, "work_delivery", &draft("original"))["delivery"].clone();
    let before = store.plan_revision(DATE).unwrap();
    let barrier = &Barrier::new(2);
    let edit = |op: &str| {
        let mut args = draft(op);
        args["id"] = delivery["id"].clone();
        args["expected_revision"] = delivery["revision"].clone();
        args["artifact"] = json!(op);
        args["reason"] = json!("提出範囲の修正");
        let writer = Store::open().unwrap();
        move || {
            barrier.wait();
            tools::dispatch(&writer, "work_delivery", &args)
        }
    };
    let (first, second) = (edit("概要版"), edit("詳細版"));
    let results = std::thread::scope(|s| {
        let handle = s.spawn(first);
        [second(), handle.join().unwrap()]
    });
    assert_eq!(
        results.iter().filter(|v| v["error"].is_string()).count(),
        1,
        "{results:?}"
    );
    let winner = results.iter().find(|v| v["delivery"].is_object()).unwrap();
    let view = portfolio(&store);
    assert_eq!(
        view["deliveries"][0]["artifact"],
        winner["delivery"]["artifact"]
    );
    assert_ne!(store.plan_revision(DATE).unwrap(), before);
}

#[test]
fn completing_work_does_not_record_submission_without_personal_confirmation_and_evidence() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let id = task(&store);
    let mut args = draft("create");
    args["task_ids"] = json!([id]);
    let delivery = ok(&store, "work_delivery", &args)["delivery"].clone();
    let mut action = json!({
        "id":delivery["id"],"expected_revision":delivery["revision"],
        "op_id":"submit","confirmed":true,"evidence":"受付票 A-001"
    });
    rejected(&store, "work_submit", &action);
    assert_eq!(store.get_task(&id).unwrap().state, State::Planned);
    store
        .transition(&id, State::Done, None, Some("原稿確定"))
        .unwrap();
    action["confirmed"] = json!(false);
    rejected(&store, "work_submit", &action);
    action["confirmed"] = json!(true);
    action["evidence"] = json!("  ");
    rejected(&store, "work_submit", &action);
    assert_eq!(portfolio(&store)["deliveries"][0]["status"], "open");
    action["evidence"] = json!("受付票 A-001");
    let recorded = ok(&store, "work_submit", &action);
    assert_eq!(recorded["delivery"]["status"], "submitted");
    assert_eq!(recorded, ok(&store, "work_submit", &action));
    assert_eq!(
        portfolio(&Store::open().unwrap())["deliveries"][0]["status"],
        "submitted"
    );
}
