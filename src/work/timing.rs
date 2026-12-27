//! Only an explicit start/resume and a recorded endpoint form an interval.
//! There is one running clock per ledger. Waiting or switching stops the clock
//! without restarting it after a reply. Inferences stay out of the sample.
use super::*;
use crate::{commitment, model::State, util};
use chrono::{Days, Local, NaiveDate};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

const MINIMUM: usize = 5;
const WINDOW: u64 = 28;
pub(super) fn specs() -> Vec<Value> {
    let rev = json!({"type":"integer"});
    let id = json!({"type":"string"});
    let min = json!({"type":"integer","minimum":1});
    vec![
        spec(
            "work_timing",
            "現在の計測と本人が採用した追加時間",
            json!({}),
            &[],
            false,
        ),
        spec(
            "work_clock",
            "進行中の1件の計測を休止または再開。計測は台帳で1件のみ",
            json!({"id":id,"action":{"type":"string","enum":["pause","start"]},"expected_revision":rev}),
            &["id", "action", "expected_revision"],
            true,
        ),
        spec(
            "work_insights",
            "直近28日の実績と欠測、割り込み、持ち越し、返答の根拠と見積への提案",
            json!({"date":id}),
            &[],
            false,
        ),
        spec(
            "work_time_review",
            "計測区間から実作業の分数を本人が確認・短縮、または集計から除外",
            json!({"id":id,"expected_revision":rev,"action":{"type":"string","enum":["confirm","exclude"]},
                "actual_min":min,"evidence":id}),
            &["id", "expected_revision", "action", "evidence"],
            true,
        ),
        spec(
            "work_allowance",
            "見積の追加時間を本人が採用・修正・停止。仕事の見積に自動適用しない",
            json!({"date":id,"revision":id,"expected_revision":rev,"action":{"type":"string","enum":["adopt","edit","stop"]},
                "minutes":min,"reason":id}),
            &["date", "revision", "expected_revision", "action", "reason"],
            true,
        ),
    ]
}
pub(crate) fn running_id(conn: &Connection) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT task_id FROM work_intervals WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .optional()?)
}
pub(crate) fn stop(conn: &Connection, id: &str, why: &str) -> Result<()> {
    conn.execute(
        "UPDATE work_intervals SET ended_at=?1,stop_kind=?2 WHERE task_id=?3 AND ended_at IS NULL",
        params![now(), why, id],
    )?;
    Ok(())
}
pub(crate) fn begin(store: &Store, t: &Task, kind: &str) -> Result<()> {
    let conn = store.connection();
    ensure!(!conn.is_autocommit(), "計測には一括更新が必要です");
    let start = now();
    conn.execute(
        "UPDATE work_intervals SET ended_at=?1,stop_kind='switch' WHERE ended_at IS NULL",
        [&start],
    )?;
    conn.execute("INSERT INTO work_intervals(task_id,started_at,estimate_min,start_kind) VALUES(?1,?2,?3,?4)",
        params![t.id,start,t.estimate_min,kind])?;
    Ok(())
}
/// Whether the task was in progress before it was finished. The time between
/// the completion and the undo is a pause, not work, so a clock that stopped
/// with the completion restarts from now unless another task is being timed.
/// Only the user's own completion is a trusted endpoint; the others keep their
/// stop kind and stay out of the sample. An interrupted task keeps its memo.
pub(crate) fn undo_finish(store: &Store, t: &Task) -> Result<bool> {
    let conn = store.connection();
    let last: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT seq,stop_kind FROM work_intervals WHERE task_id=?1 ORDER BY seq DESC LIMIT 1",
            [&t.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((seq, kind)) = last else {
        return Ok(false);
    };
    if resume::paused(store, &t.id)? {
        return Ok(false);
    }
    if kind.as_deref() == Some("done") {
        conn.execute("UPDATE work_intervals SET stop_kind='pause' WHERE seq=?1", [seq])?;
    }
    if matches!(kind.as_deref(), Some("done" | "automatic" | "markdown"))
        && t.plan_date.is_some()
        && running_id(conn)?.is_none()
    {
        begin(store, t, "restart")?;
    }
    Ok(kind.as_deref() != Some("interrupt"))
}
fn policy(store: &Store) -> Result<Value> {
    Ok(find(store, "allowance", "personal")?.unwrap_or_else(|| {
        json!({"id":"personal","revision":0,"enabled":false,
        "minutes":null,"reason":"追加時間は未採用です"})
    }))
}
pub(crate) fn view(store: &Store) -> Result<Value> {
    let latest:Option<(i64,String,String,bool)>=store.connection().query_row(
        "SELECT seq,task_id,started_at,ended_at IS NULL FROM work_intervals ORDER BY seq DESC LIMIT 1",[],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    let mut revision = 0;
    let mut running = Value::Null;
    if let Some((seq, id, start, active)) = latest {
        revision = seq * 2 - i64::from(active);
        if active {
            let t = exact_task(store, &id)?;
            running = json!({"task_id":id,"title":t.title,"start":start});
        }
    }
    Ok(json!({"revision":revision,"running":running,"policy":policy(store)?}))
}
pub(super) fn clock(store: &Store, v: &Value) -> Result<Value> {
    let t = exact_task(store, text(v, "id")?)?;
    let before = view(store)?;
    ensure!(
        v["expected_revision"] == before["revision"],
        "計測が変わりました。読み直してください"
    );
    ensure!(t.state == State::InProgress, "進行中の仕事だけ計測できます");
    let active = before["running"]["task_id"] == t.id;
    match text(v, "action")? {
        "pause" => {
            ensure!(active, "この仕事は計測されていません");
            stop(store.connection(), &t.id, "pause")?;
        }
        "start" => {
            ensure!(!active, "この仕事は計測中です");
            dependency::ensure_ready(store, &t.id)?;
            ensure!(
                !commitment::blocked_task_ids(store)?.contains(&t.id)
                    && !resume::paused(store, &t.id)?,
                "返答・先行作業・中断の状態を確認してください"
            );
            begin(store, &t, "restart")?;
        }
        _ => bail!("計測の操作を確認してください"),
    }
    view(store)
}

fn instant(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|x| x.to_utc())
}
fn day(at: DateTime<Utc>) -> NaiveDate {
    at.with_timezone(&Local).date_naive()
}
fn label(why: &str) -> &'static str {
    match why {
        "wait" => "相手待ち",
        "dependency" => "先行作業待ち",
        "switch" => "別の仕事に着手",
        "pause" => "計測を休止",
        "interrupt" => "割り込み",
        "done" => "本人が完了",
        "automatic" => "自動処理で終了",
        "markdown" => "日誌から完了",
        "carry" => "持ち越し",
        "split" => "分割",
        _ => "終了時刻を確認できません",
    }
}
#[derive(Default)]
struct Sessions {
    by_task: BTreeMap<String, Vec<Value>>,
    overlap: BTreeSet<String>,
    parents: BTreeMap<String, Option<String>>,
}
impl Sessions {
    // Check all intervals in start order. A timestamp with a different UTC
    // offset still refers to the same instant; an overlap invalidates both.
    fn load(store: &Store) -> Result<Self> {
        let mut s = Sessions::default();
        let mut tree=store.connection().prepare(
            "SELECT child.id,child.carried_from,p.state,
            (SELECT COUNT(*) FROM tasks x WHERE x.carried_from=child.carried_from)
            FROM tasks child LEFT JOIN tasks p ON child.carried_from=p.id WHERE child.carried_from IS NOT NULL")?;
        let mut branches = tree.query([])?;
        while let Some(r) = branches.next()? {
            let state: Option<String> = r.get(2)?;
            let single =
                matches!(state.as_deref(), Some("carried" | "waiting")) && r.get::<_, i64>(3)? == 1;
            let parent: String = r.get(1)?;
            s.parents.insert(r.get(0)?, single.then_some(parent));
        }
        let mut spans = vec![];
        let mut q=store.connection().prepare("SELECT task_id,started_at,ended_at,estimate_min,stop_kind,start_kind FROM work_intervals ORDER BY seq")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let start: String = r.get(1)?;
            let end: Option<String> = r.get(2)?;
            let estimate: Option<i64> = r.get(3)?;
            let kind: Option<String> = r.get(4)?;
            let began: String = r.get(5)?;
            if let (Some(a), Some(b)) = (instant(&start), end.as_deref().and_then(instant)) {
                if a < b {
                    spans.push((a, b, id.clone()));
                }
            }
            let why = label(kind.as_deref().unwrap_or(""));
            s.by_task
                .entry(id.clone())
                .or_default()
                .push(json!({"task_id":id,"start":start,"end":end,"why":why,
                "start_kind":began,"stop_kind":kind,"estimate_min":estimate}));
        }
        spans.sort();
        let mut previous: Option<(DateTime<Utc>, String)> = None;
        for (a, b, id) in spans {
            if let Some((end, other)) = &previous {
                if a < *end {
                    s.overlap.insert(id.clone());
                    s.overlap.insert(other.clone());
                }
                if b <= *end {
                    continue;
                }
            }
            previous = Some((b, id));
        }
        Ok(s)
    }
    fn measured(&self, t: &Task, entries: &[Value]) -> std::result::Result<i64, &'static str> {
        let closed = t
            .closed_at
            .as_deref()
            .and_then(instant)
            .ok_or("完了日時が不明です")?;
        if entries.iter().any(|r| {
            r["task_id"]
                .as_str()
                .is_some_and(|id| self.overlap.contains(id))
        }) {
            return Err("計測区間に重複があります");
        }
        if entries.is_empty() || entries[0]["start_kind"] != "start" {
            return Err("着手時刻の記録がありません");
        }
        if entries.last().is_none_or(|r| r["stop_kind"] != "done") {
            return Err("完了までの計測がありません。休止後の再開や本人の完了時刻が不明です");
        }
        let mut ms = 0;
        let mut prior = None;
        for r in entries {
            let a = r["start"]
                .as_str()
                .and_then(instant)
                .ok_or("開始時刻が不明です")?;
            let b = r["end"]
                .as_str()
                .and_then(instant)
                .ok_or("終了時刻が不明です")?;
            if b <= a
                || prior.is_some_and(|end| end > a)
                || b > closed + chrono::Duration::seconds(1)
            {
                return Err("記録時刻の順序を確認できません");
            }
            if day(a) != day(b) {
                return Err("日をまたぐ連続計測は休止の有無が不明です");
            }
            if !matches!(
                r["stop_kind"].as_str(),
                Some("wait" | "switch" | "dependency" | "pause" | "interrupt" | "done" | "carry")
            ) {
                return Err("計測の終了理由が不明です");
            }
            if r["stop_kind"] == "done" && (b - closed).num_milliseconds().abs() > 1000 {
                return Err("計測の終了と完了日時が一致しません");
            }
            ms += (b - a).num_milliseconds();
            prior = Some(b);
        }
        if ms < 60_000 {
            return Err("計測は合計1分未満です");
        }
        Ok(ms / 60_000)
    }
    fn sample(&self, t: &Task, prior: Option<&Value>) -> Value {
        // A carry (including an overnight wait) changes IDs, not the unit
        // of work. A split has no defensible attribution of the earlier time.
        let mut lineage = vec![t.id.as_str()];
        let mut seen = BTreeSet::from([t.id.as_str()]);
        let mut ambiguous = false;
        let mut id = t.id.as_str();
        while let Some(parent) = self.parents.get(id) {
            let Some(prev) = parent.as_deref().filter(|p| seen.insert(*p)) else {
                ambiguous = true;
                break;
            };
            lineage.push(prev);
            id = prev;
        }
        let intervals: Vec<Value> = lineage
            .iter()
            .rev()
            .filter_map(|key| self.by_task.get(*key))
            .flatten()
            .cloned()
            .collect();
        let estimate = intervals
            .first()
            .and_then(|r| r["estimate_min"].as_i64())
            .filter(|n| *n > 0);
        let measured = if ambiguous {
            Err("分割や引き継ぎの元の時間を特定できないため欠測です")
        } else {
            self.measured(t, &intervals)
        };
        let proof = fingerprint(&json!([intervals, t.closed_at]));
        let reviewed = prior.filter(|p| p["proof"] == proof && measured.is_ok());
        let used = reviewed
            .and_then(|p| p["actual_min"].as_i64())
            .filter(|n| *n > 0 && measured.is_ok_and(|m| *n <= m));
        let excluded = reviewed.is_some_and(|p| p["action"] == "exclude");
        let (status, reason) = match measured {
            Err(why) => ("missing", why),
            Ok(_) if excluded => ("excluded", "本人が集計から除外"),
            Ok(_) if used.is_some() && estimate.is_none() => {
                ("confirmed", "着手時の見積がないため差分は未集計")
            }
            Ok(_) if used.is_some() => ("confirmed", "本人が実作業時間を確認"),
            Ok(_) => ("pending", "休憩や会議を除いた実作業時間を確認してください"),
        };
        json!({"task_id":t.id,"title":t.title,"closed_at":t.closed_at,"estimate_min":estimate,
            "measured_min":measured.ok(),"actual_min":used,"delta_min":used.zip(estimate).map(|(m,e)|m-e),
            "status":status,"reason":reason,"proof":proof,
            "revision":prior.and_then(|v|v["revision"].as_i64()).unwrap_or(0),
            "evidence":reviewed.and_then(|p|p["evidence"].as_str()).unwrap_or(""),
            "intervals":intervals})
    }
}

fn median(deltas: &mut [i64]) -> Option<i64> {
    deltas.sort_unstable();
    let n = deltas.len();
    match n {
        0 => None,
        n if n % 2 == 1 => Some(deltas[n / 2]),
        _ => Some(((i128::from(deltas[n / 2 - 1]) + i128::from(deltas[n / 2])) / 2) as i64),
    }
}
pub(super) fn insights(store: &Store, v: &Value) -> Result<Value> {
    let date = util::resolve_date(optional(v, "date")?)?;
    let to = util::parse_date(&date)?;
    let from = to
        .checked_sub_days(Days::new(WINDOW - 1))
        .context("集計日を確認してください")?;
    let at = Utc::now();
    let sessions = Sessions::load(store)?;
    let prior: BTreeMap<_, _> = records(store, "actual")?
        .into_iter()
        .filter_map(|p| Some((p["id"].as_str()?.to_owned(), p)))
        .collect();
    let mut samples = vec![];
    for t in store
        .report_tasks()?
        .iter()
        .filter(|t| t.state == State::Done)
    {
        let closed = t.closed_at.as_deref().and_then(instant);
        // A legacy row with no endpoint can be shown on its planned day as
        // missing, but never counted as a measurement.
        let at_day = closed
            .map(day)
            .or_else(|| util::parse_date(t.plan_date.as_deref()?).ok());
        if closed.is_some_and(|d| d > at) || !at_day.is_some_and(|d| from <= d && d <= to) {
            continue;
        }
        samples.push(sessions.sample(t, prior.get(&t.id)));
    }
    samples.sort_by_cached_key(|r| std::cmp::Reverse(r["closed_at"].as_str().and_then(instant)));
    let count = |name: &str| samples.iter().filter(|r| r["status"] == name).count();
    let mut deltas: Vec<_> = samples
        .iter()
        .filter_map(|r| r["delta_min"].as_i64())
        .collect();
    let n = deltas.len();
    let center = median(&mut deltas);
    let stats = json!({"completed":samples.len(),"measured":samples.len()-count("missing"),
        "confirmed":count("confirmed"),"missing":count("missing"),"excluded":count("excluded"),
        "comparable":n,"median_delta_min":center});
    let extra = center
        .filter(|m| n >= MINIMUM && *m > 0)
        .map(|m| m.min(120));
    let reason = if n < MINIMUM {
        format!("比較できる実績は{n}件です。{MINIMUM}件に達するまでは傾向を判断しません。")
    } else if let (Some(delta), Some(m)) = (center, extra) {
        format!("確認した{n}件で、実作業は着手時の見積より中央値で{delta}分長くなりました。似た仕事で{m}分の追加を試せます。")
    } else {
        format!("確認した{n}件で、見積との差の中央値は0分以下です。追加時間の提案はありません。")
    };
    let policy = policy(store)?;
    let revision = fingerprint(&json!([date, stats, samples, policy]));
    let signals = signals::analyze(store, from, to, at)?;
    Ok(
        json!({"date":date,"from":from.to_string(),"to":to.to_string(),"days":WINDOW,"samples":samples,
        "stats":stats,"signals":signals,"policy":policy,
        "suggestion":{"revision":revision,"minutes":extra,"reason":reason,"minimum":MINIMUM}}),
    )
}

pub(super) fn review(store: &Store, v: &Value) -> Result<Value> {
    let task = exact_task(store, text(v, "id")?)?;
    ensure!(
        task.state == State::Done
            && task
                .closed_at
                .as_deref()
                .and_then(instant)
                .is_some_and(|d| d <= Utc::now()),
        "本人の完了記録を確認してください"
    );
    let prior = find(store, "actual", &task.id)?;
    let sessions = Sessions::load(store)?;
    let sample = sessions.sample(&task, prior.as_ref());
    ensure!(
        v["expected_revision"] == sample["revision"],
        "実績が変わりました。再読み込みしてください"
    );
    let max = sample["measured_min"]
        .as_i64()
        .context("根拠が不足した計測は採用できません")?;
    let action = text(v, "action")?;
    let evidence = text(v, "evidence")?;
    let minutes = match action {
        "confirm" => Some(integer(v, "actual_min", 1, max)?),
        "exclude" => {
            ensure!(
                v["actual_min"].is_null(),
                "除外時には実作業時間を指定しません"
            );
            None
        }
        _ => bail!("実績の確認方法を選んでください"),
    };
    let record = save(
        store,
        "actual",
        action,
        json!({"id":task.id,"revision":sample["revision"],"action":action,
        "proof":sample["proof"],"measured_min":max,"actual_min":minutes,"evidence":evidence}),
        Some("本人が計測区間を確認"),
        Some(evidence),
    )?;
    Ok(json!({"sample":sessions.sample(&task,Some(&record))}))
}

pub(super) fn allowance(store: &Store, v: &Value) -> Result<Value> {
    let reason = text(v, "reason")?;
    let action = text(v, "action")?;
    let analysis = insights(store, v)?;
    let suggestion = &analysis["suggestion"];
    let before = &analysis["policy"];
    ensure!(
        before["revision"] == v["expected_revision"]
            && suggestion["revision"] == text(v, "revision")?,
        "対象の実績または追加時間が変わりました。再読み込みしてください"
    );
    let active = before["enabled"] == true;
    let minutes = match action {
        "adopt" | "edit" => {
            let m = integer(v, "minutes", 1, 120)?;
            ensure!(
                suggestion["minutes"].is_i64() || action == "edit" && active,
                "採用できる提案はありません"
            );
            ensure!(
                action != "adopt" || suggestion["minutes"] == m,
                "修正する場合は編集を選択してください"
            );
            Some(m)
        }
        "stop" => {
            ensure!(
                active && v["minutes"].is_null(),
                "停止する追加時間を確認してください"
            );
            None
        }
        _ => bail!("追加時間の操作を確認してください"),
    };
    let saved = save(
        store,
        "allowance",
        action,
        json!({"id":"personal","revision":before["revision"],
        "enabled":minutes.is_some(),"minutes":minutes,"from":analysis["from"],"to":analysis["to"],
        "stats":analysis["stats"],"reason":reason}),
        Some(reason),
        Some(text(suggestion, "reason")?),
    )?;
    Ok(json!({"policy":saved}))
}
