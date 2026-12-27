//! A submission is independent of an upstream request and of the daily
//! execution of its tasks. Follow links down the carry/split tree, never up.
use super::*;
use crate::{commitment, util};
use std::collections::BTreeSet;

pub(super) fn specs() -> Vec<Value> {
    let string = json!({"type":"string"});
    let ids = json!({"type":"array","items":{"type":"string"},"description":"完全なIDの一覧"});
    let version = json!({"type":"integer","description":"表示時の版。新規は0"});
    vec![
        spec(
            "work_portfolio",
            "提出、案件、仕事の系譜、受信箱の関連付け候補を参照",
            json!({}),
            &[],
            false,
        ),
        spec(
            "work_suggest",
            "入力中の仕事に関連しそうな提出を根拠付きで表示。保存しない",
            json!({"title":string,"source_ref":string}),
            &["title"],
            false,
        ),
        spec(
            "work_delivery",
            "提出の約束を登録・編集。案件は任意。変更時は理由と関連IDの全リストが必要",
            json!({"id":string,"expected_revision":version,"project_id":string,"project_name":string,
                "recipient":string,"artifact":string,"deadline":{"type":"string","description":"提出期限 RFC3339"},
                "buffer_min":{"type":"integer"},"continuous":{"type":"boolean"},"source":string,
                "source_ref":string,"evidence":string,"reason":string,"task_ids":ids,"commitment_ids":ids}),
            &[
                "expected_revision",
                "recipient",
                "artifact",
                "deadline",
                "source",
                "evidence",
                "task_ids",
                "commitment_ids",
            ],
            true,
        ),
        spec(
            "work_link",
            "提出と同時に候補を採用、または新しい仕事を関連付け。candidate_id と title は片方だけ",
            json!({"id":string,"expected_revision":version,"candidate_id":string,"title":string,
                "date":string,"due":string,"requested_at":string,"estimate_min":{"type":"integer"},"backlog":{"type":"boolean"},"evidence":string}),
            &["id", "expected_revision", "evidence"],
            true,
        ),
        spec(
            "work_delivery_check",
            "提出を未確認のまま次に確認する日時と対応を記録。通知や提出済みの記録はしない",
            json!({"id":string,"expected_revision":version,"next_check":string,"action":string}),
            &["id","expected_revision","next_check","action"],
            true,
        ),
        spec(
            "work_submit",
            "本人が実際に提出した根拠を記録。外部には送らない",
            json!({"id":string,"expected_revision":version,"evidence":string}),
            &["id", "expected_revision", "evidence"],
            true,
        ),
    ]
}

pub(super) fn expanded(store: &Store) -> Result<Vec<Value>> {
    let mut rows = records(store, "delivery")?;
    for d in &mut rows {
        d["lineage_ids"] = json!(commitment::descendants(store.connection(), &d["task_ids"])?);
    }
    rows.sort_by(|a, b| a["deadline"].as_str().cmp(&b["deadline"].as_str()));
    Ok(rows)
}

pub(crate) fn protected(store: &Store) -> Result<Vec<String>> {
    let mut ids = BTreeSet::new();
    ids.extend(jobs::active(store)?.into_keys());
    let deps = dependency::load(store)?;
    ids.extend(deps.continuous.into_keys());
    ids.extend(deps.predecessors.into_values().flatten());
    for reservation in records(store, "booking")? {
        ids.insert(text(&reservation, "id")?.to_owned());
    }
    for check in records(store, "day_check")? {
        ids.insert(text(&check, "id")?.to_owned());
    }
    for pause in records(store, "resume")? {
        ids.insert(text(&pause, "task_id")?.to_owned());
    }
    for d in expanded(store)?.iter().filter(|d| d["status"] == "open") {
        ids.extend(
            d["lineage_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    Ok(ids.into_iter().collect())
}

fn suggestions(rows: &[Value], title: &str, reference: Option<&str>) -> Vec<Value> {
    let mut hints = vec![];
    let title = title.to_lowercase();
    let origin = reference.unwrap_or_default().to_lowercase();
    for d in rows.iter().filter(|d| d["status"] == "open") {
        let mut why = vec![];
        if reference.is_some() && reference == d["source_ref"].as_str() {
            why.push("元の参照が一致".to_string());
        }
        for (key, label) in [
            ("project_name", "案件"),
            ("recipient", "提出先"),
            ("artifact", "成果物"),
        ] {
            let Some(value) = d[key].as_str().filter(|v| v.chars().count() >= 2) else {
                continue;
            };
            let needle = value.to_lowercase();
            if origin.contains(&needle) {
                why.push(format!("出所に{label}「{value}」"));
            } else if title.contains(&needle) {
                why.push(format!("入力に{label}「{value}」"));
            }
        }
        if !why.is_empty() {
            hints.push(json!({"delivery_id":d["id"],"reason":why.join("、"),"source_ref":reference,"confirmed":false}));
        }
    }
    hints
}
pub(crate) fn needs_review(store: &Store, c: &crate::model::Candidate) -> Result<bool> {
    Ok(!suggestions(
        &records(store, "delivery")?,
        &c.title,
        c.source_ref.as_deref(),
    )
    .is_empty())
}

pub(super) fn suggest(store: &Store, args: &Value) -> Result<Value> {
    Ok(
        json!({"suggestions":suggestions(&records(store,"delivery")?,text(args,"title")?,optional(args,"source_ref")?)}),
    )
}
pub(crate) fn portfolio(store: &Store) -> Result<Value> {
    let rows = expanded(store)?;
    let mut tasks = store.active_tasks()?;
    let mut known: BTreeSet<_> = tasks.iter().map(|t| t.id.clone()).collect();
    for d in &rows {
        for id in d["lineage_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if known.insert(id.into()) {
                tasks.push(exact_task(store, id)?);
            }
        }
    }
    let mut hints = json!({});
    for c in store.open_candidates()? {
        hints[&c.id] = json!(suggestions(&rows, &c.title, c.source_ref.as_deref()));
    }
    Ok(
        json!({"deliveries":rows,"projects":records(store,"project")?,"tasks":tasks,"suggestions":hints,
          "requested_at":entry::requests(store)?,"replies":impact::replies(store)?}),
    )
}
fn open(store: &Store, v: &Value) -> Result<Value> {
    let d = current(store, "delivery", v)?;
    ensure!(d["status"] == "open", "すでに提出済みです");
    Ok(d)
}
fn checked_ids(v: &Value, key: &str) -> Result<Vec<String>> {
    let mut out = vec![];
    for value in v[key].as_array().context("参照先の一覧が必要です")? {
        let id = value.as_str().context("完全なIDが必要です")?.to_string();
        ensure!(!out.contains(&id), "同じ参照が重複しています");
        out.push(id);
    }
    Ok(out)
}
pub(super) fn edit(store: &Store, v: &Value) -> Result<Value> {
    let evidence = text(v, "evidence")?;
    let (mut d, action, reason) = if optional(v, "id")?.is_some() {
        (open(store, v)?, "edit", Some(text(v, "reason")?))
    } else {
        ensure!(v["expected_revision"] == 0, "新規は版0を指定してください");
        (
            json!({"id":uid(),"status":"open","created_at":now()}),
            "create",
            None,
        )
    };
    for k in ["recipient", "artifact", "source", "evidence"] {
        d[k] = json!(text(v, k)?);
    }
    d["source_ref"] = json!(optional(v, "source_ref")?);
    d["deadline"] = json!(time(text(v, "deadline")?)?);
    d["continuous"] = json!(v["continuous"].as_bool().unwrap_or(true));
    d["buffer_min"] = json!(if v["buffer_min"].is_null() {
        0
    } else {
        integer(v, "buffer_min", 0, 1440)?
    });
    let project = match (optional(v, "project_id")?, optional(v, "project_name")?) {
        (Some(id), None) => find(store, "project", id)?.context("案件が見つかりません")?,
        (None, Some(name)) => save(
            store,
            "project",
            "create",
            json!({"id":uid(),"name":name}),
            None,
            Some(evidence),
        )?,
        (Some(_), Some(_)) => bail!("既存の案件を選ぶか、新規の案件名だけを入力してください"),
        (None, None) => Value::Null,
    };
    d["project_id"] = project["id"].clone();
    d["project_name"] = project["name"].clone();
    let tasks = checked_ids(v, "task_ids")?;
    for id in &tasks {
        exact_task(store, id)?;
    }
    let requests = checked_ids(v, "commitment_ids")?;
    let all = commitment::all(store.connection())?;
    for id in &requests {
        ensure!(
            all.iter().any(|c| c["id"] == *id),
            "相手への依頼は完全なIDで指定してください"
        );
    }
    if let Some(links) = d["link_evidence"].as_object_mut() {
        links.retain(|id, _| tasks.contains(id));
    }
    d["task_ids"] = json!(tasks);
    d["commitment_ids"] = json!(requests);
    Ok(json!({"delivery":save(store,"delivery",action,d,reason,Some(evidence))?}))
}

pub(super) fn attach(store: &Store, mut d: Value, t: &Task, evidence: &str) -> Result<Value> {
    let roots = d["task_ids"]
        .as_array_mut()
        .context("仕事の一覧が見つかりません")?;
    roots.push(json!(t.id));
    d["link_evidence"][&t.id] =
        json!({"evidence":evidence,"source":t.source,"source_ref":t.source_ref});
    save(store, "delivery", "link", d, None, Some(evidence))
}

pub(super) fn link(store: &Store, v: &Value) -> Result<Value> {
    let d = open(store, v)?;
    let evidence = text(v, "evidence")?;
    let date = util::resolve_date(optional(v, "date")?)?;
    let plan = (v["backlog"] != true).then_some(date.as_str());
    let due = optional(v, "due")?;
    if let Some(due) = due {
        util::parse_date(due)?;
    }
    let t = match (optional(v, "candidate_id")?, optional(v, "title")?) {
        (Some(id), None) => {
            ensure!(
                store.get_candidate(id)?.id == id,
                "候補は完全なIDで指定してください"
            );
            ensure!(
                due.is_none() && v["estimate_min"].is_null() && v["requested_at"].is_null(),
                "候補の見積は採用後に指定してください"
            );
            store.accept_candidate_silent(id, plan)?
        }
        (None, Some(title)) => {
            let t = store.add_task(title, due, v["estimate_min"].as_i64(), "manual", None, plan)?;
            entry::remember(store, &t.id, optional(v, "requested_at")?)?;
            t
        }
        _ => bail!("候補IDか新しい仕事の名前をひとつ指定してください"),
    };
    let after = attach(store, d, &t, evidence)?;
    Ok(json!({"delivery":after,"task":t}))
}

/// Unlike unanswered work, these checks must not block a journal. Include
/// overdue items even if their original day has already been closed.
pub(crate) fn submission_checks(store: &Store, date: &str) -> Result<Vec<Value>> {
    let day = util::parse_date(date)?;
    let mut checks = vec![];
    for d in expanded(store)?.into_iter().filter(|d| d["status"]=="open") {
        let deadline = DateTime::parse_from_rfc3339(text(&d,"deadline")?)?;
        let revisit = d["follow_up"]["next_check"].as_str()
            .map(DateTime::parse_from_rfc3339).transpose()?;
        if deadline.with_timezone(&chrono::Local).date_naive()>day
            && revisit.is_none_or(|at| at.with_timezone(&chrono::Local).date_naive()>day) {
            continue;
        }
        let mut remaining=vec![];
        for id in d["lineage_ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let t=exact_task(store,id)?;
            if !t.state.is_terminal() { remaining.push(t.title); }
        }
        checks.push(json!({"id":d["id"],"revision":d["revision"],"recipient":d["recipient"],
            "artifact":d["artifact"],"deadline":d["deadline"],"project_name":d["project_name"],
            "follow_up":d["follow_up"],"remaining":remaining}));
    }
    Ok(checks)
}

/// A recorded submission relied on this task being finished.
pub(crate) fn ensure_unsubmitted(store: &Store, id: &str) -> Result<()> {
    for d in expanded(store)?.into_iter().filter(|d| d["status"]=="submitted") {
        ensure!(
            !d["lineage_ids"].as_array().into_iter().flatten().any(|x| x==id),
            "{} / {} は提出済みです。この仕事の完了は取り消せません",
            text(&d,"recipient")?, text(&d,"artifact")?
        );
    }
    Ok(())
}

pub(super) fn follow_up(store: &Store, v: &Value) -> Result<Value> {
    let mut d = open(store, v)?;
    let at = time(text(v,"next_check")?)?;
    ensure!(DateTime::parse_from_rfc3339(&at)? > crate::demo::planning_instant()?,
        "次に確認する日時は今より後にしてください");
    let action = text(v,"action")?;
    d["follow_up"] = json!({"next_check":at,"action":action});
    Ok(json!({"delivery":save(store,"delivery","follow_up",d,Some(action),None)?}))
}

pub(super) fn submit(store: &Store, v: &Value) -> Result<Value> {
    let mut d = open(store, v)?;
    let evidence = text(v, "evidence")?;
    for id in commitment::descendants(store.connection(), &d["task_ids"])? {
        let t = exact_task(store, &id)?;
        ensure!(
            t.state.is_terminal(),
            "「{}」が残っています。先に仕事を確認してください",
            t.title
        );
    }
    d["status"] = json!("submitted");
    if let Some(fields)=d.as_object_mut() { fields.remove("follow_up"); }
    d["submitted_at"] = json!(now());
    d["submission_evidence"] = json!(evidence);
    Ok(json!({"delivery":save(store,"delivery","submit",d,None,Some(evidence))?}))
}
