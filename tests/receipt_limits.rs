mod work_support;
use dayloop::{capacity, order};
use serde_json::json;
use work_support::*;

#[test]
fn a_movable_short_task_does_not_displace_the_last_continuous_window() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let a = task(&s, "提案書", 45, DAY);
    let b = task(&s, "別の資料", 25, DAY);
    wait(&s, &a, Some(&at(DAY, "15:15")));
    delivery(&s, &[&a], &at(DAY, "17:00"), 0, true);
    delivery(&s, &[&b], &at(DAY, "16:55"), 0, true);
    let r = capacity::plan(&s, DAY).unwrap();
    assert_eq!(r.slots[0].end, "16:55");
    assert_eq!(r.reservations[0].end, "16:00");
    assert!(r.deadlines.iter().all(|x| x.late_min == Some(0)));
}

#[test]
fn late_sync_of_a_different_answer_does_not_roll_back_the_notification_watermark() {
    let home = Home::new();
    let s = home.open();
    let a = task(&s, "比較", 15, DAY);
    let b = task(&s, "提出", 45, DAY);
    let c = call(
        &s,
        "commitment_register",
        json!({"op_id":uid(),"request":"金額と納期","counterparty":"営業部",
        "source":"manual","next_check":at(DAY,"15:05"),"evidence":"依頼",
        "requirements":[{"name":"金額","task_ids":[a]},{"name":"納期","task_ids":[b]}]}),
    )["commitment"]
        .clone();
    let first = chrono::Utc::now() + chrono::Duration::seconds(2);
    let second = first - chrono::Duration::seconds(1);
    let price = write(
        &s,
        "record_reply",
        json!({"commitment_id":c["id"],"expected_revision":1,
        "occurred_at":first.to_rfc3339(),"received_items":["金額"],"evidence":"金額確認"}),
    );
    assert!(dayloop::followup::detect(
        &s,
        "mail",
        "later-sync",
        "営業部",
        "Re: 納期",
        &second.to_rfc3339(),
        None
    )
    .unwrap());
    let pending = call(&s, "commitment_list", json!({}))["pending_updates"][0].clone();
    let after = write(
        &s,
        "commitment_apply",
        json!({"commitment_id":c["id"],"expected_revision":2,
        "received_items":["納期"],"update_id":pending["id"]}),
    );
    assert_eq!(
        after["commitment"]["last_source_at"],
        price["commitment"]["last_source_at"]
    );
    assert_eq!(after["commitment"]["status"], "replied");
    assert!(s.get_task(&b).unwrap().state.is_open());
}

#[test]
fn last_continuous_slot_and_reserved_time_are_separate_from_work_and_checks() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let p = task(&s, "提案書", 45, DAY);
    let c = wait(&s, &p, Some(&at(DAY, "15:15")));
    delivery(&s, &[&p], &at(DAY, "17:00"), 0, true);
    let other = task(&s, "別の仕事", 20, DAY);
    let r = capacity::plan(&s, DAY).unwrap();
    assert_eq!(r.reserved_min, 45);
    assert_eq!(r.reservations[0].start, "15:15");
    assert_eq!(r.reservations[0].end, "16:00");
    assert_eq!(r.slots[0].start, "16:30");
    assert_eq!(r.slots[0].id, other);
    assert_eq!(r.deadlines[0].latest.as_deref(), Some("15:15"));
    assert_eq!(r.deadlines[0].finish.as_deref(), Some("16:00"));
    assert_eq!(r.deadlines[0].waiting_for, ["仕入先 / 納期"]);
    assert_eq!(r.deadlines[0].status, "waiting");
    assert!(order::next_open(&s, DAY).unwrap().is_none());
    let brief = call(&s, "work_brief", json!({"date":DAY}));
    assert_eq!(brief["brief"]["decision"]["kind"], "wait");
    assert_eq!(brief["brief"]["decision"]["id"], c["id"]);
    assert!(s.events_for_day(DAY).unwrap().is_empty());
    write(
        &s,
        "commitment_check",
        json!({"action":"defer","commitment_id":c["id"],"expected_revision":1,
        "next_check":at(DAY,"15:10"),"reply_due":at(DAY,"15:30"),"evidence":"納期回答が遅れる"}),
    );
    let updated = capacity::plan(&s, DAY).unwrap();
    assert_eq!(updated.deadlines[0].finish.as_deref(), Some("17:15"));
    assert_eq!(updated.deadlines[0].late_min, Some(15));
    assert_eq!(updated.deadlines[0].status, "late");
    let waits = call(&s, "commitment_list", json!({}));
    assert_ne!(
        waits["commitments"][0]["reply_due"],
        waits["commitments"][0]["next_check"]
    );
}

#[test]
fn bookings_share_one_clock_and_a_full_day_never_offers_overflow_as_next() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "16:00", json!([]));
    for n in 0..2 {
        let t = task(&s, &format!("提出{n}"), 30, DAY);
        wait(&s, &t, Some(&at(DAY, "15:00")));
        delivery(&s, &[&t], &at(DAY, "16:00"), 0, true);
    }
    let overflow = task(&s, "割り込み", 5, DAY);
    let r = capacity::plan(&s, DAY).unwrap();
    assert_eq!(r.reservations.len(), 2);
    assert_eq!(r.reservations[0].end, r.reservations[1].start);
    assert_eq!(r.reserved_min, 60);
    assert_eq!(r.overflow, vec![overflow]);
    assert!(order::next_open(&s, DAY).unwrap().is_none());
}

#[test]
fn partial_inputs_and_later_days_do_not_imply_a_complete_prediction() {
    let home = Home::new();
    let s = home.open();
    let t = task(&s, "作成", 0, DAY);
    let u = task(&s, "確認", 10, "2099-01-06");
    wait(&s, &t, None);
    delivery(&s, &[&t], &at(DAY, "17:00"), 0, true);
    let a = capacity::plan(&s, DAY).unwrap();
    assert_eq!(a.deadlines[0].status, "unknown");
    assert!(a.deadlines[0].finish.is_none() && a.deadlines[0].latest.is_none());
    for expected in ["予定", "残り時間", "返答"] {
        assert!(a.deadlines[0].notes.iter().any(|n| n.contains(expected)));
    }
    day(&s, DAY, "15:00", "18:00", meeting());
    s.adjust_estimate(&t, 45, None, "planned").unwrap();
    let new = task(&s, "準備", 20, DAY);
    delivery(&s, &[&new, &u], &at("2099-01-06", "17:00"), 0, true);
    let b = capacity::plan(&s, DAY).unwrap();
    assert_eq!(b.deadlines[0].latest.as_deref(), Some("15:15"));
    assert_eq!(b.deadlines[0].status, "unknown");
    assert_eq!(b.reserved_min, 45);
    assert_eq!(b.deadlines[1].status, "unknown");
    assert!(b.deadlines[1].finish.is_none());
}

#[test]
fn a_predecessor_must_end_before_the_successors_last_continuous_slot() {
    let home = Home::new();
    let s = home.open();
    day(
        &s,
        DAY,
        "14:45",
        "16:15",
        json!([{"start":"15:45","end":"16:00","subject":"会議"}]),
    );
    let a = task(&s, "金額確定", 15, DAY);
    let b = task(&s, "提案書の提出", 45, DAY);
    wait(&s, &a, Some(&at(DAY, "14:45")));
    delivery(&s, &[&a, &b], &at(DAY, "16:15"), 0, true);
    write(
        &s,
        "work_dependency",
        json!({"task_id":b,"predecessor_ids":[a],"continuous":true,
        "expected_revision":0,"evidence":"金額の確定が必要"}),
    );
    let p = capacity::plan(&s, DAY).unwrap();
    assert_eq!(p.deadlines[0].latest.as_deref(), Some("14:45"));
    assert_eq!(p.deadlines[0].finish.as_deref(), Some("15:45"));
}

#[test]
fn splitting_requires_explicit_consent_and_buffer_moves_the_cutoff() {
    let home = Home::new();
    let s = home.open();
    day(&s, DAY, "15:00", "18:00", meeting());
    let t = task(&s, "確認", 45, DAY);
    wait(&s, &t, Some(&at(DAY, "15:30")));
    delivery(&s, &[&t], &at(DAY, "17:00"), 10, false);
    let r = capacity::plan(&s, DAY).unwrap();
    assert_eq!(r.reservations.len(), 2);
    assert_eq!(r.deadlines[0].latest.as_deref(), Some("15:35"));
    assert_eq!(r.deadlines[0].finish.as_deref(), Some("16:45"));
    assert_eq!(r.deadlines[0].status, "waiting");
}
