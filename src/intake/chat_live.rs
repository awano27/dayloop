use anyhow::Result;

use crate::chat;
use crate::store::Store;

pub(crate) fn plain_html(text: &str) -> String {
    super::strip_tags(&text.replace("><", "> <"))
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub fn ingest_with_replies(store: &Store, batch: &chat::Batch) -> Result<usize> {
    Ok(ingest_batch(store, batch)?.added)
}

pub(super) fn ingest_batch(store: &Store, batch: &chat::Batch) -> Result<super::BatchCounts> {
    save(store, &batch.items, &batch.messages)
}

fn save(
    store: &Store,
    items: &[chat::Item],
    messages: &[chat::Message],
) -> Result<super::BatchCounts> {
    store.write_atomic(|| {
        let mut counts = super::BatchCounts::default();
        for item in items {
            if store
                .add_candidate(&item.title, "teams", Some(&item.source_ref))?
                .is_some()
            {
                counts.added += 1;
            } else {
                counts.skipped += 1;
            }
        }
        for message in messages {
            crate::followup::detect(
                store,
                "teams-message",
                &message.external_id,
                &message.sender,
                &message.subject,
                &message.occurred_at,
                Some(&message.thread),
            )?;
        }
        Ok(counts)
    })
}

pub fn ingest(store: &Store, items: &[chat::Item]) -> Result<usize> {
    Ok(ingest_report(store, items)?.added)
}

pub(super) fn ingest_report(store: &Store, items: &[chat::Item]) -> Result<super::BatchCounts> {
    save(store, items, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commitment::dispatch;
    use serde_json::json;

    #[test]
    fn later_messages_are_proposed_once_and_conflicts_roll_back_the_batch() {
        let _lock = crate::paths::TEST_HOME
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        struct Home(std::path::PathBuf, Option<std::ffi::OsString>);
        impl Drop for Home {
            fn drop(&mut self) {
                if let Some(old) = self.1.take() {
                    std::env::set_var("DAYLOOP_HOME", old);
                } else {
                    std::env::remove_var("DAYLOOP_HOME");
                }
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let home = Home(
            std::env::temp_dir().join(format!("dayloop-teams-{}", ulid::Ulid::new())),
            std::env::var_os("DAYLOOP_HOME"),
        );
        std::env::set_var("DAYLOOP_HOME", &home.0);
        let store = Store::open().unwrap();
        dispatch(
            &store,
            "commitment_register",
            &json!({
                "op_id":"teams-seed","counterparty":"田中","request":"見積",
                "source":"teams","source_ref":"teams:chat","evidence":"合成データ",
                "next_check":"2099-02-10T10:00:00+09:00"
            }),
        )
        .unwrap();
        let at = (chrono::Utc::now() + chrono::Duration::seconds(1)).to_rfc3339();
        let input = |id: &str| {
            json!({"id":"chat","topic":"週次会議",
            "lastMessagePreview":{"id":id,"createdDateTime":at,"from":{"user":{"displayName":"田中"}},
                "body":{"contentType":"text","content":"見積の回答です"}}})
        };
        let batch =
            chat::parse_batch(&json!({"value":[input("first"),input("second")]}).to_string())
                .unwrap();
        assert_eq!(ingest_with_replies(&store, &batch).unwrap(), 1);
        assert_eq!(ingest_with_replies(&store, &batch).unwrap(), 0);
        let snapshot = || dispatch(&store, "commitment_list", &json!({})).unwrap();
        let before = snapshot();
        assert_eq!(before["pending_updates"].as_array().unwrap().len(), 2);
        assert_eq!(before["commitments"][0]["status"], "waiting");
        let mut conflict = input("first");
        conflict["lastMessagePreview"]["body"]["content"] = json!("異なる内容");
        let batch = chat::parse_batch(
            &json!({"value":[{"id":"other","topic":"別の候補"},input("third"),conflict]})
                .to_string(),
        )
        .unwrap();
        assert!(ingest_with_replies(&store, &batch).is_err());
        assert_eq!(store.open_candidates().unwrap().len(), 1);
        assert_eq!(snapshot()["pending_updates"], before["pending_updates"]);
    }
}
