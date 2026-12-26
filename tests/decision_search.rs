//! Acceptance tests for local decision search. A historical explanation belongs
//! to a particular decision, never to a name or to the current date alone.
mod work_support;
use chrono::DateTime;
use dayloop::store::Store;
use serde_json::{json, Value};
use work_support::*;

const Q: &str = "なぜA社の提出日を変更したか";
const NEXT: &str = "2099-01-06";
const LAST: &str = "2099-01-07";

fn new_project(s: &Store, who: &str) -> Value {
    write(
        s,
        "work_delivery",
        json!({"expected_revision":0,"project_name":"設備更新","recipient":who,
        "artifact":"提案書","deadline":at(DAY,"17:00"),"source":"manual","source_ref":"初回会議",
        "evidence":"初回合意","task_ids":[],"commitment_ids":[]}),
    )["delivery"]
        .clone()
}
fn edit(s: &Store, d: &Value, p: &Value, deadline: &str, why: &str, proof: &str) -> Value {
    write(s,"work_delivery",json!({"id":d["id"],"expected_revision":d["revision"],"project_id":p["project_id"],
        "recipient":d["recipient"],"artifact":d["artifact"],"deadline":deadline,"reason":why,
        "source":"meeting","source_ref":"議事録第3号","evidence":proof,"task_ids":[],"commitment_ids":[]}))["delivery"].clone()
}
fn postponed(s: &Store, who: &str, why: &str, proof: &str) -> Value {
    let p = new_project(s, who);
    edit(s, &p, &p, &at(NEXT, "11:00"), why, proof)
}
fn search(s: &Store, args: Value) -> Value {
    call(s, "work_decisions", args)
}
fn single(v: &Value) -> &Value {
    assert_eq!(v["groups"].as_array().unwrap().len(), 1, "{v}");
    &v["groups"][0]
}
fn event(s: &Store, d: &Value) -> Value {
    let v = search(
        s,
        json!({"kind":"delivery","id":d["id"],"deadlines_only":true}),
    );
    let rows = single(&v)["events"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{v}");
    rows[0].clone()
}
fn version(db: &rusqlite::Connection) -> i64 {
    db.query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap()
}
fn correct(entry: &Value, reason: &str, evidence: &str, note: &str) -> Value {
    confirmed(
        json!({"event_id":entry["event_id"],"expected_revision":entry["revision"],
        "reason":reason,"evidence":evidence,"note":note}),
    )
}

#[test]
fn a_natural_question_finds_only_changes_of_the_submission_deadline_in_order_without_writing() {
    let h = Home::new();
    let s = h.open();
    let a = new_project(&s, "A社");
    let b = edit(
        &s,
        &a,
        &a,
        &at(NEXT, "11:00"),
        "先方の承認待ち",
        "承認会議が延期",
    );
    let c = edit(
        &s,
        &b,
        &b,
        b["deadline"].as_str().unwrap(),
        "参照先だけを更新",
        "別紙を追加",
    );
    let d = edit(&s, &c, &c, &at(LAST, "09:00"), "再調整", "先方と再合意");
    postponed(&s, "B社", "別の事情", "別案件の根拠");
    let reader = h.sql();
    let before = version(&reader);
    let v = search(&s, json!({"query":Q}));
    assert_eq!(v["deadlines_only"], true, "{v}");
    assert_eq!(v["ambiguous"], false);
    let g = single(&v);
    assert_eq!(g["kind"], "delivery");
    assert_eq!(g["id"], a["id"]);
    assert_eq!(g["current"], d["deadline"]);
    let history = g["events"].as_array().unwrap();
    assert_eq!(history.len(), 2, "{v}");
    assert_ne!(history[0]["event_id"], history[1]["event_id"]);
    assert!(history
        .iter()
        .all(|r| r["changed"] == true && r["field"] == "提出期限"));
    assert_eq!(history[0]["before"], a["deadline"]);
    assert_eq!(history[0]["after"], b["deadline"]);
    assert_eq!(history[1]["before"], b["deadline"]);
    assert_eq!(history[1]["after"], d["deadline"]);
    assert_eq!(history[0]["reason"], "先方の承認待ち");
    assert_eq!(history[0]["source_ref"], "議事録第3号");
    assert_eq!(history[1]["evidence"], "先方と再合意");
    let instants: Vec<_> = history
        .iter()
        .map(|r| DateTime::parse_from_rfc3339(r["at"].as_str().unwrap()).unwrap())
        .collect();
    assert!(instants[0] <= instants[1]);
    assert!(!v.to_string().contains("別案件の根拠"));
    assert_eq!(v, search(&s, json!({"query":Q})));
    assert_eq!(version(&reader), before);
}

#[test]
fn identical_project_recipient_and_artifact_are_ambiguous_until_scoped_by_exact_id() {
    let h = Home::new();
    let s = h.open();
    let x = postponed(&s, "A社", "本社確認待ち", "本社分の記録");
    let y = postponed(&s, "A社", "支店確認待ち", "支店分の記録");
    let both = search(&s, json!({"query":Q}));
    assert_eq!(both["ambiguous"], true, "{both}");
    assert_eq!(both["groups"].as_array().unwrap().len(), 2);
    for d in [&x, &y] {
        let v = search(&s, json!({"query":Q,"project_id":d["project_id"]}));
        assert_eq!(v["ambiguous"], false, "{v}");
        let g = single(&v);
        assert_eq!(g["project_id"], d["project_id"]);
        assert_eq!(g["id"], d["id"]);
        assert_eq!(g["events"][0]["evidence"], d["evidence"]);
    }
    let right = search(&s, json!({"query":"支店分の記録"}));
    assert_eq!(single(&right)["id"], y["id"]);
    assert!(!right.to_string().contains("本社分の記録"));
}

#[test]
fn moving_an_existing_delivery_does_not_reassign_old_decisions_to_the_new_project() {
    let h = Home::new();
    let s = h.open();
    let a = postponed(&s, "A社", "旧案件の理由", "旧会議の記録");
    let b = new_project(&s, "A社");
    let reassigned = edit(
        &s,
        &a,
        &b,
        a["deadline"].as_str().unwrap(),
        "案件の関連付けを修正",
        "同名を照合",
    );
    let newest = edit(
        &s,
        &reassigned,
        &b,
        &at(LAST, "09:00"),
        "新案件の理由",
        "新会議の記録",
    );
    for (scope, proof, excluded) in [
        (&a, "旧会議の記録", "新会議の記録"),
        (&b, "新会議の記録", "旧会議の記録"),
    ] {
        let v = search(
            &s,
            json!({"kind":"delivery","id":newest["id"],"project_id":scope["project_id"],"deadlines_only":true}),
        );
        let g = single(&v);
        assert_eq!(g["project_id"], scope["project_id"]);
        assert_eq!(g["events"].as_array().unwrap().len(), 1);
        assert_eq!(g["events"][0]["evidence"], proof);
        assert!(!v.to_string().contains(excluded));
    }
}

#[test]
fn a_correction_keeps_the_original_and_previous_correction_without_changing_the_ledger_deadline() {
    let h = Home::new();
    let s = h.open();
    let x = postponed(&s, "A社", "交通事情", "当初のメモ");
    let y = postponed(&s, "A社", "別案件の判断", "未訂正の根拠");
    let portfolio = call(&s, "work_portfolio", json!({}));
    let original = event(&s, &x);
    assert_eq!(original["revision"], 0);
    let args = correct(&original, "担当変更", "再確認した記録", "転記の修正");
    let mut cancel = args.clone();
    cancel["confirmed"] = json!(false);
    reject(&s, "work_correct", cancel);
    let first = call(&s, "work_correct", args.clone());
    let other = h.open();
    let entry = event(&other, &x);
    assert_eq!(entry["revision"], 1);
    reject(
        &s,
        "work_correct",
        correct(&original, "古い判断", "古い証拠", "表示が古い"),
    );
    call(
        &other,
        "work_correct",
        correct(
            &entry,
            "承認日程の変更",
            "議事録の確定版",
            "最終議事録を照合",
        ),
    );
    let reader = h.sql();
    let version_before = version(&reader);
    assert_eq!(call(&s, "work_correct", args.clone()), first);
    let mut conflict = args;
    conflict["reason"] = json!("同じ操作IDの別内容");
    reject(&s, "work_correct", conflict);
    assert_eq!(version(&reader), version_before);
    let final_entry = event(&h.open(), &x);
    assert_eq!(final_entry["event_id"], original["event_id"]);
    assert_eq!(final_entry["revision"], 2);
    assert_eq!(final_entry["before"], original["before"]);
    assert_eq!(final_entry["after"], original["after"]);
    assert_eq!(final_entry["at"], original["at"]);
    assert_eq!(final_entry["original"]["reason"], "交通事情");
    assert_eq!(final_entry["original"]["evidence"], "当初のメモ");
    assert_eq!(final_entry["reason"], "承認日程の変更");
    assert_eq!(final_entry["evidence"], "議事録の確定版");
    let notes = final_entry["corrections"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["reason"], "担当変更");
    assert_eq!(notes[0]["note"], "転記の修正");
    assert_eq!(notes[1]["note"], "最終議事録を照合");
    for note in notes {
        assert!(DateTime::parse_from_rfc3339(note["at"].as_str().unwrap()).is_ok());
    }
    assert_eq!(event(&s, &y)["revision"], 0);
    assert_eq!(
        single(&search(&s, json!({"query":"議事録の確定版"})))["id"],
        x["id"]
    );
    assert_eq!(call(&s, "work_portfolio", json!({})), portfolio);
}

#[test]
fn an_unrelated_registration_is_never_used_as_a_reason_for_a_missing_change() {
    let h = Home::new();
    let s = h.open();
    new_project(&s, "A社");
    postponed(&s, "B社", "よく似た事情", "別件の根拠");
    let reader = h.sql();
    let before = version(&reader);
    for query in [Q, "まったく記録のない会社", "%' OR 1=1 --"] {
        let v = search(&s, json!({"query":query}));
        assert_eq!(v["groups"], json!([]), "{v}");
        assert!(v["message"].as_str().unwrap().contains("不明"));
        assert!(!v.to_string().contains("別件の根拠"));
    }
    assert_eq!(before, version(&reader));
}

#[test]
fn missing_historical_evidence_is_unknown_even_if_the_task_has_a_source_reference() {
    let h = Home::new();
    let s = h.open();
    let t = s
        .add_task(
            "提出準備",
            Some(DAY),
            Some(30),
            "manual",
            Some("登録時の参照先"),
            Some(DAY),
        )
        .unwrap();
    s.carry_over(&t.id, "no_time", NEXT, Some(LAST)).unwrap();
    let v = search(&s, json!({"kind":"task","deadlines_only":true}));
    let change = &single(&v)["events"][0];
    assert_eq!(change["before"], DAY);
    assert_eq!(change["after"], LAST);
    assert_eq!(change["field"], "仕事の期限");
    assert!(change["evidence"].as_str().unwrap().contains("不明"), "{v}");
}

#[test]
fn a_changed_reply_deadline_does_not_explain_a_delivery_or_a_next_check() {
    let h = Home::new();
    let s = h.open();
    let t = task(&s, "回答を待つ", 10, DAY);
    let c = wait(&s, &t, Some(&at(DAY, "15:15")));
    let after = write(
        &s,
        "commitment_check",
        json!({"action":"defer","commitment_id":c["id"],"expected_revision":1,
        "next_check":at(DAY,"15:10"),"reply_due":at(DAY,"15:30"),"evidence":"午後の電話で再合意"}),
    )["commitment"]
        .clone();
    let v = search(
        &s,
        json!({"kind":"commitment","id":c["id"],"deadlines_only":true}),
    );
    let rows = single(&v)["events"].as_array().unwrap();
    let event = rows.iter().find(|r| r["field"] == "返答期限").unwrap();
    assert_eq!(event["before"], c["reply_due"]);
    assert_eq!(event["after"], after["reply_due"]);
    assert_ne!(event["after"], after["next_check"]);
    assert_eq!(event["evidence"], "午後の電話で再合意");
    assert!(rows.iter().all(|r| r["field"] == "返答期限"));
    let checks = search(
        &s,
        json!({"kind":"commitment","id":c["id"],"query":"なぜ次の確認を変更したか"}),
    );
    assert_eq!(single(&checks)["events"][0]["after"], after["next_check"]);
    assert_ne!(single(&checks)["events"][0]["event_id"], event["event_id"]);
    assert_eq!(
        search(&s, json!({"kind":"commitment","id":c["id"]}))["ambiguous"],
        false
    );
}

#[test]
fn changing_recipient_cannot_relabel_an_earlier_decision_or_supply_an_unrelated_current_date() {
    let h = Home::new();
    let s = h.open();
    let mut a = postponed(&s, "A社", "旧社の事情", "旧社の合意");
    a["recipient"] = json!("B社");
    let b = edit(&s, &a, &a, &at(LAST, "12:00"), "新社の事情", "新社の合意");
    let past = search(&s, json!({"query":Q}));
    assert_eq!(single(&past)["current"], Value::Null);
    assert!(!past.to_string().contains("新社"));
    let recent = search(&s, json!({"query":"なぜB社の提出日を変更したか"}));
    assert_eq!(single(&recent)["current"], b["deadline"]);
    let all = search(&s, json!({"kind":"delivery","id":b["id"]}));
    assert_eq!(all["groups"].as_array().unwrap().len(), 2);
    assert_eq!(all["ambiguous"], true);
    for q in [
        "なぜA社の提出日を変更しなかったか",
        "なぜA社の提出日を1月31日に変更したか",
    ] {
        assert_eq!(search(&s, json!({"query":q}))["groups"], json!([]));
    }
    reject(
        &s,
        "work_correct",
        correct(
            &single(&past)["events"][0],
            "旧社の事情",
            "旧社の合意",
            "変更なし",
        ),
    );
}

#[test]
fn every_id_in_a_sole_successor_chain_shows_the_same_latest_due_and_ordered_steps() {
    let h = Home::new();
    let s = h.open();
    let a = s
        .add_task("提出準備", Some(DAY), Some(30), "manual", None, Some(DAY))
        .unwrap();
    let b = s.carry_over(&a.id, "no_time", NEXT, Some(NEXT)).unwrap();
    let c = s.carry_over(&b.id, "no_time", LAST, None).unwrap();
    let d = s
        .carry_over(&c.id, "no_time", "2099-01-08", Some("2099-01-08"))
        .unwrap();
    for id in [&a.id, &b.id, &c.id, &d.id] {
        let view = search(&s, json!({"kind":"task","id":id,"deadlines_only":true}));
        let group = single(&view);
        assert_eq!(group["id"], d.id);
        assert_eq!(group["current"], "2099-01-08");
        let rows = group["events"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["event_id"], format!("task:{}", b.id));
        assert_eq!(rows[1]["event_id"], format!("task:{}", d.id));
    }
}

#[test]
fn a_short_id_and_a_guessed_event_key_cannot_select_or_correct_an_unrelated_record() {
    let h = Home::new();
    let s = h.open();
    let d = postponed(&s, "A社", "確認待ち", "更新会議の合意");
    let original = event(&s, &d);
    let reader = h.sql();
    let before = version(&reader);
    for args in [
        json!({"kind":"delivery","id":dayloop::util::short(d["id"].as_str().unwrap())}),
        json!({"kind":"delivery","id":"%"}),
        json!({"project_id":"設備更新"}),
    ] {
        let v = dayloop::tools::dispatch(&s, "work_decisions", &args);
        assert!(v["error"].is_string() || v["groups"] == json!([]), "{v}");
        assert!(!v.to_string().contains("更新会議の合意"));
    }
    let key = original["event_id"].as_str().unwrap();
    for invalid in [format!("{key}-extra"), uid(), "%".to_owned()] {
        let mut args = correct(&original, "変更", "追加資料", "記録の見直し");
        args["event_id"] = json!(invalid);
        reject(&s, "work_correct", args);
    }
    assert_eq!(event(&s, &d), original);
    assert_eq!(version(&reader), before);
}

#[test]
fn failed_correction_leaves_neither_an_edit_nor_a_receipt() {
    let h = Home::new();
    let s = h.open();
    let d = postponed(&s, "A社", "原理由", "原記録");
    let original = event(&s, &d);
    let args = correct(&original, "訂正後", "新しい根拠", "追加確認");
    let reader = h.sql();
    reader
        .execute_batch(
            "CREATE TRIGGER test_receipt_failure BEFORE INSERT ON work_operations
        BEGIN SELECT RAISE(ABORT,'test receipt failure'); END;",
        )
        .unwrap();
    let before = version(&reader);
    reject(&s, "work_correct", args);
    assert_eq!(event(&s, &d), original);
    assert_eq!(version(&reader), before);
}
