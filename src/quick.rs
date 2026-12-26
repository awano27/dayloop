//! Deliberately small Japanese input grammar. Parsing is local and side-effect free.
//! Always preview ambiguous prose; never infer a wait time from a date alone.
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone};
use serde_json::{json, Value};

fn normalize(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap(),
            '：' => ':',
            '　' => ' ',
            '－' => '-',
            _ => c,
        })
        .collect()
}

fn parse_day(s: &str, base: NaiveDate) -> Option<(NaiveDate, &str, bool)> {
    if let Some(day) = s.get(..10).and_then(|d| crate::util::parse_date(d).ok()) {
        return Some((day, &s[10..], false));
    }
    for (label, days) in [
        ("明後日", 2),
        ("あさって", 2),
        ("明日", 1),
        ("あした", 1),
        ("今日", 0),
        ("本日", 0),
    ] {
        if let Some(rest) = s.strip_prefix(label) {
            return Some((base + Duration::days(days), rest, false));
        }
    }
    let (offset, text) = if let Some(rest) = s.strip_prefix("来週") {
        (Some(7), rest)
    } else if let Some(rest) = s.strip_prefix("今週") {
        (Some(0), rest)
    } else {
        (None, s)
    };
    let weekday = text.chars().next()?;
    let n = "月火水木金土日".chars().position(|c| c == weekday)? as i64;
    let tail = text.strip_prefix(weekday)?.strip_prefix('曜')?;
    let diff = n - i64::from(base.weekday().num_days_from_monday());
    let days = offset.map_or(diff.rem_euclid(7), |v| diff + v);
    Some((
        base + Duration::days(days),
        tail.strip_prefix('日').unwrap_or(tail),
        offset.is_none(),
    ))
}

pub fn date(text: &str, base: NaiveDate) -> Result<String> {
    let t = normalize(text);
    let (day, tail, _) = parse_day(&t, base)
        .context("日付は YYYY-MM-DD、明日、水曜、来週月曜などで指定してください")?;
    ensure!(tail.trim().is_empty(), "日付を確認してください");
    Ok(day.to_string())
}

fn time(text: &str) -> Result<NaiveTime> {
    let s = text.trim();
    let rest = s
        .strip_prefix("午後")
        .or_else(|| s.strip_prefix("午前"))
        .unwrap_or(s);
    let (h, m) = if let Some((h, m)) = rest.split_once('時') {
        (
            h,
            match m {
                "" => "0",
                "半" => "30",
                _ => m
                    .strip_suffix('分')
                    .context("時刻は 15時30分 のように入力してください")?,
            },
        )
    } else {
        rest.split_once(':')
            .context("時刻を指定してください（例　明日15時、金曜 9:30）")?
    };
    let mut hour = h.parse::<u32>().context("時刻の「時」を確認してください")?;
    if rest != s {
        ensure!(
            (1..=12).contains(&hour),
            "午前・午後は1〜12時で指定してください"
        );
        hour = hour % 12 + if s.starts_with("午後") { 12 } else { 0 };
    }
    NaiveTime::from_hms_opt(
        hour,
        m.parse().context("時刻の「分」を確認してください")?,
        0,
    )
    .context("時刻の範囲が不正です")
}

pub fn datetime(text: &str, now: DateTime<Local>) -> Result<String> {
    let s = normalize(text);
    if let Ok(d) = DateTime::parse_from_rfc3339(&s) {
        ensure!(d > now, "未来の日時を指定してください");
        return Ok(d.to_rfc3339());
    }
    let base = now.date_naive();
    let (day, tail, weekday) =
        parse_day(&s, base).context("確認日を指定してください（例　明日15時）")?;
    let time = time(tail.trim_start_matches(['の', ' ', 'T']))?;
    let mut dt = day.and_time(time);
    if weekday && dt <= now.naive_local() {
        dt += Duration::weeks(1);
    }
    let d = Local
        .from_local_datetime(&dt)
        .single()
        .context("曖昧な現地時刻です。UTCオフセット付きで入力してください")?;
    ensure!(d > now, "未来の日時を指定してください");
    Ok(d.to_rfc3339())
}

fn estimate(text: &str) -> Result<i64> {
    let (n, multiplier) = if let Some(v) = text.strip_suffix("時間") {
        (v, 60)
    } else {
        (
            text.strip_suffix('分')
                .context("見積は30分や2時間の形式で指定してください")?,
            1,
        )
    };
    let n = n.parse::<i64>().context("見積を確認してください")?;
    ensure!(
        (1..=10080 / multiplier).contains(&n),
        "見積は1分から7日までです"
    );
    Ok(n * multiplier)
}

// Parse only bounded deadline phrases. A clock next to an event or a duration
// alone is not a promise. Never roll a past clock into another day.
fn task_deadline(s: &str, now: DateTime<Local>) -> Option<(String, Value)> {
    let today = now.date_naive();
    let (before, after) = s.split_once("まで").or_else(|| {
        let (_, tail, _) = parse_day(s, today)?;
        let end = tail.trim_start_matches(['の',' ']).strip_prefix("午前中")?;
        Some((&s[..s.len()-end.len()], end))
    })?;
    let rest = after.strip_prefix('に').unwrap_or(after).trim_start_matches(['、',' ']);
    let mut token = before.trim();
    let mut title = rest.to_string();
    if rest.is_empty() && !parse_day(token,today).is_some_and(|(_,tail,_)| {
        let tail=tail.trim_start_matches(['の',' ']);
        tail.is_empty() || tail=="午前中" || time(tail).is_ok()
    }) && time(token).is_err() {
        let (head, tail) = token.rsplit_once([' ', '、'])?;
        title = head.trim().to_string();
        token = tail;
        if let Some((name, day)) = head.trim().rsplit_once([' ', '、']) {
            if parse_day(day,today).is_some_and(|(_,suffix,_)|suffix.trim_matches('の').is_empty()) {
                token = before[name.len()..].trim_start_matches([' ', '、']);
                title = name.to_owned();
            }
        }
    }
    let parsed = parse_day(token, today);
    let (day, tail, _) = parsed.unwrap_or((today, token, false));
    let clock = tail.trim_start_matches(['の',' ','T']);
    let mut draft = json!({"due":day.to_string()});
    let ambiguous = rest.contains("まで") || token.matches('時').count()>1 ||
        token.matches(':').count()>1 || token.contains('か') || token.contains('〜') ||
        token.contains('～') || token.contains("または");
    if clock.is_empty() && parsed.is_some() && !ambiguous {
        return Some((title,draft));
    }
    if !clock.contains('時') && !clock.contains(':') && !clock.contains("午前中") && !ambiguous {
        return None;
    }
    if ambiguous {
        // Keep all possible subjects and conditions visible for correction.
        return Some((s.to_owned(),json!({"due":null,"timing_note":"期限の候補が複数あります。回答希望を1つ指定してください。"})));
    }
    if clock == "午前中" {
        draft["timing_note"]=json!(format!("{day} の午前中（正午までの範囲）。回答希望の時刻を指定してください。"));
    } else if let Ok(at) = time(clock) {
        let dt = day.and_time(at);
        if dt.and_local_timezone(Local).single().is_none() {
            draft["timing_note"]=json!("現地時刻を一意に特定できません。回答希望を確認してください。");
        } else {
            draft["requested_at"]=json!(dt.format("%Y-%m-%dT%H:%M").to_string());
            if dt<=now.naive_local() {
                draft["timing_note"]=json!("回答希望を過ぎています。時刻を相談し、確認した日時に直してください。");
            } else if day!=today {
                draft["timing_note"]=json!(format!("回答希望は {day} です。今日の作業でよいか確認してください。"));
            }
        }
    } else {
        return Some((s.to_owned(),json!({"due":null,"timing_note":"回答希望の日時を読み取れません。原文を確認してください。"})));
    }
    Some((title,draft))
}

pub fn parse(text: &str, now: DateTime<Local>) -> Result<Value> {
    let raw = normalize(text);
    let s = raw.trim_end_matches(['。', ' ']);
    ensure!(
        !s.is_empty() && s.chars().count() <= 1000,
        "1〜1000文字で入力してください"
    );
    if let Some((clause, when)) = s
        .split_once("依頼した")
        .filter(|(_, tail)| !tail.starts_with('い'))
        .or_else(|| s.split_once("依頼しました"))
        .or_else(|| s.split_once("依頼済み"))
        .or_else(|| s.split_once("依頼。"))
        .or_else(|| s.split_once("依頼、"))
        .or_else(|| s.split_once("お願いした。"))
    {
        let (who, what) = clause
            .split_once('に')
            .context("「田中さんに見積を依頼した。明日15時に確認」のように入力してください")?;
        let request = what.trim().trim_end_matches('を');
        ensure!(
            !who.trim().is_empty() && !request.is_empty(),
            "依頼した相手と内容を確認してください"
        );
        let when = when.trim_start_matches(['。', '、', ' ', '\n']);
        // Never discard a second date or additional instructions after までに.
        let (time, explicit_reply_deadline) = if let Some((at, condition)) =
            when.split_once("までに")
        {
            let condition = condition.trim();
            let tail = ["返事","返信","回答","返答"].iter()
                .find_map(|word|condition.strip_prefix(word))
                .and_then(|rest|rest.strip_prefix("がなければ").or_else(||rest.strip_prefix("がなかったら")))
                .context("返答期限と確認時刻を確認してください。別々に指定するときは相手待ちの登録画面を使えます")?;
            ensure!(
                matches!(
                    tail.trim_start_matches(['、', ' ']),
                    "確認"
                        | "確認する"
                        | "催促"
                        | "催促する"
                        | "リマインド"
                        | "リマインドする"
                        | "連絡"
                        | "連絡する"
                ),
                "複数の時刻や条件が含まれています。相手待ちの登録画面で確認してください"
            );
            (at, true)
        } else {
            let time = [
                "に確認する",
                "に確認",
                "に催促する",
                "に催促",
                "にリマインド",
                "確認",
            ]
            .iter()
            .find_map(|tail| when.strip_suffix(tail))
            .unwrap_or(when);
            (time, false)
        };
        let at = datetime(time.trim(), now)?;
        let mut draft = json!({"kind":"wait","counterparty":who.trim(),"request":request,
            "next_check":at,"evidence":text.trim()});
        if explicit_reply_deadline {
            draft["reply_due"] = json!(at);
        }
        return Ok(draft);
    }
    if s.contains("返事がなければ") || s.contains("相手待ち") || s.ends_with("を依頼")
    {
        bail!("相手待ちは「A社に見積を依頼した。明日15時に確認」の形で入力してください");
    }
    let mut title = s;
    let mut due = None;
    let mut minutes = None;
    // Only consume separate suffixes; a number inside a title stays in the title.
    for _ in 0..2 {
        let Some((head, tail)) = title.rsplit_once([' ', '、']) else {
            break;
        };
        let token = tail.trim_start_matches("見積");
        if token.ends_with('分') || token.ends_with("時間") {
            if !token
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || c == '-')
            {
                break;
            }
            ensure!(minutes.is_none(), "見積を1つだけ指定してください");
            minutes = Some(estimate(token)?);
        } else if let Some(day) = tail.strip_prefix("期限").or_else(|| {
            tail.strip_suffix("まで").filter(|d| date(d, now.date_naive()).is_ok())
        }) {
            ensure!(due.is_none(), "期限を1つだけ指定してください");
            due = Some(date(day, now.date_naive())?);
        } else {
            break;
        }
        title = head.trim_end();
    }
    let mut draft = json!({"due":due});
    let mut name = title.to_owned();
    if let Some((cleaned, mut fields)) = task_deadline(title,now) {
        if due.is_some() {
            fields=json!({"due":null,"timing_note":"期限の候補が複数あります。日時を指定してください。"});
        }
        draft=fields;
        name=cleaned;
    } else if let Some((day, rest, _)) = parse_day(title, now.date_naive()) {
        if let Some(rest)=rest.strip_prefix(' ') {
            ensure!(due.is_none(), "期限を1つだけ指定してください");
            draft["due"]=json!(day.to_string());
            name=rest.trim().to_owned();
        }
    }
    ensure!(!name.trim().is_empty(), "仕事の名前を入力してください");
    draft["kind"]=json!("task");
    draft["title"]=json!(name);
    draft["estimate_min"]=json!(minutes);
    if draft.get("timing_note").is_some() || draft.get("requested_at").is_some() {
        draft["original"]=json!(text.trim());
    }
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 14, 16, 0, 0).unwrap()
    }
    #[test]
    fn weekdays_and_offsets() {
        for (s, d) in [
            ("水曜15時", "2026-12-16T15:00"),
            ("月曜１５時半", "2026-12-21T15:30"),
            ("来週水曜日 午後3時10分", "2026-12-23T15:10"),
            ("明日 ９：０５", "2026-12-15T09:05"),
            ("2027-01-02T17:00", "2027-01-02T17:00"),
        ] {
            assert!(datetime(s, now()).unwrap().starts_with(d), "{s}");
        }
        for s in [
            "今日12時",
            "明日",
            "今週月曜9時",
            "明日25時",
            "水曜12:61",
            "今度の水曜日",
        ] {
            assert!(datetime(s, now()).is_err(), "{s}");
        }
    }
    #[test]
    fn task_deadlines_keep_dates_clocks_and_uncertainty_separate() {
        let now = Local.with_ymd_and_hms(2026,12,26,15,0,0).unwrap();
        for (phrase,at) in [
            ("今日15時10分までに", "2026-12-26T15:10"),
            ("本日 １５：１０までに", "2026-12-26T15:10"),
            ("金曜日の17時まで", "2027-01-01T17:00"),
            ("午後4時までに", "2026-12-26T16:00"),
            ("明日9時までに", "2026-12-27T09:00"),
            ("今日14時までに", "2026-12-26T14:00"),
        ] {
            let raw=format!("{phrase}契約書をレビューする 30分");
            let d=parse(&raw,now).unwrap();
            assert_eq!(d["original"],raw);
            assert_eq!(d["title"],"契約書をレビューする");
            assert_eq!(d["due"],&at[..10]);
            assert_eq!(d["requested_at"],at);
            assert_eq!(d["estimate_min"],30);
            assert_eq!(d["timing_note"].is_string(), !at.starts_with("2026-12-26") || at.ends_with("14:00"));
        }
        for s in ["15時の会議 15分","見積書を確認する 15分"] {
            let draft=parse(s,now).unwrap();
            assert!(draft["requested_at"].is_null() && draft["due"].is_null());
        }
        let dated=parse("確認する 明日 15:10まで 30分",now).unwrap();
        assert_eq!(dated["requested_at"],"2026-12-27T15:10");
        assert_eq!(dated["title"],"確認する");
        for s in ["明日までに 20分","今日15時までに 30分","明日 午前中に 20分"] {
            assert!(parse(s,now).is_err(),"{s}");
        }
        for s in ["明日午前中に見積書を確認する 20分","今日15時か16時までに回答 30分","今日25時までに回答 30分","今日16時までに確認、明日17時までに回答 30分"] {
            let d = parse(s,now).unwrap();
            assert!(d["timing_note"].is_string() && d["requested_at"].is_null(),"{d}");
            assert_eq!(d["original"],s);
        }
    }
    #[test]
    fn japanese_drafts() {
        let w = parse(
            "田中さんに設計書のレビューを依頼した。水曜日の15時までに返事がなければ確認する。",
            now(),
        )
        .unwrap();
        assert_eq!(w["request"], "設計書のレビュー");
        assert_eq!(w["counterparty"], "田中さん");
        assert!(w["next_check"]
            .as_str()
            .unwrap()
            .starts_with("2026-12-16T15:00"));
        for s in [
            "明日までに週次報告を作る ３０分",
            "週次報告を作る 明日まで 30分",
            "週次報告を作る 30分 期限明日",
        ] {
            assert_eq!(
                parse(s, now()).unwrap(),
                json!({"kind":"task","title":"週次報告を作る","due":"2026-12-15","estimate_min":30})
            );
        }
        assert_eq!(w["reply_due"], w["next_check"]);
        let simple = parse("田中さんに見積を依頼。明日15時に確認", now()).unwrap();
        assert_eq!(simple["kind"], "wait");
        assert!(simple.get("reply_due").is_none());
        assert!(parse(
            "田中さんに見積を依頼した。明日10時までに返事がなければ明後日14時に確認",
            now()
        )
        .is_err());
        assert_eq!(
            parse("田中さんに資料を依頼したい 30分", now()).unwrap()["kind"],
            "task"
        );
        assert_eq!(parse("資料作成 2時間", now()).unwrap()["estimate_min"], 120);
        assert!(parse("田中さんに見積を依頼した", now()).is_err());
        assert!(parse("資料作成 0分", now()).is_err());
    }
}
