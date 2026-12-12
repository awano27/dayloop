use anyhow::{anyhow, Result};
use serde::Deserialize;

use crate::{chat, store::Store};

#[derive(Deserialize)]
struct TeamsRow {
    source_ref: String,
    title: String,
    message_id: Option<String>,
    #[serde(alias = "sender_name")]
    sender: Option<String>,
    #[serde(alias = "received_at")]
    occurred_at: Option<String>,
    #[serde(alias = "body")]
    preview: Option<String>,
}

fn parse_batch(text: &str) -> Result<chat::Batch> {
    let rows: Vec<TeamsRow> = serde_json::from_str(text)?;
    let mut batch = chat::Batch::default();
    for row in rows {
        if row.title.trim().is_empty() || row.source_ref.trim().is_empty() {
            return Err(anyhow!("Teams の title と source_ref が必要です"));
        }
        if let (Some(id), Some(sender), Some(text), Some(at)) =
            (row.message_id, row.sender, row.preview, row.occurred_at)
        {
            if let Some(message) = chat::Message::new(&row.source_ref, &id, &sender, &text, &at) {
                batch.messages.push(message);
            }
        }
        batch.items.push(chat::Item {
            title: row.title.trim().into(),
            source_ref: row.source_ref,
        });
    }
    Ok(batch)
}

pub fn ingest(store: &Store, text: &str) -> Result<usize> {
    super::chat_live::ingest_with_replies(store, &parse_batch(text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_metadata_never_uses_a_topic_as_an_answer() {
        let batch = parse_batch(r#"[
            {"source_ref":"teams:1","title":"topic only"},
            {"source_ref":"teams:2","title":"topic","message_id":"msg","sender":"田中","occurred_at":"2026-12-01T03:30:00Z"},
            {"source_ref":"teams:3","title":"topic","message_id":"msg","sender_name":"田中","received_at":"2026-12-01T03:30:00Z","body":"見積の回答です"}
        ]"#).unwrap();
        assert_eq!(batch.items.len(), 3);
        assert_eq!(batch.messages.len(), 1);
        assert_eq!(batch.messages[0].thread, "teams:3");
        assert_eq!(batch.messages[0].subject, "見積の回答です");
    }
}
