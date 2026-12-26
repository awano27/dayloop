//! Interruption, carry and reply evidence is local elapsed time, independent
//! of the actual-time samples. No fixture refers to an ordinary ledger.
mod work_support;
use chrono::{DateTime, Utc};
use dayloop::{model::State, store::Store, util};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use work_support::*;

const REPORT: &str = "2020-07-10";
fn signals(s: &Store, date: &str) -> Value {
    call(s, "work_insights", json!({"date":date}))["signals"].clone()
}
fn utc(day: &str, time: &str) -> String {
    DateTime::parse_from_rfc3339(&at(day, time))
        .unwrap()
        .with_timezone(&Utc)
        .to_rfc3339()
}
fn reply(
    db: &Connection,
    id: &str,
    registered: Option<String>,
    received: Option<String>,
    partial: bool,
) {
    let data = json!({"id":id,"counterparty":"仕入先","request":"条件の確認","created_at":registered,
        "reply":{"received_at":received},"status":if partial{"waiting"}else{"replied"}});
    db.execute(
        "INSERT INTO commitment_decisions(id,commitment_id,action,after_data,evidence,decided_at)
        VALUES(?1,?2,'reply',?3,'fixture',?4)",
        params![uid(), id, data.to_string(), utc(REPORT, "16:00")],
    )
    .unwrap();
}

#[test]
fn first_accepted_reply_includes_partial_answers_and_keeps_missing_samples_out_of_median() {
    let h = Home::new();
    let s = h.open();
    let db = h.sql();
    let start = || Some(utc(REPORT, "08:30"));
    let accepted = |clock| Some(utc(REPORT, clock));
    reply(&db, "partial", start(), accepted("09:00"), true);
    reply(&db, "partial", start(), accepted("12:00"), false);
    reply(&db, "complete", start(), accepted("10:00"), false);
    reply(&db, "reverse", start(), accepted("08:00"), false);
    reply(
        &db,
        "decision-before-receipt",
        start(),
        accepted("16:02"),
        false,
    );
    reply(&db, "missing-origin", None, accepted("12:30"), false);
    reply(&db, "missing-receipt", start(), None, false);
    let result = signals(&s, REPORT);
    let replies = result["replies"].as_array().unwrap();
    assert_eq!(replies.len(), 6, "{result}");
    assert_eq!(result["median_reply_min"], 60);
    let first = replies.iter().find(|r| r["id"] == "partial").unwrap();
    assert_eq!(first["minutes"], 30);
    assert!(first["evidence"].as_str().unwrap().contains("一部回答"));
    for id in [
        "reverse",
        "decision-before-receipt",
        "missing-origin",
        "missing-receipt",
    ] {
        let r = replies.iter().find(|r| r["id"] == id).unwrap();
        assert!(r["minutes"].is_null());
        assert!(r["evidence"].as_str().unwrap().contains("欠測"));
    }
    assert_eq!(signals(&s, REPORT), result);
}

#[test]
fn first_reply_uses_the_local_receipt_date_even_if_the_decision_came_later() {
    let h = Home::new();
    let s = h.open();
    let db = h.sql();
    let before = || Some(utc("2020-06-12", "22:00"));
    reply(&db, "old", before(), Some(utc("2020-06-12", "23:59")), true);
    reply(&db, "old", before(), Some(utc(REPORT, "11:00")), false);
    reply(
        &db,
        "boundary",
        before(),
        Some(utc("2020-06-13", "00:00")),
        false,
    );
    let values = signals(&s, REPORT);
    let list = values["replies"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{values}");
    assert_eq!(list[0]["id"], "boundary");
    assert_eq!(values["median_reply_min"], 120);
}

#[test]
fn repeated_copies_of_a_pause_follow_one_carry_without_reusing_its_notes() {
    let h = Home::new();
    let s = h.open();
    day(&s, DAY, "15:00", "18:00", json!([]));
    let t = task(&s, "見積を見直す", 45, DAY);
    call(&s, "start_task", json!({"id":t}));
    let request = json!({"date":DAY,"title":"緊急確認","start":"15:00","requested_by":"16:00",
        "full_min":30,"brief_min":15,"later":"16:30","pause":{"task_id":t,"remaining_min":25}});
    let preview = call(&s, "work_compare", json!({"request":request}));
    let accepted = write(
        &s,
        "work_accept",
        json!({"request":request,"revision":preview["revision"],"choice":"full",
        "resume_note":{"next_step":"単価を照合","memo":"個人用メモ","reference":"個人用資料"}}),
    );
    let id = &accepted["task"]["id"];
    let paused = signals(&s, &util::today());
    assert_eq!(paused["interruptions"].as_array().unwrap().len(), 1);
    assert!(paused["median_resume_min"].is_null());
    call(&s, "finish_task", json!({"id":id}));
    s.adjust_estimate(&t, 15, Some(25), "planned").unwrap();
    let child = s.carry_over(&t, "no_time", "2099-01-06", None).unwrap();
    let resume = call(&s, "work_resumes", json!({}))["items"][0].clone();
    write(
        &s,
        "work_resume",
        json!({"id":child.id,"expected_revision":resume["revision"]}),
    );
    let result = signals(&s, &util::today());
    assert_eq!(
        result["interruptions"].as_array().unwrap().len(),
        1,
        "{result}"
    );
    assert_eq!(&result["interruptions"][0]["id"], id);
    assert!(result["median_resume_min"].is_i64(), "{result}");
    assert_eq!(result["carries"].as_array().unwrap().len(), 1);
    assert_eq!(result["carries"][0]["id"], t);
    assert!(!result.to_string().contains("個人用"));
}

#[test]
fn a_split_waiting_successor_and_regular_completion_do_not_count_as_carries() {
    let h = Home::new();
    let s = h.open();
    let split = task(&s, "分割", 10, DAY);
    s.split(
        &split,
        &["左".into(), "右".into()],
        "作業分割",
        "2099-01-06",
    )
    .unwrap();
    let t = task(&s, "待ち", 10, DAY);
    wait(&s, &t, None);
    let links = dayloop::commitment::blockers(&s).unwrap();
    s.continue_waiting(&t, &links[&t]).unwrap();
    let done = task(&s, "完了", 10, DAY);
    s.transition(&done, State::Done, None, None).unwrap();
    let r = signals(&s, &util::today());
    assert_eq!(r["carries"], json!([]));
    assert_eq!(r["interruptions"], json!([]));
    assert!(r["median_resume_min"].is_null() && r["median_reply_min"].is_null());
}

#[test]
fn deferring_an_interruption_is_a_real_return_point_even_if_the_new_task_is_unfinished() {
    for how in ["carry", "waiting", "split"] {
        let h = Home::new();
        let s = h.open();
        day(&s, DAY, "15:00", "18:00", json!([]));
        let t = task(&s, "元の資料", 45, DAY);
        s.start(&t, None).unwrap();
        let request = json!({"date":DAY,"title":"追加相談","start":"15:00","requested_by":"16:00","full_min":30,
            "brief_min":15,"later":"16:30","pause":{"task_id":t,"remaining_min":25}});
        let preview = call(&s, "work_compare", json!({"request":request}));
        let accepted = write(
            &s,
            "work_accept",
            json!({"request":request,"revision":preview["revision"],
            "choice":"full","resume_note":{"next_step":"資料の続き"}}),
        );
        let id = accepted["task"]["id"].as_str().unwrap();
        match how {
            "carry" => {
                s.carry_over(id, "no_time", "2099-01-06", None).unwrap();
            }
            "waiting" => {
                wait(&s, id, None);
                let blocked = dayloop::commitment::blockers(&s).unwrap();
                s.continue_waiting(id, &blocked[id]).unwrap();
            }
            _ => {
                s.split(
                    id,
                    &["案A".into(), "案B".into()],
                    "個別に確認",
                    "2099-01-06",
                )
                .unwrap();
            }
        }
        let resume = call(&s, "work_resumes", json!({}))["items"][0].clone();
        assert_eq!(resume["ready"], true);
        write(
            &s,
            "work_resume",
            json!({"id":t,"expected_revision":resume["revision"]}),
        );
        let v = signals(&s, &util::today());
        assert!(v["median_resume_min"].is_i64(), "{v}");
    }
}

#[test]
fn resumption_timer_begins_when_the_interruption_ends_and_never_at_the_initial_pause() {
    let h = Home::new();
    let s = h.open();
    let db = h.sql();
    let owner = task(&s, "中断元", 90, REPORT);
    for (i, end) in ["10:00", "11:30", "09:54", "09:30"].iter().enumerate() {
        let id = task(
            &s,
            "同じ名前の割り込み",
            60,
            if i == 2 { "2020-07-09" } else { REPORT },
        );
        if i == 3 {
            s.split(&id, &["左".into(), "右".into()], "複数に分割", REPORT)
                .unwrap();
        } else {
            let leaf = if i == 2 {
                let child = s.carry_over(&id, "no_time", REPORT, None).unwrap().id;
                db.execute(
                    "UPDATE tasks SET closed_at=?2 WHERE id=?1",
                    params![id, utc(REPORT, "09:30")],
                )
                .unwrap();
                child
            } else {
                id.clone()
            };
            db.execute(
                "UPDATE tasks SET state='done',closed_at=?2 WHERE id=?1",
                params![leaf, utc(REPORT, end)],
            )
            .unwrap();
        }
        let mut note = json!({"task_id":owner,"task_title":"中断元","interruption_id":id,"interruption_title":"同じ名前の割り込み",
            "paused_at":utc(REPORT,"09:00")});
        for (n, action) in ["pause", "resume"].iter().enumerate() {
            if *action == "resume" {
                note["resumed_at"] = json!(utc(REPORT, "10:08"));
            }
            db.execute(
                "INSERT INTO work_changes(kind,id,revision,action,after_data,decided_at)
                VALUES('resume',?1,?2,?3,?4,?5)",
                params![
                    owner,
                    (2 * i + n + 1) as i64,
                    *action,
                    note.to_string(),
                    utc(REPORT, "10:08")
                ],
            )
            .unwrap();
        }
    }
    let r = signals(&s, REPORT);
    let items = r["interruptions"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(
        items.iter().filter(|v| v["resume_min"].is_null()).count(),
        2
    );
    assert!(items.iter().any(|v| v["resume_min"] == 8));
    // Carrying at 09:30 releases the original. The child's 09:54 completion
    // is not when the person was first able to return to the original.
    assert!(items
        .iter()
        .any(|v| v["resume_min"] == 38 && v["evidence"].as_str().unwrap().contains("持ち越し")));
    assert_eq!(r["median_resume_min"], 23, "{r}");
    assert!(r["interruptions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["resume_min"].is_null() && r["evidence"].as_str().unwrap().contains("逆転")));
}
