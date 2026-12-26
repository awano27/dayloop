//! A mistaken completion can be taken back until its day or a submission is final.
mod work_support;
use dayloop::{model::State, observe, util};
use serde_json::json;
use work_support::*;

fn stops(h: &Home, id: &str) -> Vec<(String, Option<String>)> {
    h.sql()
        .prepare("SELECT start_kind,stop_kind FROM work_intervals WHERE task_id=?1 ORDER BY seq")
        .unwrap()
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}
fn pair(start: &str, stop: Option<&str>) -> (String, Option<String>) {
    (start.into(), stop.map(Into::into))
}

#[test]
fn a_task_returns_to_the_state_it_was_finished_from() {
    let h = Home::new();
    let s = h.open();
    let today = util::today();
    let planned = task(&s, "未着手", 20, &today);
    let started = task(&s, "進行中", 20, &today);
    let unplanned = s
        .add_task("未計画", None, None, "manual", None, None)
        .unwrap()
        .id;
    call(&s, "start_task", json!({"id":started}));
    for (id, state) in [
        (&planned, State::Planned),
        (&started, State::InProgress),
        (&unplanned, State::Backlog),
    ] {
        call(&s, "finish_task", json!({"id":id,"evidence":"誤操作"}));
        call(&s, "reopen_task", json!({"id":id}));
        let t = s.get_task(id).unwrap();
        assert_eq!(t.state, state, "{}", t.title);
        assert!(t.closed_at.is_none() && t.evidence.is_none());
        reject(&s, "reopen_task", json!({"id":id}));
    }
    assert!(stops(&h, &planned).is_empty() && stops(&h, &unplanned).is_empty());
    assert_eq!(
        stops(&h, &started),
        [pair("start", Some("pause")), pair("restart", None)]
    );
    call(&s, "finish_task", json!({"id":started}));
    assert_eq!(s.get_task(&started).unwrap().state, State::Done);
}

#[test]
fn undo_does_not_take_the_clock_from_another_task() {
    let h = Home::new();
    let s = h.open();
    let today = util::today();
    let first = task(&s, "先の仕事", 20, &today);
    let other = task(&s, "次の仕事", 20, &today);
    call(&s, "start_task", json!({"id":first}));
    call(&s, "finish_task", json!({"id":first}));
    call(&s, "start_task", json!({"id":other}));
    call(&s, "reopen_task", json!({"id":first}));
    assert_eq!(s.get_task(&first).unwrap().state, State::InProgress);
    assert_eq!(stops(&h, &first), [pair("start", Some("pause"))]);
    assert_eq!(
        call(&s, "work_timing", json!({}))["running"]["task_id"],
        json!(other)
    );
}

#[test]
fn a_started_successor_waits_again() {
    let h = Home::new();
    let s = h.open();
    let today = util::today();
    let first = task(&s, "前提", 20, &today);
    let next = task(&s, "後続", 20, &today);
    write(
        &s,
        "work_dependency",
        json!({"task_id":next,"predecessor_ids":[first],"continuous":false,"expected_revision":0,"evidence":"順序を確認"}),
    );
    call(&s, "finish_task", json!({"id":first}));
    call(&s, "start_task", json!({"id":next}));
    call(&s, "reopen_task", json!({"id":first}));
    assert_eq!(s.get_task(&first).unwrap().state, State::Planned);
    assert_eq!(stops(&h, &next), [pair("start", Some("dependency"))]);
    reject(&s, "finish_task", json!({"id":next}));
}

#[test]
fn closed_days_and_submissions_stay_final() {
    let h = Home::new();
    let s = h.open();
    let sent = task(&s, "提案書", 20, DAY);
    let d = delivery(&s, &[&sent], &at(DAY, "17:00"), 0, false);
    call(&s, "finish_task", json!({"id":sent}));
    write(
        &s,
        "work_submit",
        json!({"id":d["id"],"expected_revision":d["revision"],"evidence":"送付済み"}),
    );
    reject(&s, "reopen_task", json!({"id":sent}));
    assert_eq!(s.get_task(&sent).unwrap().state, State::Done);

    let day = "2026-09-03";
    let old = task(&s, "確定した仕事", 20, day);
    call(&s, "finish_task", json!({"id":old}));
    s.close_day_with_journal(day).unwrap();
    assert!(s.get_day(day).unwrap().unwrap().closed_at.is_some());
    reject(&s, "reopen_task", json!({"id":old}));
    assert_eq!(s.get_task(&old).unwrap().state, State::Done);
}

#[test]
fn a_rejected_source_neither_completes_the_task_again_nor_becomes_measured_work() {
    let h = Home::new();
    let s = h.open();
    let today = util::today();
    let source = "github:pr:dayloop#7";
    let id = s
        .add_task("PRを出す", None, Some(20), "ticket", Some(source), Some(&today))
        .unwrap()
        .id;
    call(&s, "start_task", json!({"id":id}));
    let seen = [(source.to_string(), observe::Sight::Closed)].into();
    assert_eq!(observe::apply(&s, &today, &seen).unwrap(), 1);
    call(&s, "reopen_task", json!({"id":id}));
    let t = s.get_task(&id).unwrap();
    assert_eq!(t.state, State::InProgress);
    assert!(t.decided_by.is_none());
    assert_eq!(stops(&h, &id)[0], pair("start", Some("automatic")));
    for _ in 0..2 {
        assert_eq!(observe::apply(&s, &today, &seen).unwrap(), 0);
        call(&s, "finish_task", json!({"id":id}));
        call(&s, "reopen_task", json!({"id":id}));
    }
}
