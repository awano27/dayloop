//! Keep source coverage independent from event count. A person can confirm
//! working hours and add local commitments without altering imported entries.
use super::*;
use chrono::{Datelike, NaiveTime};

pub(super) fn specs() -> Vec<Value> {
    let date = json!({"type":"string","description":"このPCの現地日付 YYYY-MM-DD"});
    let clock = json!({"type":"string","description":"このPCの現地時刻 HH:MM"});
    vec![
        spec(
            "work_calendar",
            "日別の勤務枠、予定の取得状態、取込予定と手入力分を区別して表示",
            json!({"date":date}),
            &["date"],
            false,
        ),
        spec(
            "work_day",
            "その日の勤務枠・休業日・手入力分を確認。外部予定や勤務設定を変更しない",
            json!({"date":date,"expected_revision":{"type":"integer","description":"work_calendar で表示した版"},
                "start":clock,"end":clock,"off":{"type":"boolean","description":"休業日は true"},
                "busy":{"type":"array","description":"手入力分だけを全件指定。空配列で手入力の予定なし",
                    "items":{"type":"object","properties":{"start":clock,"end":clock,"subject":{"type":"string"}},
                        "required":["start","end","subject"],"additionalProperties":false}}}),
            &["date", "expected_revision", "start", "end", "off", "busy"],
            true,
        ),
    ]
}

fn record(store: &Store, date: &str) -> Result<Value> {
    ensure!(
        crate::util::parse_date(date)?.to_string() == date,
        "日付は YYYY-MM-DD で指定してください"
    );
    Ok(find(store, "calendar", date)?.unwrap_or_else(|| {
        json!({
            "id":date,"date":date,"revision":0,"status":"unknown","source":null,
        "import_status":"unknown","import_source":null,"imported_at":null,"last_attempt_at":null,
            "off":false,"manual_hours":false,"busy":[]
        })
    }))
}

pub(crate) fn view(store: &Store, date: &str) -> Result<Value> {
    let mut row = record(store, date)?;
    let schedule = crate::config::load().schedule;
    let weekday = crate::util::parse_date(date)?.weekday().to_string();
    row["scheduled_workday"] = json!(schedule
        .workdays
        .iter()
        .any(|d| d.eq_ignore_ascii_case(&weekday)));
    if row["manual_hours"] != true {
        row["start"] = json!(schedule.work_start);
        row["end"] = json!(schedule.close);
        // An empty but complete calendar import is not an agreement to work
        // on a day off. Preserve the provider status and any manual override.
        if row["scheduled_workday"] == false && row["status"] == "complete" {
            row["off"] = json!(true);
            row["status"] = json!("off");
        }
    }
    row["events"] = json!(store.events_for_day(date)?);
    Ok(row)
}

fn interval(v: &Value) -> Result<()> {
    let clock = |k| -> Result<NaiveTime> {
        let value = text(v, k)?;
        let t =
            NaiveTime::parse_from_str(value, "%H:%M").context("時刻は HH:MM で指定してください")?;
        ensure!(
            value == t.format("%H:%M").to_string(),
            "時刻は HH:MM で指定してください"
        );
        Ok(t)
    };
    ensure!(
        clock("start")? < clock("end")?,
        "開始と終了は同じ日の中で、終了を後にしてください"
    );
    Ok(())
}

/// Manual working hours can open a weekend. A closed journal always wins.
pub(super) fn unavailable(store: &Store, date: &str, cal: &Value) -> Result<Option<&'static str>> {
    if store.get_day(date)?.is_some_and(|d| d.closed_at.is_some()) {
        Ok(Some("closed"))
    } else if cal["off"] == true || cal["manual_hours"] != true && cal["scheduled_workday"] == false {
        Ok(Some("off"))
    } else {
        Ok(None)
    }
}

pub(super) fn edit(store: &Store, v: &Value) -> Result<Value> {
    let date = text(v, "date")?;
    let mut row = record(store, date)?;
    ensure!(
        store.get_day(date)?.is_none_or(|d| d.closed_at.is_none()),
        "終了した日の勤務枠は変更できません"
    );
    ensure!(
        v["expected_revision"] == row["revision"],
        "表示後に予定が変わりました。再読み込みしてください"
    );
    interval(v)?;
    let mut busy = Vec::new();
    for b in v["busy"]
        .as_array()
        .context("手入力の予定を一覧で指定してください")?
    {
        let item = b
            .as_object()
            .context("手入力の予定の形式を確認してください")?;
        ensure!(
            item.keys()
                .all(|k| matches!(k.as_str(), "subject" | "start" | "end")),
            "手入力の予定には件名・開始・終了だけを指定してください"
        );
        interval(b)?;
        busy.push(
            json!({"start":text(b,"start")?,"end":text(b,"end")?,"subject":text(b,"subject")?}),
        );
    }
    let off = v["off"]
        .as_bool()
        .context("勤務日か休業日を指定してください")?;
    row["manual_hours"] = json!(true);
    row["start"] = json!(text(v, "start")?);
    row["end"] = json!(text(v, "end")?);
    row["off"] = json!(off);
    row["busy"] = json!(busy);
    row["source"] = json!("manual");
    row["status"] = json!(if off { "off" } else { "confirmed" });
    row["confirmed_at"] = json!(now());
    save(
        store,
        "calendar",
        "confirm",
        row,
        None,
        Some("勤務枠と予定を本人が確認"),
    )?;
    view(store, date)
}

/// Run this under the event replacement transaction. A fresh partial or
/// failed fetch invalidates availability, but cannot erase local commitments
/// or schedule work on a day the person has marked as off.
pub(crate) fn imported(store: &Store, date: &str, source: &str, status: &str) -> Result<()> {
    ensure!(
        matches!(status, "complete" | "partial" | "failed"),
        "不明な予定の取得状態です"
    );
    let mut row = record(store, date)?;
    row["import_status"] = json!(status);
    row["import_source"] = json!(source);
    row["last_attempt_at"] = json!(now());
    if status != "failed" {
        row["imported_at"] = row["last_attempt_at"].clone();
    }
    if row["off"] != true {
        row["source"] = json!(source);
        row["status"] = json!(status);
    }
    save(store, "calendar", "import", row, Some(status), Some(source))?;
    Ok(())
}
