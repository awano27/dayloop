//! Exercise the public tool contract and the guards shared by other entry points.
mod work_support;
use dayloop::{model::State, store::Store};
use serde_json::{json, Value};
use work_support::*;

fn args(id: &str, requires: &[&str], revision: i64) -> Value {
    confirmed(
        json!({"task_id":id,"predecessor_ids":requires,"continuous":true,
        "expected_revision":revision,"evidence":"作業手順を確認"}),
    )
}
fn link(s: &Store, id: &str, requires: &[&str]) -> Value {
    call(s, "work_dependency", args(id, requires, 0))["dependency"].clone()
}
fn get(s: &Store) -> Value {
    call(s, "work_dependencies", json!({}))
}
fn entry(s: &Store, id: &str) -> Value {
    get(s)["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()
        .clone()
}
fn counts(h: &Home) -> (i64, i64, i64) {
    h.sql().query_row("SELECT (SELECT count(*) FROM work_records),(SELECT count(*) FROM work_changes),(SELECT count(*) FROM work_operations)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
}

#[test]
fn two_same_named_predecessors_are_both_required_in_every_entry_point() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "仕様を確認", 10, DAY);
    let b = task(&s, "仕様を確認", 15, DAY);
    let c = task(&s, "送付", 10, DAY);
    link(&s, &c, &[&a, &b]);
    assert_eq!(get(&s)["predecessors"][&c].as_array().unwrap().len(), 2);
    reject(&s, "start_task", json!({"id":c}));
    reject(&s, "finish_task", json!({"id":c}));
    assert!(s
        .apply_markdown_import(DAY, std::slice::from_ref(&c), &["未登録の追加".into()])
        .is_err());
    assert_eq!(s.tasks_for_day(DAY).unwrap().len(), 3);
    s.transition(&a, State::Done, None, None).unwrap();
    assert_eq!(get(&s)["predecessors"][&c], json!([b]));
    assert!(s.transition(&c, State::InProgress, None, None).is_err());
    s.transition(&b, State::Done, None, None).unwrap();
    assert!(get(&s)["predecessors"][&c].is_null());
    assert_eq!(
        entry(&s, &c)["predecessor_ids"].as_array().unwrap().len(),
        2
    );
    call(&s, "start_task", json!({"id":c}));
    call(&s, "finish_task", json!({"id":c}));
    assert!(get(&s)["items"].as_array().unwrap().is_empty());
}

#[test]
fn invalid_inputs_and_stale_revisions_do_not_write() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "A", 10, DAY);
    let b = task(&s, "B", 10, DAY);
    let before = counts(&h);
    for v in [
        args(&a, &[&a], 0),
        args(&a, &[&b, &b], 0),
        args(&a[..9], &[&b], 0),
        args(&a, &[&b[..9]], 0),
        args(&a, &["missing"], 0),
    ] {
        reject(&s, "work_dependency", v);
    }
    let mut invalid = args(&a, &[], 0);
    invalid["evidence"] = json!(" ");
    reject(&s, "work_dependency", invalid);
    let mut unconfirmed = args(&a, &[], 0);
    unconfirmed["confirmed"] = json!(false);
    reject(&s, "work_dependency", unconfirmed);
    assert_eq!(counts(&h), before);
    let input = args(&a, &[&b], 0);
    let first = call(&s, "work_dependency", input.clone());
    assert_eq!(first["dependency"]["revision"], 1);
    let counts_after = counts(&h);
    assert_eq!(call(&s, "work_dependency", input.clone()), first);
    let mut changed = input;
    changed["predecessor_ids"] = json!([]);
    reject(&s, "work_dependency", changed);
    reject(&s, "work_dependency", args(&a, &[], 0));
    assert_eq!(counts(&h), counts_after);
    let mut clear = args(&a, &[], 1);
    clear["continuous"] = json!(false);
    call(&s, "work_dependency", clear);
    drop(s);
    let s = h.open();
    assert_eq!(entry(&s, &a)["continuous"], false);
    assert_eq!(entry(&s, &a)["revision"], 2);
    assert!(get(&s)["predecessors"][&a].is_null());
}

#[test]
fn only_finished_leaves_of_a_carried_and_split_predecessor_release_the_target() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "調査", 45, DAY);
    let b = task(&s, "回答", 10, "2099-01-07");
    link(&s, &b, &[&a]);
    let child = s.carry_over(&a, "no_time", "2099-01-06", None).unwrap();
    assert_eq!(get(&s)["predecessors"][&b], json!([child.id]));
    let parts = s
        .split(
            &child.id,
            &["前半".into(), "後半".into()],
            "作業量",
            "2099-01-07",
        )
        .unwrap();
    assert_eq!(
        entry(&s, &b)["predecessor_ids"].as_array().unwrap().len(),
        2
    );
    assert_eq!(entry(&s, &b)["predecessor_titles"][&parts[0].id], "前半");
    s.transition(&parts[0].id, State::Done, None, None).unwrap();
    assert_eq!(get(&s)["predecessors"][&b], json!([parts[1].id]));
    reject(&s, "finish_task", json!({"id":b}));
    s.transition(&parts[1].id, State::Done, None, None).unwrap();
    call(&s, "start_task", json!({"id":b}));
}

#[test]
fn inherited_requirements_can_be_overridden_for_just_one_branch() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "元資料", 30, DAY);
    let b = task(&s, "分析", 30, DAY);
    let mut v = args(&b, &[&a], 0);
    v["continuous"] = json!(false);
    call(&s, "work_dependency", v);
    let parts = s
        .split(
            &b,
            &["資料不要の検討".into(), "資料を使う作業".into()],
            "分けて進める",
            "2099-01-06",
        )
        .unwrap();
    for t in &parts {
        let row = entry(&s, &t.id);
        assert_eq!(row["inherited_from"], b);
        assert_eq!(row["revision"], 0);
        assert_eq!(row["continuous"], false);
        reject(&s, "start_task", json!({"id":t.id}));
    }
    link(&s, &parts[0].id, &[]);
    call(&s, "start_task", json!({"id":parts[0].id}));
    reject(&s, "start_task", json!({"id":parts[1].id}));
    assert_eq!(get(&s)["predecessors"][&parts[1].id], json!([a]));
    let before = counts(&h);
    reject(&s, "work_dependency", args(&a, &[&b], 0));
    assert_eq!(counts(&h), before);
    s.transition(&a, State::Done, None, None).unwrap();
    call(&s, "start_task", json!({"id":parts[1].id}));
}

#[test]
fn cancelled_work_cannot_be_counted_as_finished_and_downstream_is_warned() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "調査", 30, DAY);
    let b = task(&s, "分析", 30, DAY);
    let c = task(&s, "報告", 30, DAY);
    link(&s, &b, &[&a]);
    link(&s, &c, &[&b]);
    s.transition(&a, State::Dropped, Some("不要"), None)
        .unwrap();
    let rows = get(&s);
    assert!(rows["errors"][&b].is_string());
    assert!(rows["errors"][&c].is_string());
    reject(&s, "start_task", json!({"id":b}));
    reject(&s, "work_dependency", args(&a, &[], 0));
    call(&s, "work_dependency", args(&b, &[], 1));
    assert_eq!(get(&s)["errors"], json!({}));
    call(&s, "start_task", json!({"id":b}));
}

#[test]
fn existing_cycles_are_isolated_and_a_single_edit_can_repair_the_chain() {
    let h = Home::new();
    let s = h.open();
    let a = task(&s, "案", 10, DAY);
    let b = task(&s, "レビュー", 10, DAY);
    let c = task(&s, "提出", 10, DAY);
    let downstream = task(&s, "連絡", 10, DAY);
    let other = task(&s, "別件", 10, DAY);
    link(&s, &b, &[&a]);
    link(&s, &c, &[&b]);
    link(&s, &downstream, &[&c]);
    let before = counts(&h);
    reject(&s, "work_dependency", args(&a, &[&c], 0));
    assert_eq!(counts(&h), before);
    // Simulate a pre-existing invalid record in this synthetic ledger.
    let row = json!({"id":a,"task_id":a,"predecessor_ids":[c],"continuous":true,"revision":1,"evidence":"旧データ"});
    h.sql()
        .execute(
            "INSERT INTO work_records(kind,id,revision,data) VALUES('dependency',?1,1,?2)",
            rusqlite::params![a, row.to_string()],
        )
        .unwrap();
    let view = get(&s);
    for id in [&a, &b, &c, &downstream] {
        assert!(view["errors"][id].as_str().unwrap().contains("循環"));
        reject(&s, "finish_task", json!({"id":id}));
    }
    assert!(view["errors"][&other].is_null());
    call(&s, "start_task", json!({"id":other}));
    call(&s, "work_dependency", args(&a, &[], 1));
    assert_eq!(get(&s)["errors"], json!({}));
    call(&s, "start_task", json!({"id":a}));
}
