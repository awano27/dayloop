//! Recent Teams chats via Microsoft Graph. No token means nothing is imported.

use anyhow::{anyhow, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub source_ref: String,
}

/// Chat candidates are deduplicated by chat id. Reply proposals instead need
/// the individual message id, including when a chat has already been imported.
#[derive(Debug, Default)]
pub struct Batch {
    pub(crate) items: Vec<Item>,
    pub(crate) messages: Vec<Message>,
}

#[derive(Debug)]
pub(crate) struct Message {
    pub thread: String,
    pub external_id: String,
    pub sender: String,
    pub subject: String,
    pub occurred_at: String,
}

impl Message {
    pub(crate) fn new(
        thread: &str,
        id: &str,
        sender: &str,
        text: &str,
        occurred_at: &str,
    ) -> Option<Self> {
        let thread = thread.trim();
        let chat_id = thread.strip_prefix("teams:")?.trim();
        let id = id.trim();
        let sender = sender.trim();
        let occurred = chrono::DateTime::parse_from_rfc3339(occurred_at.trim()).ok()?;
        let subject: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        if chat_id.is_empty() || id.is_empty() || sender.is_empty() || subject.is_empty() {
            return None;
        }
        Some(Self {
            // Prefix the chat length so colons inside provider ids never collide.
            external_id: format!("{}:{chat_id}:{id}", chat_id.len()),
            thread: thread.to_owned(),
            sender: sender.to_owned(),
            subject,
            occurred_at: occurred.to_utc().to_rfc3339(),
        })
    }

    fn from_graph(thread: &str, preview: &serde_json::Value) -> Option<Self> {
        if !preview["deletedDateTime"].is_null()
            || preview["messageType"]
                .as_str()
                .is_some_and(|kind| kind != "message")
        {
            return None;
        }
        let body = &preview["body"];
        let content = body["content"].as_str()?;
        let text = match body["contentType"].as_str().unwrap_or("text") {
            "html" => crate::intake::chat_live::plain_html(content),
            "text" => content.to_owned(),
            _ => return None,
        };
        Self::new(
            thread,
            preview["id"].as_str()?,
            preview["from"]["user"]["displayName"].as_str()?,
            &text,
            preview["createdDateTime"].as_str()?,
        )
    }
}

pub fn token() -> Option<String> {
    for key in ["TEAMS_TOKEN", "GRAPH_TOKEN"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

pub fn parse_chats(body: &str) -> Result<Vec<Item>> {
    Ok(parse_batch(body)?.items)
}

pub fn parse_batch(body: &str) -> Result<Batch> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let mut out = Batch::default();
    for row in value["value"].as_array().into_iter().flatten() {
        let Some(id) = row["id"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let source_ref = format!("teams:{id}");
        if let Some(message) = Message::from_graph(&source_ref, &row["lastMessagePreview"]) {
            out.messages.push(message);
        }
        let topic = row
            .get("topic")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let preview = row
            .pointer("/lastMessagePreview/body/content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let title = if !topic.is_empty() {
            topic
        } else {
            preview.lines().next().unwrap_or("").trim()
        };
        if title.is_empty() {
            continue;
        }
        let title: String = title.chars().take(120).collect();
        out.items.push(Item { title, source_ref });
    }
    Ok(out)
}

pub fn fetch_recent() -> Result<Vec<Item>> {
    Ok(fetch_batch()?.items)
}

pub fn fetch_batch() -> Result<Batch> {
    let token = token().ok_or_else(|| anyhow!("Teams のトークンがありません"))?;
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(5))
        .build();
    let response = agent
        .get("https://graph.microsoft.com/v1.0/me/chats?$top=25&$expand=lastMessagePreview")
        .set("Authorization", &format!("Bearer {token}"))
        .set("Accept", "application/json")
        .set("User-Agent", "dayloop")
        .call()
        .map_err(|e| anyhow!("Teams に聞けません: {e}"))?;
    parse_batch(&response.into_string()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_or_preview_becomes_a_candidate() {
        let body = r#"{"value":[
            {"id":"19:abc","topic":"週次","lastMessagePreview":{"body":{"content":"資料を見て"}}},
            {"id":"19:def","topic":null,"lastMessagePreview":{"body":{"content":"お願い、見積を直して"}}}
        ]}"#;
        let items = parse_chats(body).unwrap();
        assert_eq!(items[0].title, "週次");
        assert_eq!(items[0].source_ref, "teams:19:abc");
        assert_eq!(items[1].title, "お願い、見積を直して");
    }

    #[test]
    fn reply_evidence_is_plain_bounded_and_independent_of_topic() {
        let body = serde_json::json!({"value":[{
            "id":"19:chat","topic":"週次会議",
            "lastMessagePreview":{"id":"42","messageType":"message",
                "createdDateTime":"2026-12-01T12:30:00+09:00",
                "from":{"user":{"displayName":"田中"}},
                "body":{"contentType":"html","content":format!("<p>見積の回答です。</p><p>{}</p>","漢".repeat(240))}}
        }]});
        let batch = parse_batch(&body.to_string()).unwrap();
        assert_eq!(batch.items[0].title, "週次会議");
        let m = &batch.messages[0];
        assert_eq!(m.thread, "teams:19:chat");
        assert_eq!(m.sender, "田中");
        assert_eq!(m.subject.chars().count(), 200);
        assert!(m.subject.starts_with("見積の回答です。"));
        assert!(!m.subject.contains('<'));
        assert_eq!(m.occurred_at, "2026-12-01T03:30:00+00:00");
        for (path, invalid) in [
            ("/id", ""),
            ("/from/user/displayName", " "),
            ("/body/content", ""),
            ("/createdDateTime", "2026-12-01"),
            ("/messageType", "systemEventMessage"),
        ] {
            let mut row = body.clone();
            *row["value"][0]["lastMessagePreview"]
                .pointer_mut(path)
                .unwrap() = invalid.into();
            let batch = parse_batch(&row.to_string()).unwrap();
            assert!(batch.messages.is_empty(), "{path}");
            assert_eq!(batch.items.len(), 1);
        }
    }

    #[test]
    fn identifiers_are_unique_per_chat_and_message() {
        let key = |thread, id| {
            Message::new(thread, id, "田中", "回答", "2026-12-01T03:30:00Z")
                .unwrap()
                .external_id
        };
        assert_ne!(key("teams:a:b", "c"), key("teams:a", "b:c"));
        assert_ne!(key("teams:a", "1"), key("teams:a", "2"));
        assert_eq!(key("teams:a", "1"), key("teams:a", "1"));
    }
}
