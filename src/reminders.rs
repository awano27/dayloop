//! Notification state is separate from the promise. Snoozing never counts as
//! answering a question and never changes a journal, revision or deadline.
use crate::{notify, store::Store, util};
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json,Value};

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

/// Only the polling loops publish a heartbeat. A one-shot check, the UI and
/// a saved snooze cannot make a stopped monitor appear to be running.
pub fn watch_tick(store: &Store, method: &str, now: DateTime<Utc>) -> Result<usize> {
    let result=tick(store,method,now);
    let sample=json!({"checked_at":instant(now),"method":method,"ok":result.is_ok()});
    store.connection().execute(
        "INSERT INTO work_records(kind,id,revision,data) VALUES('reminder_monitor','loop',1,?1)
         ON CONFLICT(kind,id) DO UPDATE SET revision=revision+1,data=excluded.data
         WHERE json_extract(data,'$.checked_at') <= json_extract(excluded.data,'$.checked_at')",
        [sample.to_string()],
    )?;
    result
}

pub fn status(store: &Store, method: &str, now: DateTime<Utc>) -> Result<Value> {
    let conn=store.connection();
    let raw:Option<String>=conn.query_row(
        "SELECT data FROM work_records WHERE kind='reminder_monitor' AND id='loop'",[],|r|r.get(0)
    ).optional()?;
    let sample:Value=raw.as_deref().and_then(|s|serde_json::from_str(s).ok()).unwrap_or_default();
    let recent=sample["checked_at"].as_str()
        .and_then(|s|DateTime::parse_from_rfc3339(s).ok())
        .is_some_and(|stamp| stamp<=now && stamp>=now-Duration::minutes(2));
    let paused=paused_until(store)?;
    let state=if method=="none" {"disabled"}
        else if paused.as_ref().is_some_and(|s|s>&instant(now)) {"paused"}
        else if recent && sample["method"]==method && sample["ok"]==true {"running"}
        else {"unknown"};
    let mut requests=json!({});
    let mut q=conn.prepare(
        "SELECT c.id,d.snooze_until,d.delivered_at FROM commitments c
         JOIN reminder_delivery d ON d.commitment_id=c.id AND d.next_check=c.next_check
         WHERE c.status IN ('waiting','replied')")?;
    let mut rows=q.query([])?;
    while let Some(row)=rows.next()? {
        requests[row.get::<_, String>(0)?]=json!({"until":row.get::<_,Option<String>>(1)?,
            "delivered_at":row.get::<_,Option<String>>(2)?});
    }
    Ok(json!({"state":state,"method":method,"checked_at":sample["checked_at"],"now":instant(now),
        "paused_until":paused,"requests":requests}))
}

/// Verify the appointment and its notification cycle under the writer lock.
/// A stale tab may not snooze a replacement appointment or replay a delivery.
pub fn reserve(store: &Store, args: &Value, method: &str, now: DateTime<Utc>) -> Result<Value> {
    let id=args["id"].as_str().context("依頼を選択してください")?;
    store.write_atomic(|| {
        let (check,revision):(String,i64)=store.connection().query_row(
            "SELECT next_check,revision FROM commitments WHERE id=?1 AND status IN ('waiting','replied')",
            [id],|row| Ok((row.get(0)?,row.get(1)?))
        ).context("確認する依頼が変更されました。画面を更新してください")?;
        ensure!(args["expected_revision"]==revision && args["expected_next_check"]==check &&
            args["expected_notice"]==status(store,method,now)?["requests"][id],
            "確認日時または通知の状態が変わりました。画面を更新してください");
        let until=snooze(store,Some(id),30,now)?;
        Ok(json!({"until":until,"monitor":status(store,method,now)?}))
    })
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
        // Check every write before the external side effect. A failed
        // delivery rolls the uncommitted batch back for the next poll.
        for (id, check, _) in &rows {
            conn.execute(
                "INSERT INTO reminder_delivery(commitment_id,next_check,delivered_at)
                VALUES(?1,?2,?3) ON CONFLICT(commitment_id,next_check) DO UPDATE SET
                delivered_at=excluded.delivered_at, snooze_until=NULL",
                params![id, check, at],
            )?;
        }
        let delivery = notify::send(method, &message);
        if matches!(delivery, notify::Sent::Failed | notify::Sent::None) {
            bail!("通知を保存できませんでした。次回再試行します");
        }
        crate::serve::log_event(&format!("reminders {} {}", rows.len(), delivery.log_line()));
        Ok(rows.len())
    })
}
