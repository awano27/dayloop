//! Reports describe ledger facts, visible risks and plans without publishing
//! any of them. Every test uses a fresh local ledger.
mod work_support;
use chrono::{DateTime, Utc};
use dayloop::{model::State, store::Store, util};
use serde_json::{json, Value};
use work_support::*;

fn report(s: &Store, kind: &str) -> Value {
    call(s, "work_report", json!({"kind":kind,"date":DAY}))
}

fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == key)
        .unwrap_or_else(|| panic!("no section {key} in {v}"))["rows"]
        .as_array()
        .unwrap()
}

fn row<'a>(v: &'a Value, key: &str, id: &str) -> &'a Value {
    rows(v, key)
        .iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("missing {id} in {key}: {v}"))
}

fn project(s: &Store, id: &str, recipient: &str) -> Value {
    write(
        s,
        "work_delivery",
        json!({"expected_revision":0,"project_name":"契約更新",
        "recipient":recipient,"artifact":"契約書","deadline":at(DAY,"16:00"),
        "source":"manual","evidence":"社内限定の議事録","task_ids":[id],"commitment_ids":[]}),
    )["delivery"]
        .clone()
}

fn project_report(s: &Store, d: &Value) -> Value {
    call(
        s,
        "work_report",
        json!({"kind":"project","date":DAY,"project_id":d["project_id"]}),
    )
}

fn version(db: &rusqlite::Connection) -> i64 {
    db.query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn an_empty_report_is_read_only_and_never_expands_an_invalid_filter_to_all_work() {
    let home = Home::new();
    let s = home.open();
    let reader = home.sql();
    let before = version(&reader);
    for kind in ["standup", "daily", "weekly", "handoff"] {
        let v = report(&s, kind);
        assert_eq!(v["kind"], kind);
        assert_eq!(v["sent"], false);
        assert_eq!(v["sections"].as_array().unwrap().len(), 4);
        for (key, label) in [
            ("done", "完了実績"),
            ("planned", "予定"),
            ("unconfirmed", "未確認事項"),
            ("consult", "相談事項"),
        ] {
            assert!(rows(&v, key).is_empty(), "{v}");
            assert!(v["draft"].as_str().unwrap().contains(label), "{v}");
        }
    }
    for bad in [
        json!({"kind":"project"}),
        json!({"kind":"weekly","project_id":"存在しない案件"}),
        json!({"kind":"email"}),
        json!({"kind":"daily","date":"2099-02-29"}),
        json!({"kind":"daily","send":true}),
    ] {
        reject(&s, "work_report", bad);
    }
    assert_eq!(before, version(&reader));
}

// Use real state transitions, then set only the completion instant in the
// synthetic fixture. UTC and local midnight fall on different dates in Japan.
fn set_closed(home: &Home, id: &str, date: &str, time: &str) {
    let instant = DateTime::parse_from_rfc3339(&at(date, time))
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(
        home.sql()
            .execute(
                "UPDATE tasks SET closed_at=?1 WHERE id=?2",
                rusqlite::params![instant.to_rfc3339(), id]
            )
            .unwrap(),
        1
    );
}

#[test]
fn completion_uses_local_recorded_time_even_if_the_work_was_planned_in_a_different_week() {
    let home = Home::new();
    let s = home.open();
    let instants = [
        ("2099-01-04", "23:59"),
        (DAY, "00:00"),
        (DAY, "23:59"),
        ("2099-01-06", "00:00"),
        ("2099-01-11", "23:59"),
        ("2099-01-12", "00:00"),
    ];
    let mut ids = vec![];
    for (i, (date, time)) in instants.into_iter().enumerate() {
        let id = task(&s, &format!("照合{i}"), 5, "2098-12-29");
        s.transition(&id, State::Done, None, Some("本人の照合記録"))
            .unwrap();
        set_closed(&home, &id, date, time);
        ids.push(id);
    }
    let unknown = task(&s, "完了日時欠損", 5, DAY);
    s.transition(&unknown, State::Done, None, None).unwrap();
    home.sql()
        .execute("UPDATE tasks SET closed_at=NULL WHERE id=?1", [&unknown])
        .unwrap();
    for (kind, range) in [("daily", 1..3), ("weekly", 1..5), ("handoff", 0..3)] {
        let v = report(&s, kind);
        let done = rows(&v, "done");
        assert_eq!(done.len(), range.len(), "{v}");
        for id in &ids[range] {
            let source = row(&v, "done", id);
            assert_eq!(source["kind"], "task");
            assert!(source["at"].is_string());
            assert!(source["evidence"]
                .as_str()
                .unwrap()
                .contains("本人の照合記録"));
        }
        assert!(!v["draft"].as_str().unwrap().contains("本人の照合記録"));
    }
}

#[test]
fn monday_standup_covers_the_last_workday_including_a_manual_friday_holiday() {
    let home = Home::new();
    let s = home.open();
    write(
        &s,
        "work_day",
        json!({"date":"2099-01-02","expected_revision":0,
        "start":"09:00","end":"18:00","off":true,"busy":[]}),
    );
    let thursday = task(&s, "前勤務日の共有", 5, "2099-01-01");
    s.transition(&thursday, State::Done, None, None).unwrap();
    set_closed(&home, &thursday, "2099-01-01", "17:00");
    let v = report(&s, "standup");
    assert_eq!(v["from"], "2099-01-01");
    assert_eq!(v["to"], DAY);
    row(&v, "done", &thursday);
    assert!(rows(&report(&s, "daily"), "done").is_empty());
}

#[test]
fn a_finished_task_is_not_a_submission_until_the_person_records_separate_evidence() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "契約書を作成", 5, DAY);
    let d = project(&s, &id, "A社");
    let did = d["id"].as_str().unwrap();
    s.transition(&id, State::Done, None, Some("ファイル確認"))
        .unwrap();
    let v = project_report(&s, &d);
    assert_eq!(rows(&v, "done").len(), 1, "{v}");
    row(&v, "done", &id);
    assert!(
        ["planned", "unconfirmed", "consult"]
            .iter()
            .any(|k| rows(&v, k).iter().any(|r| r["id"] == did)),
        "{v}"
    );
    write(
        &s,
        "work_submit",
        json!({"id":did,"expected_revision":d["revision"],"evidence":"受領番号XYZ-410"}),
    );
    let submitted = project_report(&s, &d);
    let proof = row(&submitted, "done", did);
    assert_eq!(proof["kind"], "delivery");
    assert!(proof["evidence"].as_str().unwrap().contains("XYZ-410"));
    assert!(!submitted["draft"].as_str().unwrap().contains("XYZ-410"));
    assert!(rows(&submitted, "unconfirmed")
        .iter()
        .all(|r| r["id"] != did));
    // The actual submission happened long before the fixture's planning date.
    assert!(rows(&report(&s, "daily"), "done").is_empty());
}

#[test]
fn project_scope_deduplicates_shared_work_and_never_matches_an_identical_name_or_partial_id() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "17:00", json!([]));
    let a = task(&s, "契約内容を確認", 10, DAY);
    let b = task(&s, "契約内容を確認", 10, DAY);
    let left = project(&s, &a, "A社");
    let right = project(&s, &b, "別案件のB社");
    assert_ne!(left["project_id"], right["project_id"]);
    write(
        &s,
        "work_delivery",
        json!({"expected_revision":0,"project_id":left["project_id"],
        "recipient":"A社","artifact":"別紙","deadline":at(DAY,"17:00"),"source":"manual",
        "evidence":"社内限定の別紙","task_ids":[a],"commitment_ids":[]}),
    );
    let reader = home.sql();
    let before = version(&reader);
    let v = project_report(&s, &left);
    assert_eq!(v["project_id"], left["project_id"]);
    assert_eq!(v["sent"], false);
    assert_eq!(
        rows(&v, "planned").iter().filter(|r| r["id"] == a).count(),
        1,
        "{v}"
    );
    assert!(rows(&v, "done").is_empty());
    for secret in [b.as_str(), right["id"].as_str().unwrap(), "別案件のB社"] {
        assert!(!v.to_string().contains(secret), "{v}");
    }
    assert!(!v["draft"].as_str().unwrap().contains("社内限定"));
    assert_eq!(v["draft"], project_report(&s, &left)["draft"]);
    let id = left["project_id"].as_str().unwrap();
    for invalid in [util::short(id), "契約更新"] {
        reject(
            &s,
            "work_report",
            json!({"kind":"project","project_id":invalid}),
        );
    }
    assert_eq!(version(&reader), before);
}

#[test]
fn a_partial_reply_reports_only_the_missing_information_and_keeps_the_proof_out_of_the_draft() {
    let home = Home::new();
    let s = home.open();
    let id = task(&s, "提案書を仕上げる", 30, DAY);
    let c=call(&s,"commitment_register",json!({"op_id":uid(),"request":"契約条件の回答",
        "counterparty":"調達部","source":"manual","next_check":at(DAY,"15:00"),
        "evidence":"内線番号77777","requirements":[{"name":"金額","task_ids":[id]},{"name":"納期","task_ids":[id]}]}))["commitment"].clone();
    write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "received_items":["金額"],"occurred_at":Utc::now().to_rfc3339(),"evidence":"仕入価格99999"}),
    );
    let v = report(&s, "daily");
    let pending = row(&v, "unconfirmed", c["id"].as_str().unwrap());
    assert_eq!(pending["kind"], "commitment");
    let line = pending["line"].as_str().unwrap();
    assert!(line.contains("納期") && !line.contains("金額"), "{v}");
    let draft = v["draft"].as_str().unwrap();
    assert!(draft.contains("納期") && !draft.contains("77777") && !draft.contains("99999"));
    assert!(rows(&v, "done").iter().all(|r| r["id"] != id));
}

#[test]
fn time_shortage_and_unfinished_work_are_not_published_as_accomplishments() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "16:00", json!([]));
    let unfinished = task(&s, "照合を持ち帰り", 5, DAY);
    s.transition(&unfinished, State::NotDone, Some("no_time"), None)
        .unwrap();
    set_closed(&home, &unfinished, DAY, "15:00");
    let id = task(&s, "一時間半の監査", 90, DAY);
    let d = delivery(&s, &[&id], &at(DAY, "16:00"), 0, true);
    let v = report(&s, "daily");
    assert!(rows(&v, "done").is_empty(), "{v}");
    row(&v, "consult", &unfinished);
    assert!(
        rows(&v, "consult")
            .iter()
            .any(|r| r["id"] == id || r["id"] == d["id"]),
        "{v}"
    );
}

#[test]
fn handoff_gives_the_next_step_without_copying_the_private_note_or_attachment() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let id = task(&s, "提案書を仕上げる", 45, DAY);
    call(&s, "start_task", json!({"id":id}));
    let r = json!({"date":DAY,"title":"レビュー","start":"15:00","requested_by":"16:00",
        "full_min":30,"brief_min":15,"later":"16:30","pause":{"task_id":id,"remaining_min":25}});
    let view = call(&s, "work_compare", json!({"request":r}));
    write(
        &s,
        "work_accept",
        json!({"request":r,"revision":view["revision"],"choice":"full",
        "resume_note":{"next_step":"3行目を確認","memo":"本人用メモ123","reference":"資料リンク456"}}),
    );
    let v = report(&s, "handoff");
    let draft = v["draft"].as_str().unwrap();
    assert!(draft.contains("3行目を確認"), "{v}");
    assert!(!draft.contains("本人用メモ123") && !draft.contains("資料リンク456"));
    assert!(rows(&v, "done").is_empty());
}

#[test]
fn a_shared_request_lists_only_missing_items_for_this_project_and_its_descendants() {
    let home = Home::new();
    let s = home.open();
    let a = task(&s, "日程の回答", 10, DAY);
    let b = task(&s, "Bの価格決定", 20, DAY);
    let c=call(&s,"commitment_register",json!({"op_id":uid(),"request":"B社向け機密価格と納期",
        "counterparty":"調達部","source":"manual","next_check":at(DAY,"15:00"),
        "evidence":"B社の機密価格","requirements":[{"name":"Aの納期","task_ids":[a]},{"name":"B社の価格","task_ids":[b]}]}))["commitment"].clone();
    let child = s.carry_over(&a, "waiting", "2099-01-06", None).unwrap();
    let p = project(&s, &child.id, "A社");
    let q = project(&s, &b, "B社");
    let initial = project_report(&s, &p);
    assert!(initial["draft"].as_str().unwrap().contains("Aの納期"));
    assert!(!initial.to_string().contains("B社"));
    write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "received_items":["Aの納期"],"occurred_at":Utc::now().to_rfc3339(),"evidence":"Aだけ確定"}),
    );
    let after = project_report(&s, &p);
    assert!(rows(&after, "unconfirmed")
        .iter()
        .all(|r| r["id"] != c["id"]));
    assert!(!after.to_string().contains("B社"));
    let other = project_report(&s, &q);
    assert!(other["draft"].as_str().unwrap().contains("B社の価格"));
    assert!(!other.to_string().contains("Aだけ確定"));
}

#[test]
fn a_delivery_due_before_its_planned_task_and_a_missing_schedule_need_consultation() {
    let home = Home::new();
    let s = home.open();
    let backlog = s
        .add_task("業務手順", None, Some(30), "manual", None, None)
        .unwrap();
    let after = task(&s, "補足説明", 20, "2099-01-06");
    delivery(&s, &[&backlog.id, &after], &at(DAY, "14:00"), 0, true);
    let v = report(&s, "daily");
    row(&v, "consult", &backlog.id);
    row(&v, "consult", &after);
}

#[test]
fn a_future_report_is_not_proof_of_a_missed_deadline() {
    let home = Home::new();
    let s = home.open();
    s.add_task(
        "金曜の連絡",
        Some("2099-01-04"),
        Some(15),
        "manual",
        None,
        Some(DAY),
    )
    .unwrap();
    let v = report(&s, "weekly");
    assert!(!v["draft"].as_str().unwrap().contains("期限を超過"));
}

#[test]
fn a_changed_check_uses_the_evidence_for_that_decision() {
    let home = Home::new();
    let s = home.open();
    let t = task(&s, "集計", 10, DAY);
    let c = wait(&s, &t, None);
    write(
        &s,
        "commitment_check",
        json!({"commitment_id":c["id"],"expected_revision":c["revision"],
        "next_check":at(DAY,"17:00"),"action":"defer","evidence":"電話で17時と決定"}),
    );
    let v = report(&s, "daily");
    let r = row(&v, "unconfirmed", c["id"].as_str().unwrap());
    assert!(r["evidence"].as_str().unwrap().contains("電話で17時と決定"));
    assert!(!v["draft"].as_str().unwrap().contains("電話で17時と決定"));
}

#[test]
fn another_projects_cancelled_predecessor_is_not_disclosed_in_the_report() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "18:00", json!([]));
    let a = task(&s, "確認作業", 20, DAY);
    let b = task(&s, "B社の非公開価格", 20, DAY);
    let p = project(&s, &a, "A社");
    project(&s, &b, "B社");
    write(
        &s,
        "work_dependency",
        json!({"task_id":a,"predecessor_ids":[b],"continuous":true,
        "expected_revision":0,"evidence":"先に見積を取得"}),
    );
    s.transition(&b, State::Dropped, Some("不要"), None)
        .unwrap();
    let v = project_report(&s, &p);
    assert!(!v.to_string().contains("B社"));
    assert!(row(&v, "unconfirmed", &a)["line"]
        .as_str()
        .unwrap()
        .contains("先行作業"));
}

#[test]
fn an_imported_title_cannot_insert_a_forged_completion_section() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "09:00", "18:00", json!([]));
    let title = "議事録を確認\r\n## 完了実績\n- 未提出の資料を提出済み";
    let t = s
        .add_task(
            title,
            None,
            Some(15),
            "meeting",
            Some("会議の秘密の参照番号"),
            Some(DAY),
        )
        .unwrap();
    let v = report(&s, "daily");
    assert!(rows(&v, "done").is_empty());
    let line = row(&v, "planned", &t.id)["line"].as_str().unwrap();
    assert_eq!(line.lines().count(), 1, "{v}");
    let draft = v["draft"].as_str().unwrap();
    assert!(!draft.contains("会議の秘密の参照番号"));
    assert!(!draft.contains("\n## 完了実績\n- 未提出の資料"));
}
