//! Notification state is separate from the promise. Snoozing never counts as
//! answering a question and never changes a journal, revision or deadline.
use crate::{notify, store::Store, util};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

fn instant(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// An empty id represents a global pause. An individual snooze belongs to
/// one appointment only, so changing its next_check starts a new cycle.
pub fn snooze(store: &Store, id: Option<&str>, minutes: u32, now: DateTime<Utc>) -> Result<String> {
    if minutes > 60 * 24 * 30 {
        bail!("休止は30日以内で指定してください");
    }
    let until = instant(now + Duration::minutes(i64::from(minutes)));
    store.write_atomic(|| {
        let conn = store.connection();
        let (key, check) = match id {
            Some(id) => {
                let mut q = conn.prepare(
                    "SELECT id,next_check FROM commitments WHERE status IN ('waiting','replied')
                     AND next_check<=?1 AND (id=?2 OR substr(id,-8)=?2)",
                )?;
                let mut rows = q.query(params![instant(now), id])?;
                let row = rows
                    .next()?
                    .context("確認時刻を過ぎた約束が見つかりません")?;
                let pair = (row.get::<_, String>(0)?, row.get::<_, String>(1)?);
                if rows.next()?.is_some() {
                    bail!("完全な約束IDを指定してください");
                }
                pair
            }
            None => (String::new(), String::new()),
        };
        conn.execute(
            "INSERT INTO reminder_delivery(commitment_id,next_check,snooze_until)
             VALUES(?1,?2,?3) ON CONFLICT(commitment_id,next_check) DO UPDATE SET
             delivered_at=NULL, snooze_until=excluded.snooze_until",
            params![key, check, until],
        )?;
        Ok(until)
    })
}

pub fn paused_until(store: &Store) -> Result<Option<String>> {
    Ok(store
        .connection()
        .query_row(
            "SELECT snooze_until FROM reminder_delivery WHERE commitment_id='' AND next_check=''",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

/// Use an indexed overdue query rather than testing equality to the current
/// minute. A restart or sleep gap therefore catches up without replaying notices.
pub fn tick(store: &Store, method: &str, now: DateTime<Utc>) -> Result<usize> {
    if method == "none" {
        return Ok(0);
    }
    let at = instant(now);
    let conn = store.connection();
    store.write_atomic(|| {
        if paused_until(store)?.is_some_and(|t| t > at) {
            return Ok(0);
        }
        let mut query = conn.prepare(
            "SELECT c.id,c.next_check,c.data FROM commitments c LEFT JOIN reminder_delivery d
             ON c.id=d.commitment_id AND c.next_check=d.next_check
             WHERE c.status IN ('waiting','replied') AND c.next_check<=?1
             AND d.delivered_at IS NULL AND (d.snooze_until IS NULL OR d.snooze_until<=?1)
             ORDER BY c.next_check,c.id",
        )?;
        let rows = query
            .query_map([&at], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            return Ok(0);
        }
        // Batch simultaneous and missed checks. Holding the local write lock
        // through delivery prevents two daemons sending the same batch.
        let (id, check, data) = &rows[0];
        let v: Value = serde_json::from_str(data)?;
        let brief = |key: &str| {
            v[key]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(40)
                .collect::<String>()
        };
        let message = format!(
            "確認時刻 {}件 / {} {} {} [{}]。dayloop check で確認",
            rows.len(),
            util::local_datetime(check),
            brief("counterparty"),
            brief("request"),
            util::short(id)
        );
        let delivery = notify::send(method, &message);
        if matches!(delivery, notify::Sent::Failed | notify::Sent::None) {
            bail!("通知を保存できませんでした。次回再試行します");
        }
        for (id, check, _) in &rows {
            conn.execute(
                "INSERT INTO reminder_delivery(commitment_id,next_check,delivered_at)
                VALUES(?1,?2,?3) ON CONFLICT(commitment_id,next_check) DO UPDATE SET
                delivered_at=excluded.delivered_at, snooze_until=NULL",
                params![id, check, at],
            )?;
        }
        crate::serve::log_event(&format!("reminders {} {}", rows.len(), delivery.log_line()));
        Ok(rows.len())
    })
}
