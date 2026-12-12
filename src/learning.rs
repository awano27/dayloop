//! Rule inspection, corrections and measurement. Never infer correctness from
//! absence of feedback. Replays and fresh AI decisions have separate counters.
use crate::{graph, store::Store, util};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS approved_rules(
 node_id TEXT PRIMARY KEY, edge_id TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS rule_activity(
 id TEXT PRIMARY KEY, edge_id TEXT NOT NULL, entity_id TEXT, origin TEXT NOT NULL,
 choice TEXT NOT NULL, reason TEXT, confidence REAL, occurred_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS rule_activity_time ON rule_activity(occurred_at);
CREATE INDEX IF NOT EXISTS rule_activity_edge ON rule_activity(edge_id);
CREATE TABLE IF NOT EXISTS rule_reviews(
 activity_id TEXT PRIMARY KEY REFERENCES rule_activity(id),
 correct INTEGER NOT NULL CHECK(correct IN (0,1)), reviewed_at TEXT NOT NULL);
"#;

pub(crate) fn log(
    store: &Store,
    edge: &str,
    entity: Option<&str>,
    origin: &str,
    confidence: Option<f64>,
) -> Result<()> {
    let changed=store.connection().execute(
        "INSERT INTO rule_activity(id,edge_id,entity_id,origin,choice,reason,confidence,occurred_at)
         SELECT ?1,id,?2,?3,to_choice,reason_code,?4,?5 FROM graph_edges WHERE id=?6 AND active=1",
        params![ulid::Ulid::new().to_string(),entity,origin,confidence,util::now(),edge])?;
    ensure!(changed == 1, "判断が変更されました。再表示してください");
    Ok(())
}

fn options(kind: &str, key: &str, choice: &str) -> Vec<String> {
    if kind == "order" {
        return key.lines().map(String::from).collect();
    }
    if kind == "step" {
        return vec![];
    }
    let candidates = matches!(choice, "today" | "backlog" | "shelve" | "reject")
        || (kind == "situation" && key.starts_with("mail|"));
    let codes = if candidates {
        ["ask", "today", "backlog", "shelve", "reject"]
    } else {
        ["ask", "start", "not_done", "carry", "drop"]
    };
    codes.iter().map(|s| s.to_string()).collect()
}

/// A rule edit changes future decisions only. Preserve the previous edge and
/// its support even when switching back to an earlier choice.
pub fn edit(store: &Store, args: &Value) -> Result<Value> {
    ensure!(
        args["confirmed"] == true,
        "判断の変更には本人の確認が必要です"
    );
    let id = args["edge_id"].as_str().context("edge_id が必要です")?;
    let expected = args["support"]
        .as_i64()
        .context("表示した support が必要です")?;
    let choice = args["choice"].as_str().context("判断を選んでください")?;
    let reason = args["reason"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("変更理由が必要です")?;
    store.write_atomic(|| {
        let row=store.connection().query_row(
            "SELECT n.id,n.kind,n.key,e.to_choice FROM graph_nodes n JOIN graph_edges e ON e.node_id=n.id
             WHERE e.id=?1 AND e.active=1 AND e.support=?2", params![id,expected],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))
        ).optional()?.context("判断が古くなりました。再表示してください")?;
        let (node,kind,key,old)=row;
        let base=previous_choice(store,&node,&old)?;
        ensure!(options(&kind,&key,&base).iter().any(|s|s==choice),"この種類に適用できない判断です");
        ensure!(choice!=old,"同じ判断が既に有効です");
        let edge=graph::activate(store,&node,choice,Some(reason))?;
        if matches!(kind.as_str(),"sender"|"situation") && choice!="ask" {
            store.connection().execute("INSERT OR REPLACE INTO approved_rules(node_id,edge_id) VALUES(?1,?2)",
                params![node,edge])?;
        }
        log(store,&edge,None,"edit",None)?;
        Ok(json!({"edge_id":edge,"previous":old,"choice":choice}))
    })
}

fn previous_choice(store: &Store, node: &str, choice: &str) -> Result<String> {
    if choice != "ask" {
        return Ok(choice.into());
    }
    Ok(store.connection().query_row(
        "SELECT to_choice FROM graph_edges WHERE node_id=?1 AND to_choice<>'ask' ORDER BY updated_at DESC,rowid DESC LIMIT 1",
        [node],|r|r.get(0)).optional()?.unwrap_or_default())
}

pub fn review(store: &Store, args: &Value) -> Result<Value> {
    ensure!(args["confirmed"] == true, "本人の確認が必要です");
    let id = args["activity_id"]
        .as_str()
        .context("判断履歴のIDが必要です")?;
    let correct = args["correct"].as_bool().context("正誤を選んでください")?;
    let changed = store.connection().execute(
        "INSERT OR IGNORE INTO rule_reviews(activity_id,correct,reviewed_at)
         SELECT id,?2,?3 FROM rule_activity WHERE id=?1 AND origin IN ('jev','reuse')",
        params![id, correct, util::now()],
    )?;
    ensure!(changed == 1, "自動判断が見つからないか、評価済みです");
    Ok(json!({"activity_id":id,"correct":correct}))
}

pub fn metrics(store: &Store, from: &str, to: &str) -> Result<Value> {
    let mut q = store.connection().prepare(
        "SELECT a.origin,COUNT(*),COUNT(r.correct),COALESCE(SUM(r.correct),0)
         FROM rule_activity a LEFT JOIN rule_reviews r ON r.activity_id=a.id
         WHERE substr(a.occurred_at,1,10) BETWEEN ?1 AND ?2 GROUP BY a.origin",
    )?;
    let mut result = json!({"reuse":0,"jev":0,"edit":0,"reviewed":0,"incorrect":0,"jev_reviewed":0,"jev_correct":0});
    let mut reviewed = 0;
    let mut incorrect = 0;
    let mut rows = q.query(params![from, to])?;
    while let Some(row) = rows.next()? {
        let origin: String = row.get(0)?;
        let n: i64 = row.get(1)?;
        let count: i64 = row.get(2)?;
        let good: i64 = row.get(3)?;
        result[&origin] = json!(n);
        reviewed += count;
        incorrect += count - good;
        if origin == "jev" {
            result["jev_reviewed"] = json!(count);
            result["jev_correct"] = json!(good);
        }
    }
    result["reviewed"] = json!(reviewed);
    result["incorrect"] = json!(incorrect);
    result["error_pct"] = json!((reviewed > 0).then(|| incorrect * 100 / reviewed));
    // Attribute an explicit change only to the last application of the same
    // rule before that edit. Earlier applications were not necessarily wrong.
    let corrected: i64 = store.connection().query_row(
        "WITH history AS (
          SELECT a.origin,a.choice,a.occurred_at,
           LEAD(a.origin) OVER w AS next_origin, LEAD(a.choice) OVER w AS next_choice
          FROM rule_activity a JOIN graph_edges e ON e.id=a.edge_id
          WINDOW w AS (PARTITION BY e.node_id ORDER BY a.rowid)
        )
        SELECT COUNT(*) FROM history WHERE origin IN ('reuse','jev') AND next_origin='edit'
         AND choice<>next_choice AND substr(occurred_at,1,10) BETWEEN ?1 AND ?2",
        params![from, to],
        |r| r.get(0),
    )?;
    let automatic = result["reuse"].as_i64().unwrap_or(0) + result["jev"].as_i64().unwrap_or(0);
    result["corrected"] = json!(corrected);
    result["correction_pct"] = json!((automatic > 0).then(|| corrected * 100 / automatic));
    Ok(result)
}

pub fn view(store: &Store, date: &str) -> Result<Value> {
    let (from, to) = util::week_range(date)?;
    let conn = store.connection();
    let mut q = conn.prepare(
        "SELECT n.id,n.kind,n.key,e.id,e.to_choice,e.reason_code,e.support,e.updated_at,e.active,
         EXISTS(SELECT 1 FROM approved_rules x WHERE x.node_id=n.id AND x.edge_id=e.id)
         FROM graph_edges e JOIN graph_nodes n ON n.id=e.node_id
         ORDER BY e.active DESC,e.updated_at DESC,e.rowid DESC",
    )?;
    let mut rows = q.query([])?;
    let mut rules = Vec::new();
    let mut history = Vec::new();
    while let Some(row) = rows.next()? {
        let node: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let key: String = row.get(2)?;
        let choice: String = row.get(4)?;
        let mut v = json!({"node_id":node,"kind":kind,"key":key,"edge_id":row.get::<_,String>(3)?,
            "choice":choice,"reason":row.get::<_,Option<String>>(5)?,"support":row.get::<_,i64>(6)?,
            "updated_at":row.get::<_,String>(7)?});
        if row.get::<_, bool>(8)? {
            v["automatic"] = json!(
                !matches!(choice.as_str(), "done" | "ask")
                    && (!matches!(kind.as_str(), "sender" | "situation")
                        || row.get::<_, bool>(9)?)
            );
            v["options"] = json!(options(
                &kind,
                &key,
                &previous_choice(store, &node, &choice)?
            ));
            rules.push(v);
        } else {
            history.push(v);
        }
    }
    let mut log=conn.prepare(
        "SELECT a.id,a.edge_id,n.key,a.entity_id,a.origin,a.choice,a.reason,a.confidence,a.occurred_at,r.correct,n.kind
         FROM rule_activity a JOIN graph_edges e ON e.id=a.edge_id JOIN graph_nodes n ON n.id=e.node_id
         LEFT JOIN rule_reviews r ON r.activity_id=a.id ORDER BY a.rowid DESC LIMIT 100")?;
    let activity=log.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"edge_id":r.get::<_,String>(1)?,
        "key":r.get::<_,String>(2)?,"entity_id":r.get::<_,Option<String>>(3)?,"origin":r.get::<_,String>(4)?,
        "choice":r.get::<_,String>(5)?,"reason":r.get::<_,Option<String>>(6)?,
        "confidence":r.get::<_,Option<f64>>(7)?,"at":r.get::<_,String>(8)?,"correct":r.get::<_,Option<bool>>(9)?,
        "kind":r.get::<_,String>(10)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"from":from,"to":to,"metrics":metrics(store,&from,&to)?,"rules":rules,"inactive":history,"activity":activity}),
    )
}
