//! A report is a read-only projection. Copy text and evidence are separate
//! fields: internal notes, links and original messages stay in the ledger.
use super::*;
use crate::{commitment, model::State, util};
use chrono::{Datelike, Days, Local, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn specs() -> Vec<Value> {
    vec![spec(
        "work_report",
        "朝会・日報・週報・案件別進捗・引き継ぎの下書きと根拠。送信や台帳変更は行わない",
        json!({"kind":{"type":"string","enum":["standup","daily","weekly","project","handoff"]},
        "date":{"type":"string"},"project_id":{"type":"string","description":"案件の完全ID。案件別進捗では必須"}}),
        &["kind"],
        false,
    )]
}

fn local(s: &str) -> Option<NaiveDate> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Local).date_naive())
}
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
struct Period {
    from: Option<NaiveDate>,
    to: NaiveDate,
    label: &'static str,
}
impl Period {
    fn range(store: &Store, kind: &str, base: NaiveDate) -> Result<Self> {
        let sub = |n| {
            base.checked_sub_days(Days::new(n))
                .context("報告日を確認してください")
        };
        let (label, from, to) = match kind {
            "daily" => ("日報", Some(base), base),
            "weekly" => {
                let start = sub(u64::from(base.weekday().num_days_from_monday()))?;
                (
                    "週報",
                    Some(start),
                    start
                        .checked_add_days(Days::new(6))
                        .context("週末の日付を確認してください")?,
                )
            }
            "standup" => {
                let mut first = None;
                // Include weekend completions and respect explicit local days off.
                for n in 1..=366 {
                    let d = sub(n)?;
                    let c = calendar::view(store, &d.to_string())?;
                    if c["off"] != true
                        && (c["manual_hours"] == true || c["scheduled_workday"] == true)
                    {
                        first = Some(d);
                        break;
                    }
                }
                (
                    "朝会",
                    Some(first.context("直近の勤務日を確認してください")?),
                    base,
                )
            }
            "project" => ("案件別進捗", None, base),
            "handoff" => ("引き継ぎ", Some(sub(6)?), base),
            _ => bail!("報告の種類を選んでください"),
        };
        Ok(Self { label, from, to })
    }
    fn contains(&self, d: NaiveDate) -> bool {
        self.from.is_none_or(|a| a <= d) && d <= self.to
    }
    fn description(&self) -> String {
        match self.from {
            Some(day) if day == self.to => day.to_string(),
            Some(day) => format!("{} 〜 {}", day, self.to),
            None => format!("{} までの累計", self.to),
        }
    }
}

#[derive(Default)]
struct Draft {
    done: Vec<Value>,
    planned: Vec<Value>,
    unconfirmed: Vec<Value>,
    consult: Vec<Value>,
}
fn row(
    kind: &str,
    id: &str,
    label: &str,
    source: &str,
    evidence: &str,
    at: Option<&str>,
    line: &str,
) -> Value {
    json!({"kind":kind,"id":id,"label":label,"line":one_line(line),
    "source":source,"evidence":if evidence.trim().is_empty(){"根拠の記載なし"}else{evidence},"at":at})
}
fn ids<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

// A shared request can have one required answer per customer. Route each
// item through the original task and its descendants; a project must not
// inherit another project's request, free text or decision evidence.
fn in_project(
    store: &Store,
    c: &Value,
    tasks: &BTreeSet<&str>,
    linked: bool,
) -> Result<Option<String>> {
    let touches = |roots: &Value| -> Result<bool> {
        Ok(commitment::descendants(store.connection(), roots)?
            .iter()
            .any(|id| tasks.contains(id.as_str())))
    };
    let mut scoped = vec![];
    let mut matched = linked;
    let mut any_items = false;
    for r in c["requirements"].as_array().into_iter().flatten() {
        any_items = true;
        if touches(&r["task_ids"])?
            || (linked && r["task_ids"].as_array().is_some_and(Vec::is_empty))
        {
            matched = true;
            if r["received_at"].is_null() {
                scoped.push(text(r, "name")?);
            }
        }
    }
    if any_items {
        if c["status"] == "waiting" && scoped.is_empty() {
            return Ok(None);
        }
        if !matched {
            return Ok(None);
        }
        return Ok(Some(if scoped.is_empty() {
            "案件の回答".into()
        } else {
            scoped.join("・")
        }));
    }
    if !matched && !touches(&c["blocked_task_roots"])? && !touches(&c["related_task_roots"])? {
        return Ok(None);
    }
    let other = ids(c, "related_task_roots")
        .chain(ids(c, "blocked_task_roots"))
        .any(|id| !tasks.contains(id));
    Ok(Some(if other {
        "関連する依頼".into()
    } else {
        text(c, "request")?.into()
    }))
}

fn proof(store: &Store, c: &Value) -> Result<String> {
    let mut stmt = store.connection().prepare(
        "SELECT d.before_data,d.after_data,d.evidence,d.decided_at,u.source
         FROM commitment_decisions d LEFT JOIN commitment_updates u ON d.update_id=u.id
         WHERE d.commitment_id=?1 ORDER BY d.rowid DESC",
    )?;
    let mut cursor = stmt.query([text(c, "id")?])?;
    let mut why = Vec::new();
    let mut needs_check = true;
    while let Some(r) = cursor.next()? {
        let before: Value = serde_json::from_str(
            &r.get::<_, Option<String>>(0)?
                .unwrap_or_else(|| "null".into()),
        )?;
        let after: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        let checkpoint = needs_check && before["next_check"] != after["next_check"];
        if why.is_empty() || checkpoint {
            let evidence: String = r.get(2)?;
            let when = util::local_datetime(&r.get::<_, String>(3)?);
            let source = r
                .get::<_, Option<String>>(4)?
                .unwrap_or_else(|| "台帳".into());
            let label = if checkpoint {
                "確認日時の根拠"
            } else {
                "直近の判断"
            };
            why.push(format!("{label}（{when}、{source}） {evidence}"));
        }
        needs_check &= !checkpoint;
        if !needs_check {
            break;
        }
    }
    if why.is_empty() {
        return Ok("判断の根拠は不明".into());
    }
    Ok(why.join(" / "))
}

pub(super) fn draft(store: &Store, args: &Value) -> Result<Value> {
    let kind = text(args, "kind")?;
    let date = util::resolve_date(optional(args, "date")?)?;
    let base = util::parse_date(&date)?;
    let range = Period::range(store, kind, base)?;
    let project = optional(args, "project_id")?;
    ensure!(
        kind != "project" || project.is_some(),
        "案件別進捗には案件の完全IDが必要です"
    );
    let mut title = range.label.to_owned();
    if let Some(id) = project {
        let p = find(store, "project", id)?.context("案件の完全IDを確認してください")?;
        title.push_str(&format!(
            "　{}（{}）",
            one_line(text(&p, "name")?),
            util::short(id)
        ));
    }
    let deliveries: Vec<_> = delivery::expanded(store)?
        .into_iter()
        .filter(|d| project.is_none_or(|id| d["project_id"] == id))
        .collect();
    let task_ids: BTreeSet<_> = deliveries
        .iter()
        .flat_map(|d| ids(d, "lineage_ids"))
        .collect();
    let mut commitments: BTreeSet<_> = deliveries
        .iter()
        .flat_map(|d| ids(d, "commitment_ids"))
        .map(String::from)
        .collect();
    let tasks: Vec<_> = store
        .report_tasks()?
        .into_iter()
        .filter(|t| project.is_none() || task_ids.contains(t.id.as_str()))
        .collect();
    let live: BTreeSet<_> = tasks
        .iter()
        .filter(|t| !t.state.is_terminal())
        .map(|t| t.id.as_str())
        .collect();
    let all_open = matches!(kind, "project" | "handoff");
    let mut out = Draft::default();
    let status = commitment::plan_state(store)?;
    let blockers = commitment::blockers(store)?;
    let jobs = jobs::active(store)?;
    let graph = dependency::load(store)?;
    let today = util::today();
    // A past report still shows today's unresolved work. Do not simulate an
    // earlier state by treating days that have passed as zero-hour shifts.
    let anchor = if date < today { &today } else { &date };
    let horizon = forecast::preview(store, &json!({"date":anchor}))?;
    let risks: BTreeMap<_, _> = horizon["risks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["task_id"].as_str()?, r)))
        .collect();
    let through = range.to.to_string();
    let mut submission_by = BTreeMap::new();
    for d in deliveries.iter().filter(|d| d["status"] == "open") {
        let limit = local(text(d, "deadline")?).context("提出期限の形式を確認してください")?;
        for id in ids(d, "lineage_ids") {
            submission_by
                .entry(id)
                .and_modify(|a: &mut NaiveDate| *a = (*a).min(limit))
                .or_insert(limit);
        }
    }
    let is_relevant = |t: &Task| {
        all_open
            || submission_by
                .get(t.id.as_str())
                .is_some_and(|d| *d <= range.to)
            || t.state == State::InProgress
            || t.plan_date.as_ref().is_some_and(|d| d <= &through)
            || t.due.as_ref().is_some_and(|d| d <= &through)
    };
    for task in &tasks {
        let name = &task.title;
        let entry = |line: &str, why: &str, at: Option<&str>| {
            row("task", &task.id, name, &task.source, why, at, line)
        };
        if task.state.is_terminal() {
            let when = task.closed_at.as_deref();
            let Some(day) = when.and_then(local) else {
                if is_relevant(task) {
                    out.unconfirmed.push(entry(
                        &format!("{name} の{}日時を確認", task.state.label_ja()),
                        "記録日時が不明なため実績に未集計",
                        None,
                    ));
                }
                continue;
            };
            if !range.contains(day) {
                continue;
            }
            if task.state == State::Done {
                out.done.push(entry(
                    &format!("{day}　{name}（完了）"),
                    task.evidence.as_deref().unwrap_or("台帳で完了を記録"),
                    when,
                ));
            } else {
                out.consult.push(entry(
                    &format!("{day}　{name}（未完了、次の対応を相談）"),
                    task.state_reason.as_deref().unwrap_or("台帳で未完了を記録"),
                    when,
                ));
            }
            continue;
        }
        if !is_relevant(task) {
            continue;
        }
        let scheduled = task.plan_date.as_deref().unwrap_or("日程未定");
        let due = task
            .due
            .as_deref()
            .map(|d| format!("、期限 {d}"))
            .unwrap_or_default();
        let paused = resume::paused(store, &task.id)?;
        let waiting = blockers.get(&task.id);
        let marker = if let Some(job) = jobs.get(&task.id) {
            match job.state.as_str() {
                "draft" => "AI依頼案を確認",
                "received" | "review" => "成果物を本人が確認中",
                "failed" | "returned" => "AI依頼を再確認",
                _ => "AI依頼の成果物待ち",
            }
        } else if paused {
            "中断中"
        } else if waiting.is_some() {
            "返答待ち"
        } else if graph.errors.contains_key(&task.id)
            || graph
                .predecessors
                .get(&task.id)
                .is_some_and(|p| !p.is_empty())
        {
            "先行作業を確認"
        } else {
            task.state.label_ja()
        };
        let estimate = task
            .estimate_min
            .map_or("見積なし".to_string(), |m| format!("{m}分"));
        let plan = format!("予定日 {scheduled}、{estimate}{due}");
        if task.state == State::Backlog {
            out.unconfirmed
                .push(entry(&format!("{name} の作業日を決める{due}"), &plan, None));
        } else {
            let age = if scheduled < today.as_str() {
                "以前の未完了　"
            } else {
                ""
            };
            out.planned.push(entry(
                &format!("{age}{scheduled}　{name}（{marker}{due}）"),
                &plan,
                None,
            ));
        }
        if let Some(r) = risks.get(task.id.as_str()) {
            let reason = if project.is_some() && graph.errors.contains_key(&task.id) {
                "先行作業が未解決です。前提を確認してください"
            } else {
                text(r, "reason")?
            };
            let detail = format!("{plan}。{}の見通し　{reason}", text(r, "date")?);
            if let Some(m) = r["shortage_min"].as_i64() {
                out.consult.push(entry(
                    &format!("{name} は{m}分不足。作業範囲か期限を相談"),
                    &detail,
                    None,
                ));
            } else {
                out.unconfirmed
                    .push(entry(&format!("{name}　{reason}"), &detail, None));
            }
        }
        if let Some(limit) = submission_by.get(task.id.as_str()) {
            if task
                .plan_date
                .as_deref()
                .and_then(|d| util::parse_date(d).ok())
                .is_none_or(|p| p > *limit)
            {
                out.consult.push(entry(
                    &format!("{name} の予定が提出期限（{limit}）に合いません。作業日を相談"),
                    &plan,
                    None,
                ));
            }
        }
        if task.due.as_ref().is_some_and(|d| d < &today) {
            out.consult.push(entry(
                &format!("{name} の期限を超過。対応時期を相談"),
                &plan,
                None,
            ));
        }
    }
    for d in &deliveries {
        let id = text(d, "id")?;
        let label = format!("{}向けの{}", text(d, "recipient")?, text(d, "artifact")?);
        let item = |line: &str, ev: &str, at: Option<&str>| {
            row(
                "delivery",
                id,
                &label,
                d["source"].as_str().unwrap_or("台帳"),
                ev,
                at,
                line,
            )
        };
        let evidence = d["evidence"].as_str().unwrap_or("");
        if d["status"] == "submitted" {
            let at = d["submitted_at"].as_str();
            match at.and_then(local) {
                Some(day) if range.contains(day) => out.done.push(item(
                    &format!("{day}　{label}を提出"),
                    d["submission_evidence"].as_str().unwrap_or(""),
                    at,
                )),
                None => {
                    out.unconfirmed
                        .push(item(&format!("{label} の提出日時を確認"), evidence, None))
                }
                _ => {}
            }
            continue;
        }
        let limit = text(d, "deadline")?;
        let date_due = local(limit).context("提出期限の形式を確認してください")?;
        let has_work = ids(d, "lineage_ids").any(|t| live.contains(t));
        let when = util::local_datetime(limit);
        if !has_work {
            out.unconfirmed.push(item(
                &format!("{label} の提出を確認（期限 {when}）"),
                evidence,
                Some(limit),
            ));
        } else if all_open || date_due <= range.to {
            out.planned.push(item(
                &format!("{when} までに{label}を提出予定"),
                evidence,
                Some(limit),
            ));
        }
        if DateTime::parse_from_rfc3339(limit)?.to_utc() < crate::demo::planning_instant()? {
            out.consult.push(item(
                &format!("{label} は期限を過ぎ、提出記録なし。状況を確認して連絡"),
                evidence,
                Some(limit),
            ));
        }
    }
    for c in status["commitments"].as_array().into_iter().flatten() {
        let id = text(c, "id")?;
        if c["status"] != "waiting" && c["status"] != "replied" {
            continue;
        }
        let who = text(c, "counterparty")?;
        let missing = commitment::missing_names(c);
        let what = if project.is_some() {
            let Some(what) = in_project(store, c, &task_ids, commitments.contains(id))? else {
                continue;
            };
            commitments.insert(id.to_owned());
            what
        } else if missing.is_empty() {
            text(c, "request")?.to_owned()
        } else {
            missing.join("・")
        };
        let next = c["next_check"].as_str();
        let check = next.map_or_else(
            || "確認日時未定".to_owned(),
            |n| format!("次の確認 {}", util::local_datetime(n)),
        );
        let action = if c["status"] == "replied" {
            "受領内容の確認待ち"
        } else {
            "未回答"
        };
        let label = format!("{who}　{what}");
        let evidence = if project.is_some() {
            "案件に関連付けた仕事・必要項目と確認日時を台帳から抽出".to_string()
        } else {
            proof(store, c)?
        };
        out.unconfirmed.push(row(
            "commitment",
            id,
            &label,
            c["source"].as_str().unwrap_or("台帳"),
            &evidence,
            next,
            &format!("{label}は{action}（{check}）"),
        ));
    }
    for u in status["pending_updates"].as_array().into_iter().flatten() {
        if project.is_some()
            && !u["commitment_id"]
                .as_str()
                .is_some_and(|id| commitments.contains(id))
        {
            continue;
        }
        out.unconfirmed.push(row(
            "update",
            text(u, "id")?,
            "未確認の変更案",
            u["source"].as_str().unwrap_or("台帳"),
            if project.is_none() {
                u["evidence"].as_str().unwrap_or("")
            } else {
                "案件に結び付いた依頼の未確認の変更案"
            },
            u["occurred_at"].as_str(),
            "相手待ちの変更案を確認。台帳には未反映",
        ));
    }
    if project.is_none() {
        let mut seen = BTreeSet::new();
        for s in status["sync"].as_array().into_iter().flatten().rev() {
            let provider = text(s, "source")?;
            if !seen.insert(provider) || s["status"] == "success" {
                continue;
            }
            let state = match s["status"].as_str() {
                Some("partial") => "一部取得",
                Some("failed") => "取得失敗",
                _ => "取得不可",
            };
            out.unconfirmed.push(row(
                "sync",
                text(s, "id")?,
                "取込状況",
                provider,
                s["evidence"].as_str().unwrap_or(""),
                s["at"].as_str(),
                &format!("{provider} は{state}。新しい返答の有無を確認"),
            ));
        }
    }
    if kind == "handoff" {
        for r in records(store, "resume")? {
            let id = text(&r, "task_id")?;
            if !live.contains(id) || r["status"] != "paused" {
                continue;
            }
            let name = text(&r, "task_title")?;
            out.planned.push(row(
                "resume",
                id,
                name,
                "再開メモ",
                "中断時に本人が記録した次の一手",
                r["paused_at"].as_str(),
                &format!("{name} の再開時　{}", text(&r, "next_step")?),
            ));
        }
    }
    let mut body = format!(
        "{title}\n実績の対象　{}\n予定・未確認・相談は作成時の台帳に基づきます。",
        range.description()
    );
    let mut sections = vec![];
    for (key, label, rows) in [
        ("done", "完了実績", out.done),
        ("planned", "予定", out.planned),
        ("unconfirmed", "未確認事項", out.unconfirmed),
        ("consult", "相談事項", out.consult),
    ] {
        body.push_str(&format!("\n\n【{label}】"));
        if rows.is_empty() {
            body.push_str("\n該当する記録なし");
        }
        for r in &rows {
            body.push_str("\n・");
            body.push_str(text(r, "line")?);
        }
        sections.push(json!({"key":key,"label":label,"rows":rows}));
    }
    Ok(
        json!({"kind":kind,"date":date,"project_id":project,"title":title,"period":range.description(),
        "from":range.from.map(|x|x.to_string()),"to":through,"draft":body,"sections":sections,"sent":false}),
    )
}
