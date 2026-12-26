//! Match a possible reply using local metadata. A match creates only a
//! proposal; applying it still requires an explicit, revision-checked decision.
use crate::{commitment, store::Store, util};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

fn folded(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}
fn person(text: &str) -> String {
    let n = folded(text);
    n.strip_suffix("さん")
        .or_else(|| n.strip_suffix('様'))
        .unwrap_or(&n)
        .to_string()
}
fn topic_matches(request: &str, subject: &str) -> bool {
    let req = folded(request);
    let stem = [
        "への回答を確認する",
        "の回答を確認する",
        "への回答",
        "の回答",
        "を確認する",
        "を依頼する",
        "を依頼",
        "の返答",
    ]
    .iter()
    .find_map(|tail| req.strip_suffix(tail))
    .unwrap_or(&req);
    let subject = folded(subject);
    let reply = [
        "re:",
        "re：",
        "返信",
        "回答",
        "確認しました",
        "完了しました",
        "対応しました",
        "お送りします",
        "承知しました",
        "返答",
        "済み",
        "添付しました",
    ]
    .iter()
    .any(|s| subject.contains(s));
    reply
        && stem.chars().count() >= 2
        && !["確認", "依頼", "対応", "回答", "返信"].contains(&stem)
        && subject.contains(stem)
}

#[allow(clippy::too_many_arguments)]
pub fn detect(
    store: &Store,
    source: &str,
    external_id: &str,
    sender: &str,
    subject: &str,
    occurred_at: &str,
    thread: Option<&str>,
) -> Result<bool> {
    let sender_key = person(sender);
    if sender_key.is_empty() || external_id.trim().is_empty() || subject.trim().is_empty() {
        return Ok(false);
    }
    let Ok(instant) = DateTime::parse_from_rfc3339(occurred_at) else {
        return Ok(false);
    };
    let when = instant.to_utc();
    if when > Utc::now() + chrono::Duration::minutes(5) {
        return Ok(false);
    }
    let conn = store.connection();
    let evidence = format!(
        "{} / {}",
        sender.trim(),
        subject.trim().chars().take(200).collect::<String>()
    );
    let prior: Option<String> = conn
        .query_row(
            "SELECT payload FROM commitment_updates WHERE source=?1 AND external_id=?2",
            params![source, external_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(raw) = prior {
        let previous: Value = serde_json::from_str(&raw)?;
        ensure!(
            previous["evidence"] == evidence
                && previous["occurred_at"]
                    == when.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            "同じ返答IDで内容が異なります。元の提案を確認してください"
        );
        return Ok(false);
    }
    let mut matches = Vec::new();
    for c in commitment::all(conn)? {
        if c["status"] != "waiting"
            || person(c["counterparty"].as_str().unwrap_or_default()) != sender_key
        {
            continue;
        }
        let outstanding = commitment::missing_names(&c)
            .into_iter()
            .any(|name| topic_matches(name, subject));
        // A second message covering a different item may have arrived before
        // the first was manually logged. Only suggest it, never apply it here.
        let guard=if outstanding && c["last_update"]["kind"]=="reply" {
            "last_non_reply_at"
        } else {"last_source_at"};
        let after_registration = ["created_at", guard]
            .iter()
            .filter_map(|k| c[*k].as_str())
            .all(|s| DateTime::parse_from_rfc3339(s).is_ok_and(|t| instant > t));
        if !after_registration {
            continue;
        }
        let reference = c["source_ref"].as_str().filter(|s| !s.is_empty());
        let same_thread = thread.is_some() && thread == reference;
        if same_thread
            || outstanding
            || topic_matches(c["request"].as_str().unwrap_or_default(), subject)
        {
            matches.push(c["id"].clone());
        }
    }
    if matches.is_empty() {
        return Ok(false);
    }
    let mut args = json!({"kind":"reply","source":source,
        "external_id":external_id,"occurred_at":occurred_at,"evidence":evidence,"source_ref":format!("{source}:{external_id}")});
    if matches.len() == 1 {
        args["commitment_id"] = matches[0].clone();
    }
    let out = commitment::dispatch(store, "commitment_ingest", &args)?;
    Ok(out["update"]["status"] == "pending")
}

pub fn lookup(store: &Store, id: &str) -> Result<Value> {
    let key = id.trim().to_ascii_uppercase();
    ensure!(!key.is_empty(), "約束IDを指定してください");
    let mut matches = commitment::all(store.connection())?
        .into_iter()
        .filter(|c| {
            let full = c["id"].as_str().unwrap_or_default();
            full == key || util::short(full) == key
        });
    let c = matches.next().context("約束が見つかりません")?;
    ensure!(matches.next().is_none(), "完全な約束IDを指定してください");
    Ok(c)
}

pub fn draft(store: &Store, id: &str) -> Result<Value> {
    let c = lookup(store, id)?;
    ensure!(
        c["status"] == "waiting",
        "相手待ちの約束だけ下書きを作成できます"
    );
    let who = c["counterparty"].as_str().context("相手が不明です")?;
    let honorific = if who.ends_with("さん") || who.ends_with('様') || who.ends_with("御中") {
        ""
    } else {
        "様"
    };
    let request = c["request"].as_str().context("依頼内容が不明です")?;
    let outstanding = commitment::missing_names(&c);
    let topic = if outstanding.is_empty() {
        format!("「{request}」")
    } else {
        format!(
            "「{request}」のうち、未回答の「{}」",
            outstanding.join("・")
        )
    };
    let when = c["reply_due"]
        .as_str()
        .map(|s| format!("\n回答希望日時は{}です。", util::local_datetime(s)))
        .unwrap_or_default();
    let text=format!("{who}{honorific}\n\n先日お願いした{topic}について、現在の状況を教えていただけますか。{when}\nお時間がかかる場合は、ご回答の目安をお知らせいただけると助かります。\nよろしくお願いいたします。");
    Ok(json!({"commitment_id":c["id"],"revision":c["revision"],"draft":text,"sent":false}))
}

/// A person who has already seen the reply can confirm it in one atomic step.
/// Replay uses stable operation identities. Do not manufacture a task completion.
pub fn record_reply(store: &Store, args: &Value) -> Result<Value> {
    ensure!(args["confirmed"] == true, "返答の確認が必要です");
    let op = args["op_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("op_id が必要です")?;
    let id = args["commitment_id"].as_str().context("約束IDが必要です")?;
    store.write_atomic(|| {
        let p=commitment::dispatch(store,"commitment_ingest",&json!({
            "source":"manual-reply","external_id":op,"kind":"reply",
            "commitment_id":id,"occurred_at":args["occurred_at"],"evidence":args["evidence"]
        }))?;
        let mut apply = json!({
            "op_id":format!("reply-apply-{op}"),"action":"apply","confirmed":true,
            "commitment_id":id,"update_id":p["update"]["id"],"expected_revision":args["expected_revision"]
        });
        if let Some(items) = args.get("received_items") {
            apply["received_items"] = items.clone();
        }
        commitment::dispatch(store, "commitment_apply", &apply)
    })
}
