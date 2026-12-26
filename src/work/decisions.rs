//! Decisions are reconstructed only from local, recorded changes. A correction
//! annotates one historical event. It cannot rewrite the decision or live due date.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

pub(super) fn specs() -> Vec<Value> {
    let s = json!({"type":"string"});
    vec![
        spec(
            "work_decisions",
            "台帳の判断履歴を検索。提出・返答・確認・仕事の期限と作業日の変更を区別",
            json!({"query":s,"id":s,"kind":{"type":"string","enum":["delivery","commitment","task","advance"]},
                "project_id":s,"deadlines_only":{"type":"boolean"}}),
            &[],
            false,
        ),
        spec(
            "work_correct",
            "1件の判断の説明・根拠を追記訂正。元の記録と期限を保持",
            json!({"event_id":s,"expected_revision":{"type":"integer"},"reason":s,"evidence":s,"note":s}),
            &[
                "event_id",
                "expected_revision",
                "reason",
                "evidence",
                "note",
            ],
            true,
        ),
    ]
}

const UNKNOWN: &str = "不明";
fn known(value: Option<&str>) -> &str {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(UNKNOWN)
}
fn when(value: &str) -> String {
    time(value).unwrap_or_else(|_| UNKNOWN.into())
}
fn stamp(v: &Value) -> Value {
    v.as_str().map(|s| json!(when(s))).unwrap_or_default()
}
fn changed(a: &Value, b: &Value) -> bool {
    !a.is_null() && !b.is_null() && a != UNKNOWN && b != UNKNOWN && a != b
}
fn proof(reason: Option<&str>, evidence: Option<&str>) -> Value {
    json!({"reason":known(reason),"evidence":known(evidence)})
}

struct Entry {
    kind: &'static str,
    id: String,
    title: String,
    project_id: Option<String>,
    project_name: Option<String>,
    party: Option<String>,
    current: Value,
    chain: Option<Rc<BTreeSet<String>>>,
    event: Value,
}

fn deliveries(store: &Store, entries: &mut Vec<Entry>) -> Result<()> {
    let current: BTreeMap<_, _> = records(store, "delivery")?
        .into_iter()
        .filter_map(|d| Some((d["id"].as_str()?.to_owned(), d)))
        .collect();
    let mut stmt = store.connection().prepare(
        "SELECT kind,id,revision,action,before_data,after_data,reason,evidence,decided_at
        FROM work_changes WHERE kind IN ('delivery','advance') ORDER BY seq",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let id: String = row.get(1)?;
        let revision: i64 = row.get(2)?;
        let action: String = row.get(3)?;
        let before: Value = serde_json::from_str(
            &row.get::<_, Option<String>>(4)?
                .unwrap_or_else(|| "null".into()),
        )?;
        let after: Value = serde_json::from_str(&row.get::<_, String>(5)?)?;
        let original = proof(
            row.get::<_, Option<String>>(6)?.as_deref(),
            row.get::<_, Option<String>>(7)?.as_deref(),
        );
        let at = when(&row.get::<_, String>(8)?);
        let event_id = format!("{kind}:{id}:{revision}");
        if kind == "advance" {
            let owner = text(&after, "original_id")?;
            let t = exact_task(store, owner)?;
            let label = if after["kind"] == "part" {
                "一部を前倒し"
            } else {
                "作業日を前倒し"
            };
            entries.push(Entry{kind:"advance",id:owner.to_owned(),title:t.title,project_id:None,project_name:None,
                party:None,current:json!(t.plan_date),chain:None,
                event:json!({"event_id":event_id,"at":at,"action":label,"field":"作業日","before":after["from"],"after":after["to"],
                    "changed":true,"source":"見通し","source_ref":after["task_id"],"original":original})});
            continue;
        }
        let was = stamp(&before["deadline"]);
        let next = stamp(&after["deadline"]);
        let change = changed(&was, &next);
        let label = match action.as_str() {
            "create" => "提出を登録",
            "submit" => "提出を確認",
            "follow_up" => "次の提出確認を記録",
            "link" => "仕事を関連付け",
            _ if change => "提出期限を変更",
            _ => "提出条件を更新",
        };
        let party = text(&after, "recipient")?;
        let title = format!("{party} / {}", text(&after, "artifact")?);
        // A transfer to another project does not give the new project the
        // previous project's evidence, nor expose later changes to the old one.
        let live = current
            .get(&id)
            .filter(|d| {
                ["project_id", "recipient", "artifact"]
                    .iter()
                    .all(|k| d[*k] == after[*k])
            })
            .map(|d| stamp(&d["deadline"]))
            .unwrap_or_default();
        entries.push(Entry{kind:"delivery",id,title,party:Some(party.into()),chain:None,
            project_id:after["project_id"].as_str().map(String::from),
            project_name:after["project_name"].as_str().map(String::from),current:live,
            event:json!({"event_id":event_id,"at":at,"action":label,"field":"提出期限","before":was,"after":next,
                "changed":change,"source":after["source"],"source_ref":after["source_ref"],"original":original})});
    }
    Ok(())
}

fn commitments(store: &Store, entries: &mut Vec<Entry>) -> Result<()> {
    let mut stmt=store.connection().prepare(
        "SELECT d.id,d.commitment_id,d.action,d.before_data,d.after_data,d.evidence,d.decided_at,u.payload,c.data
         FROM commitment_decisions d JOIN commitments c ON c.id=d.commitment_id
         LEFT JOIN commitment_updates u ON u.id=d.update_id ORDER BY d.rowid")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let decision: String = row.get(0)?;
        let id: String = row.get(1)?;
        let action: String = row.get(2)?;
        let before: Value = serde_json::from_str(
            &row.get::<_, Option<String>>(3)?
                .unwrap_or_else(|| "null".into()),
        )?;
        let after: Value = serde_json::from_str(&row.get::<_, String>(4)?)?;
        let original = proof(None, row.get::<_, Option<String>>(5)?.as_deref());
        let at = when(&row.get::<_, String>(6)?);
        let update: Value = serde_json::from_str(
            &row.get::<_, Option<String>>(7)?
                .unwrap_or_else(|| "null".into()),
        )?;
        let live: Value = serde_json::from_str(&row.get::<_, String>(8)?)?;
        let who = known(after["counterparty"].as_str());
        let title = format!("{who} / {}", known(after["request"].as_str()));
        let what = match action.as_str() {
            "reply" => "返答を受領",
            "defer" => "確認を延期",
            "settle" => "決着を確認",
            "reject" => "変更案を却下",
            "cancel" | "cancellation" => "依頼を取消",
            "requirements" => "必要項目を変更",
            "register" | "new_request" => "依頼を登録",
            "acknowledge" => "依頼を確認",
            "deadline_change" => "期限を変更",
            _ => "依頼を更新",
        };
        let reply_changed = before["reply_due"] != after["reply_due"];
        let check_changed = before["next_check"] != after["next_check"];
        for (key, field) in [("reply_due", "返答期限"), ("next_check", "次の確認")] {
            if key == "next_check" && (!check_changed || before.is_null() && reply_changed) {
                continue;
            }
            if key == "reply_due" && !reply_changed && check_changed {
                continue;
            }
            let was = stamp(&before[key]);
            let next = stamp(&after[key]);
            let changed = changed(&was, &next);
            let label = if changed {
                format!("{field}を変更")
            } else {
                what.into()
            };
            let source = if update.is_null() { &after } else { &update };
            entries.push(Entry{kind:"commitment",id:id.clone(),title:title.clone(),project_id:None,project_name:None,
                party:Some(who.into()),current:stamp(&live[key]),chain:None,
                event:json!({"event_id":format!("commitment:{decision}:{key}"),"at":at,"action":label,
                    "field":field,"before":was,"after":next,"changed":changed,"source":source["source"],
                    "source_ref":source["source_ref"],"original":original})});
        }
    }
    Ok(())
}

fn task_dates(store: &Store, entries: &mut Vec<Entry>) -> Result<()> {
    // Follow one-to-one carries, including steps with no due date change.
    // A split ends the series. Corrections keep the original child event key.
    let mut stmt = store.connection().prepare(
        "WITH sole AS (SELECT carried_from AS parent, min(id) AS child FROM tasks
           WHERE carried_from IS NOT NULL GROUP BY carried_from HAVING count(*)=1)
         SELECT p.id,p.title,p.due,t.id,t.due,p.state_reason,p.closed_at,p.source
         FROM sole s JOIN tasks p ON s.parent=p.id JOIN tasks t ON t.id=s.child
         WHERE p.state IN ('carried','waiting')",
    )?;
    let mut rows = stmt.query([])?;
    let mut links = BTreeMap::new();
    let mut children = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let title: String = row.get(1)?;
        let was: Option<String> = row.get(2)?;
        let child: String = row.get(3)?;
        let next: Option<String> = row.get(4)?;
        let original = proof(row.get::<_, Option<String>>(5)?.as_deref(), None);
        let at = when(&row.get::<_, Option<String>>(6)?.unwrap_or_default());
        let source: String = row.get(7)?;
        let event = (was != next).then(|| {
            json!({"event_id":format!("task:{child}"),"at":at,"action":"持ち越し時に期限を変更",
            "field":"仕事の期限","before":was,"after":next,"changed":was.is_some()&&next.is_some(),
            "source":source,"source_ref":child,"original":original})
        });
        children.insert(child.clone());
        links.insert(id, (child, title, next, event));
    }
    let roots = links
        .keys()
        .filter(|id| !children.contains(*id))
        .cloned()
        .collect::<Vec<_>>();
    for mut id in roots {
        let mut chain = BTreeSet::new();
        let mut events = vec![];
        let mut current = None;
        while let Some((child, title, due, event)) = links.remove(&id) {
            chain.insert(id);
            id = child;
            current = due;
            if let Some(item) = event {
                events.push((title, item));
            }
        }
        let chain = Rc::new(chain);
        for (title, event) in events {
            entries.push(Entry {
                kind: "task",
                id: id.clone(),
                title,
                party: None,
                project_id: None,
                project_name: None,
                current: json!(current),
                chain: Some(chain.clone()),
                event,
            });
        }
    }
    Ok(())
}
fn annotations(store: &Store) -> Result<BTreeMap<String, Vec<Value>>> {
    let mut stmt=store.connection().prepare(
        "SELECT id,revision,decided_at,after_data FROM work_changes WHERE kind='correction' ORDER BY seq")?;
    let mut rows = stmt.query([])?;
    let mut map = BTreeMap::<String, Vec<Value>>::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let after: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        map.entry(id).or_default().push(
            json!({"revision":row.get::<_,i64>(1)?,"at":when(&row.get::<_,String>(2)?),
            "reason":after["reason"],"evidence":after["evidence"],"note":after["note"]}),
        );
    }
    Ok(map)
}
fn entries(store: &Store, kind: Option<&str>) -> Result<Vec<Entry>> {
    let mut items = vec![];
    if kind.is_none() || matches!(kind, Some("delivery" | "advance")) {
        deliveries(store, &mut items)?;
    }
    if kind.is_none() || kind == Some("commitment") {
        commitments(store, &mut items)?;
    }
    if kind.is_none() || kind == Some("task") {
        task_dates(store, &mut items)?;
    }
    items.retain(|x| kind.is_none_or(|k| x.kind == k));
    Ok(items)
}

fn normalize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .collect::<String>()
        .to_lowercase()
}
fn question(q: &str) -> Option<(&str, &str)> {
    let body = q
        .trim_start_matches("なぜ")
        .trim()
        .trim_end_matches(['?', '。', '？']);
    for (phrase, field) in [
        ("提出日", "提出期限"),
        ("提出期限", "提出期限"),
        ("納期", "提出期限"),
        ("返答期限", "返答期限"),
        ("次の確認", "次の確認"),
        ("仕事の期限", "仕事の期限"),
    ] {
        if let Some((subject, tail)) = body.rsplit_once(phrase) {
            // Unrecognised conditions (especially dates or negation) must not
            // silently turn into a different question about the same party.
            if matches!(
                tail.trim(),
                "を変更したか"
                    | "を変更したのか"
                    | "を変更したのですか"
                    | "を変えたか"
                    | "を変えたのか"
                    | "を変更した理由"
                    | "の変更理由"
                    | "変更理由"
            ) {
                return Some((subject.trim_end_matches('の').trim(), field));
            }
        }
    }
    None
}
fn matches_term(e: &Entry, term: &str) -> bool {
    let mut values = vec![
        e.title.as_str(),
        e.id.as_str(),
        e.project_name.as_deref().unwrap_or(""),
    ];
    for key in [
        "action",
        "field",
        "reason",
        "evidence",
        "source",
        "source_ref",
        "before",
        "after",
        "at",
    ] {
        values.extend(e.event[key].as_str());
    }
    for key in ["reason", "evidence"] {
        values.extend(e.event["original"][key].as_str());
    }
    for c in e.event["corrections"].as_array().into_iter().flatten() {
        for key in ["reason", "evidence", "note"] {
            values.extend(c[key].as_str());
        }
    }
    values.into_iter().any(|x| normalize(x).contains(term))
}

pub(super) fn search(store: &Store, v: &Value) -> Result<Value> {
    let kind = optional(v, "kind")?;
    ensure!(
        matches!(
            kind,
            None | Some("delivery" | "commitment" | "task" | "advance")
        ),
        "判断の種類を選び直してください"
    );
    let id = optional(v, "id")?;
    ensure!(
        id.is_none() || kind.is_some(),
        "対象IDには種類も指定してください"
    );
    let project = optional(v, "project_id")?;
    if let Some(p) = project {
        ensure!(
            find(store, "project", p)?.is_some(),
            "案件の完全IDを確認してください"
        );
        ensure!(
            kind.is_none_or(|k| k == "delivery"),
            "案件で絞る場合は提出を指定してください"
        );
    }
    let query = normalize(v["query"].as_str().unwrap_or("").trim());
    ensure!(
        query.chars().count() <= 500,
        "検索語は500文字以内で指定してください"
    );
    let q = question(&query);
    let only = v["deadlines_only"] == true || q.is_some_and(|(_, key)| key != "次の確認");
    let mut corrections = annotations(store)?;
    let mut groups = BTreeMap::<_, Value>::new();
    let mut found = id.is_none();
    let mut objects = BTreeSet::new();
    for mut entry in entries(store, kind)? {
        if id.is_some_and(|s| {
            entry.id != s && !entry.chain.as_ref().is_some_and(|chain| chain.contains(s))
        }) {
            continue;
        }
        found = true;
        if project.is_some() && project != entry.project_id.as_deref() {
            continue;
        }
        let field = text(&entry.event, "field")?.to_owned();
        if (only || q.is_some()) && entry.event["changed"] != true {
            continue;
        }
        if only && (entry.kind == "advance" || field == "次の確認") {
            continue;
        }
        let event_id = text(&entry.event, "event_id")?.to_string();
        let notes = corrections.remove(&event_id).unwrap_or_default();
        let effective = notes.last().unwrap_or(&entry.event["original"]).clone();
        entry.event["reason"] = effective["reason"].clone();
        entry.event["evidence"] = effective["evidence"].clone();
        entry.event["revision"] = notes
            .last()
            .map(|n| n["revision"].clone())
            .unwrap_or(json!(0));
        entry.event["corrections"] = json!(notes);
        if let Some((target, key)) = q {
            if field != key
                || (!target.is_empty()
                    && ![
                        entry.party.as_deref(),
                        entry.project_name.as_deref(),
                        Some(entry.title.as_str()),
                    ]
                    .into_iter()
                    .flatten()
                    .any(|s| normalize(s) == target))
            {
                continue;
            }
        } else if !query
            .split_whitespace()
            .all(|term| matches_term(&entry, term))
        {
            continue;
        }
        let identity = (
            entry.kind,
            entry.id.clone(),
            entry.project_id.clone(),
            entry.title.clone(),
            entry.party.clone(),
        );
        objects.insert(identity.clone());
        let group=groups.entry((identity,field))
            .or_insert_with(||json!({"kind":entry.kind,"id":entry.id,"title":entry.title,
                "project_id":entry.project_id,"project_name":entry.project_name,"current":entry.current,"events":[]}));
        group["events"]
            .as_array_mut()
            .context("履歴を確認してください")?
            .push(entry.event);
    }
    ensure!(found, "完全なIDと種類を確認してください");
    let mut result = groups.into_values().collect::<Vec<_>>();
    for g in &mut result {
        if let Some(events) = g["events"].as_array_mut() {
            events.sort_by(|a, b| a["at"].as_str().cmp(&b["at"].as_str()));
        }
    }
    let ambiguous = objects.len() > 1;
    let message = if result.is_empty() {
        "不明です。該当する判断の記録がありません。"
    } else if ambiguous {
        "複数の対象があります。案件と識別子を確認してください。"
    } else {
        "判断時点の記録を古い順に表示します。"
    };
    Ok(json!({"groups":result,"message":message,"ambiguous":ambiguous,"deadlines_only":only}))
}

pub(super) fn correct(store: &Store, v: &Value) -> Result<Value> {
    let target = text(v, "event_id")?;
    let category = target
        .split(':')
        .next()
        .context("判断を選び直してください")?;
    let entry = entries(store, Some(category))?
        .into_iter()
        .find(|r| r.event["event_id"] == target)
        .context("訂正対象の判断が見つかりません")?;
    let revision = integer(v, "expected_revision", 0, i64::MAX - 1)?;
    let reason = text(v, "reason")?;
    let evidence = text(v, "evidence")?;
    let note = text(v, "note")?;
    let previous = find(store, "correction", target)?;
    let latest = previous.as_ref().unwrap_or(&entry.event["original"]);
    ensure!(
        latest["reason"] != reason || latest["evidence"] != evidence,
        "訂正する理由または根拠を変更してください"
    );
    let saved = save(
        store,
        "correction",
        "correct",
        json!({"id":target,"event_id":target,"revision":revision,
        "reason":reason,"evidence":evidence,"note":note}),
        Some(note),
        Some(evidence),
    )?;
    Ok(json!({"correction":saved}))
}
