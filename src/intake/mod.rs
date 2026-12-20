pub mod chat_live;
pub mod devops_live;
pub mod fixture;
pub mod github_intake;
pub mod jira_live;
pub mod minutes;
pub mod model;
pub mod outlook_com;
pub mod recap;
pub mod rules;
pub mod teams;
pub mod tickets;

use anyhow::Result;
use chrono::{DateTime, Duration, Local, NaiveDate};
use serde_json::{json, Value};

use crate::config::{Config, IntakeConfig};
use crate::markdown;
use crate::model::Event;
use crate::store::Store;
use crate::util;

use fixture::FixtureSource;
use model::{CalendarItem, MailItem};
use outlook_com::OutlookCom;
use rules::{event_prep_hit, mail_hit};

pub trait Source {
    fn name(&self) -> &'static str;
    fn mails(&self, since: DateTime<Local>) -> Result<Vec<MailItem>>;
    /// Include events already in progress on the first day. Both dates are local and inclusive.
    fn events(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<CalendarItem>>;
}

/// Compare local calendar days without assuming a day always lasts 24 hours.
/// An event ending exactly at midnight occupies none of the new day.
pub(crate) fn overlaps_days(event: &CalendarItem, from: NaiveDate, to: NaiveDate) -> bool {
    from <= to
        && event.start < event.end
        && event.start.date_naive() <= to
        && event.end.naive_local() > from.and_time(chrono::NaiveTime::MIN)
}

#[derive(Debug, Clone)]
pub struct SyncResult {
    pub name: String,
    pub ok: bool,
    pub candidates_added: usize,
    pub candidates_skipped: usize,
    pub events: usize,
    pub files_processed: usize,
    pub files_failed: usize,
    pub error: Option<String>,
}

impl SyncResult {
    /// Operational outcome; source coverage remains independently conservative.
    pub fn status(&self) -> &'static str {
        if self.ok {
            "success"
        } else if self.candidates_added
            + self.candidates_skipped
            + self.events
            + self.files_processed
            > 0
        {
            "partial"
        } else {
            "failed"
        }
    }

    pub fn summary_line(&self) -> String {
        format!(
            "{} {}: 候補 +{}（重複 {}）、予定 {} 件、ファイル成功 {} / 失敗 {}{}",
            self.name,
            self.status(),
            self.candidates_added,
            self.candidates_skipped,
            self.events,
            self.files_processed,
            self.files_failed,
            self.error
                .as_ref()
                .map(|e| format!("; {e}"))
                .unwrap_or_default()
        )
    }

    pub fn serve_line(&self) -> String {
        format!("intake {}", self.summary_line())
    }

    fn fail(&mut self, stage: &str, detail: &str) {
        self.ok = false;
        let message = format!("{stage}: {detail}");
        match &mut self.error {
            Some(error) => {
                error.push_str("; ");
                error.push_str(&message);
            }
            None => self.error = Some(message),
        }
    }
}

pub fn ingest(
    store: &Store,
    src: &dyn Source,
    cfg: &IntakeConfig,
    since: DateTime<Local>,
    now: DateTime<Local>,
    dry_run: bool,
) -> Result<SyncResult> {
    let from = now.date_naive();
    let to = from + Duration::days(1);
    // Fetch outside the write lock. An unavailable source must not turn
    // yesterday's cached meetings into an apparently free calendar.
    let fetch = || -> Result<_> { Ok((src.mails(since)?, src.events(from, to)?)) };
    let (mails, mut cals) = match fetch() {
        Ok(rows) => rows,
        Err(error) => {
            if !dry_run {
                calendar_failed(store, src.name(), from)?;
            }
            return Err(error);
        }
    };
    cals.retain(|c| overlaps_days(c, from, to));
    let save = || save_intake(store, src, cfg, now, &mails, &cals, dry_run);
    if dry_run {
        return save();
    }
    // A reply proposal, its candidate, both calendar days and their
    // coverage have to describe the same successful batch.
    let result = match store.write_atomic(save) {
        Ok(result) => result,
        Err(error) => {
            calendar_failed(store, src.name(), from)?;
            return Err(error);
        }
    };
    for day in [from, to] {
        markdown::export_if_open(store, &day.to_string())?;
    }
    let today = from.to_string();
    crate::graph::apply_known_candidates(store, &today)?;
    crate::jev::grow_if_configured(store, &today)?;
    Ok(result)
}

fn calendar_failed(store: &Store, source: &str, from: NaiveDate) -> Result<()> {
    store.write_atomic(|| {
        for day in [from, from + Duration::days(1)] {
            store.replace_calendar(&day.to_string(), vec![], source, "failed")?;
        }
        Ok(())
    })
}

fn save_intake(
    store: &Store,
    src: &dyn Source,
    cfg: &IntakeConfig,
    now: DateTime<Local>,
    mails: &[MailItem],
    cals: &[CalendarItem],
    dry_run: bool,
) -> Result<SyncResult> {
    let mut added = 0usize;
    let mut skipped = 0usize;
    for m in mails {
        if !dry_run {
            crate::followup::detect(
                store,
                &format!("{}-mail", src.name()),
                &m.entry_id,
                &m.sender_name,
                &m.subject,
                &m.received_at.to_rfc3339(),
                None,
            )?;
        }
        let Some(hit) = mail_hit(m, cfg) else {
            continue;
        };
        if dry_run {
            println!("  [{}] {}", hit.reason, hit.title);
            added += 1;
            continue;
        }
        let source_ref = if src.name() == "graph" {
            format!("graph:mail:{}", m.entry_id)
        } else {
            hit.source_ref.clone()
        };
        let source_name = if src.name() == "graph" {
            "mail"
        } else {
            "outlook"
        };
        match store.add_candidate(&hit.title, source_name, Some(&source_ref))? {
            Some(_) => added += 1,
            None => skipped += 1,
        }
    }
    for c in cals {
        let Some(hit) = event_prep_hit(c, now, cfg) else {
            continue;
        };
        if dry_run {
            println!("  [{}] {}", hit.reason, hit.title);
            added += 1;
            continue;
        }
        let source_ref = if src.name() == "graph" {
            format!("graph:cal:{}:prep", c.entry_id)
        } else {
            hit.source_ref.clone()
        };
        let source_name = if src.name() == "graph" {
            "meeting"
        } else {
            "outlook"
        };
        match store.add_candidate(&hit.title, source_name, Some(&source_ref))? {
            Some(_) => added += 1,
            None => skipped += 1,
        }
    }

    if dry_run {
        for c in cals {
            println!("  [event] {} {}", c.start.to_rfc3339(), c.subject);
        }
    } else {
        let from = now.date_naive();
        let coverage = if src.name() == "fixture" { "complete" } else { "partial" };
        for day in [from, from + Duration::days(1)] {
            let ds = day.to_string();
            let evs = cals
                .iter()
                .filter(|c| overlaps_days(c, day, day))
                .map(|c| calendar_to_event(c, src.name(), day))
                .collect();
            store.replace_calendar(&ds, evs, src.name(), coverage)?;
        }
    }

    Ok(SyncResult {
        name: src.name().to_string(),
        ok: true,
        candidates_added: added,
        candidates_skipped: skipped,
        events: cals.len(),
        files_processed: 0,
        files_failed: 0,
        error: None,
    })
}

fn calendar_to_event(c: &CalendarItem, source: &str, date: NaiveDate) -> Event {
    // entry_id is a global primary key. Keep the original for prep references
    // on the start day, and avoid replacing that row when saving later days.
    // Preserve the true end instant for meeting observations.
    let entry_id = if date == c.start.date_naive() {
        c.entry_id.clone()
    } else {
        format!("dayloop:continuation:{date}:{}", c.entry_id)
    };
    Event {
        entry_id,
        date: date.to_string(),
        start: c.start.to_rfc3339(),
        end: c.end.to_rfc3339(),
        subject: c.subject.clone(),
        location: c.location.clone(),
        organizer: c.organizer.clone(),
        is_organizer: c.is_organizer,
        source: source.to_string(),
        synced_at: util::now(),
    }
}

pub fn run_outlook(store: &Store, cfg: &Config, since: Option<&str>, dry_run: bool) -> SyncResult {
    if !crate::privacy::allows("outlook") {
        let mut result = counted("outlook", 0);
        result.fail("privacy", "Outlook は未許可です");
        return result;
    }
    let since_dt = match parse_since(since, cfg.intake.lookback_days) {
        Ok(d) => d,
        Err(e) => {
            return SyncResult {
                name: "outlook".into(),
                ok: false,
                candidates_added: 0,
                candidates_skipped: 0,
                events: 0,
                files_processed: 0,
                files_failed: 0,
                error: Some(e.to_string()),
            };
        }
    };
    let src = OutlookCom::new(cfg.intake.read_body);
    match ingest(store, &src, &cfg.intake, since_dt, Local::now(), dry_run) {
        Ok(r) => r,
        Err(e) => SyncResult {
            name: "outlook".into(),
            ok: false,
            candidates_added: 0,
            candidates_skipped: 0,
            events: 0,
            files_processed: 0,
            files_failed: 0,
            error: Some(e.to_string()),
        },
    }
}

pub fn run_fixture(store: &Store, dir: &std::path::Path, cfg: &Config) -> Result<SyncResult> {
    let mut intake = cfg.intake.clone();
    let overlay = dir.join("intake.toml");
    if overlay.exists() {
        if let Ok(text) = std::fs::read_to_string(&overlay) {
            if let Ok(over) = toml::from_str::<IntakeConfig>(&text) {
                intake = over;
            }
        }
    }
    let src = match FixtureSource::load(dir) {
        Ok(source) => source,
        Err(error) => {
            calendar_failed(store, "fixture", Local::now().date_naive())?;
            let failed = SyncResult {
                name: "fixture".into(),
                ok: false,
                candidates_added: 0,
                candidates_skipped: 0,
                events: 0,
                files_processed: 0,
                files_failed: 0,
                error: Some(error.to_string()),
            };
            record_sync(store, &failed, "failed")?;
            return Err(error);
        }
    };
    let since = Local::now() - Duration::days(intake.lookback_days.max(30));
    let mut result = match ingest(store, &src, &intake, since, Local::now(), false) {
        Ok(result) => result,
        Err(error) => {
            let failed = SyncResult {
                name: "fixture".into(),
                ok: false,
                candidates_added: 0,
                candidates_skipped: 0,
                events: 0,
                files_processed: 0,
                files_failed: 0,
                error: Some(error.to_string()),
            };
            record_sync(store, &failed, "partial")?;
            return Err(error);
        }
    };
    let updates = dir.join("commitments.json");
    if updates.exists() {
        let imported = (|| -> Result<()> {
            let text = std::fs::read_to_string(&updates)?;
            let rows: Vec<Value> = serde_json::from_str(&text)?;
            for row in rows {
                crate::commitment::dispatch(store, "commitment_ingest", &row)?;
            }
            Ok(())
        })();
        if let Err(error) = imported {
            result.ok = false;
            result.error = Some(format!("約束fixtureは部分取得/取込失敗: {error}"));
        }
    }
    record_sync(
        store,
        &result,
        if result.ok { "success" } else { "partial" },
    )?;
    Ok(result)
}

pub fn sync_all(store: &Store, cfg: &Config) -> Vec<SyncResult> {
    let mut out = Vec::new();
    let permissions = crate::privacy::current();
    let allowed = |name: &str| permissions.sources.contains(name);
    if allowed("outlook") && cfg.intake.outlook {
        out.push(run_outlook(store, cfg, None, false));
    }
    if allowed("graph") && !out.iter().any(|s| s.ok) {
        out.push(run_graph(store, cfg));
    }
    for (name, run) in [
        ("github", run_github as fn(&Store) -> Option<SyncResult>),
        ("jira", run_jira),
        ("teams", run_teams),
        ("devops", run_devops),
    ] {
        if allowed(name) {
            out.push(run(store).unwrap_or_else(|| {
                let mut result = counted(name, 0);
                result.fail("credentials", "接続に必要な設定がありません");
                result
            }));
        }
    }
    if let Some(inbox) = run_inbox(store) {
        out.push(inbox);
    }
    for result in &mut out {
        // Existing adapters may cap their result set. Success does not prove
        // complete coverage of replies or changes.
        record_result(store, result);
    }
    out
}

fn record_sync(store: &Store, result: &SyncResult, status: &str) -> Result<()> {
    crate::commitment::dispatch(
        store,
        "commitment_sync",
        &json!({
            "op_id": ulid::Ulid::new().to_string(),
            "source": result.name,
            "status": status,
            "at": chrono::Utc::now().to_rfc3339(),
            "evidence": format!("候補追加={},重複={},予定={},ファイル成功={},ファイル失敗={},取得範囲の完全性={},詳細={}",
                result.candidates_added, result.candidates_skipped, result.events,
                result.files_processed, result.files_failed,
                if status == "success" { "fixture範囲内" } else { "未確認" },
                result.error.as_deref().unwrap_or("adapter returned")),
        }),
    )?;
    Ok(())
}

#[derive(Default)]
pub(super) struct BatchCounts {
    added: usize,
    skipped: usize,
}

/// Each fetched batch commits completely or leaves no candidate writes.
pub(super) fn ingest_candidates<'a>(
    store: &Store,
    source: &str,
    items: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<BatchCounts> {
    let tx = store.connection().unchecked_transaction()?;
    let mut counts = BatchCounts::default();
    for (title, source_ref) in items {
        if store
            .add_candidate(title, source, Some(source_ref))?
            .is_some()
        {
            counts.added += 1;
        } else {
            counts.skipped += 1;
        }
    }
    tx.commit()?;
    Ok(counts)
}

fn run_adapter<T>(
    name: &str,
    configured: bool,
    fetch: impl FnOnce() -> Result<T>,
    ingest: impl FnOnce(T) -> Result<BatchCounts>,
) -> Option<SyncResult> {
    if !configured {
        return None;
    }
    let mut result = counted(name, 0);
    match fetch() {
        Ok(items) => match ingest(items) {
            Ok(counts) => {
                result.candidates_added = counts.added;
                result.candidates_skipped = counts.skipped;
            }
            Err(error) => result.fail(
                "store",
                &format!(
                    "candidate batch failed; rolled back ({})",
                    safe_error_kind(&error)
                ),
            ),
        },
        // Provider errors may contain tokens, response bodies or URLs.
        Err(_) => result.fail("fetch", "source retrieval failed"),
    }
    Some(result)
}

/// Include only machine error categories, never SQL, paths, response bodies or credentials.
fn safe_error_kind(error: &anyhow::Error) -> String {
    for cause in error.chain() {
        if let Some(rusqlite::Error::SqliteFailure(code, _)) =
            cause.downcast_ref::<rusqlite::Error>()
        {
            return format!("sqlite:{:?}", code.code);
        }
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return format!("io:{:?}", io.kind());
        }
    }
    "validation_or_storage_error".into()
}

fn record_result(store: &Store, result: &mut SyncResult) {
    persist_result(result, |result, status| record_sync(store, result, status));
}

fn persist_result(result: &mut SyncResult, save: impl FnOnce(&SyncResult, &str) -> Result<()>) {
    let status = if result.ok || result.status() == "partial" {
        "partial"
    } else {
        "failed"
    };
    if let Err(error) = save(result, status) {
        result.fail(
            "sync_record",
            &format!(
                "synchronization record could not be saved ({})",
                safe_error_kind(&error)
            ),
        );
    }
}

fn run_devops(store: &Store) -> Option<SyncResult> {
    run_adapter(
        "devops",
        crate::devops::org().is_some(),
        crate::devops::fetch_assigned,
        |items| devops_live::ingest_report(store, &items),
    )
}

/// Read the configured inbox without contacting any external service.
pub fn run_inbox(store: &Store) -> Option<SyncResult> {
    let dir = crate::paths::inbox_dir();
    match std::fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    let mut result = counted("minutes", 0);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => {
            result.fail(
                "enumerate",
                &format!("inbox directory unavailable ({:?})", e.kind()),
            );
            return Some(result);
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                result.fail(
                    "enumerate",
                    &format!("inbox entry unavailable ({:?})", e.kind()),
                );
                continue;
            }
        };
        let path = entry.path();
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => continue,
            Err(e) => {
                result.files_failed += 1;
                result.fail(
                    "read",
                    &format!("file metadata unavailable ({:?})", e.kind()),
                );
                continue;
            }
        }
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext, "txt" | "md" | "html" | "htm") {
            continue;
        }
        match minutes::ingest_file(store, &path) {
            Ok(report) => {
                result.files_processed += 1;
                result.candidates_added += report.actions;
                result.candidates_skipped += report.skipped;
            }
            Err(error) if error.is::<std::io::Error>() => {
                result.files_failed += 1;
                result.fail(
                    "read",
                    &format!("file could not be read as UTF-8 ({})", safe_error_kind(&error)),
                );
            }
            Err(error) => {
                result.files_failed += 1;
                result.fail(
                    "store",
                    &format!(
                        "file candidate batch failed; rolled back ({})",
                        safe_error_kind(&error)
                    ),
                );
            }
        }
    }
    Some(result)
}

fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for ch in text.chars() {
        match ch {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn run_graph(store: &Store, cfg: &Config) -> SyncResult {
    let now = Local::now();
    let since = now - Duration::days(cfg.intake.lookback_days.max(1));
    let from = now.date_naive();
    let to = from + Duration::days(1);
    match crate::graph_office::fetch(since, from, to) {
        Ok((mails, events)) => {
            let src = crate::graph_office::Loaded { mails, events };
            match ingest(store, &src, &cfg.intake, since, now, false) {
                Ok(mut result) => {
                    result.name = "mail".into();
                    result
                }
                Err(e) => SyncResult {
                    name: "mail".into(),
                    ok: false,
                    candidates_added: 0,
                    candidates_skipped: 0,
                    events: 0,
                    files_processed: 0,
                    files_failed: 0,
                    error: Some(e.to_string()),
                },
            }
        }
        Err(_) => {
            let mut failed = counted("mail", 0);
            failed.fail("fetch", "メールと予定を取得できませんでした");
            if let Err(error) = calendar_failed(store, "graph", from) {
                failed.fail("calendar", &safe_error_kind(&error));
            }
            failed
        }
    }
}

pub fn link(store: &Store) -> Vec<SyncResult> {
    if cfg!(test) && std::env::var("DAYLOOP_LINK_LIVE").ok().as_deref() != Some("1") {
        return Vec::new();
    }
    let cfg = crate::config::load();
    let results = sync_all(store, &cfg);
    for result in &results {
        if result.candidates_added > 0 || result.events > 0 || !result.ok {
            println!("{}", result.serve_line());
            crate::serve::log_event(&result.serve_line());
        }
    }
    results
}

fn counted(name: &str, added: usize) -> SyncResult {
    SyncResult {
        name: name.into(),
        ok: true,
        candidates_added: added,
        candidates_skipped: 0,
        events: 0,
        files_processed: 0,
        files_failed: 0,
        error: None,
    }
}

fn run_github(store: &Store) -> Option<SyncResult> {
    run_adapter(
        "github",
        crate::github::token().is_some(),
        crate::github::fetch_assigned,
        |items| github_intake::ingest_report(store, &items),
    )
}

fn run_jira(store: &Store) -> Option<SyncResult> {
    run_adapter(
        "jira",
        crate::jira::creds().is_some(),
        crate::jira::fetch_assigned,
        |items| jira_live::ingest_report(store, &items),
    )
}

fn run_teams(store: &Store) -> Option<SyncResult> {
    run_adapter(
        "teams",
        crate::chat::token().is_some(),
        crate::chat::fetch_batch,
        |batch| chat_live::ingest_batch(store, &batch),
    )
}

pub fn sync_all_json(store: &Store, cfg: &Config) -> Value {
    results_json(&sync_all(store, cfg))
}

pub fn results_json(results: &[SyncResult]) -> Value {
    let sources: Vec<Value> = results
        .iter()
        .map(|r| {
            json!({
                "name": r.name,
                "ok": r.ok,
                "status": r.status(),
                "error": r.error,
                "candidates_added": r.candidates_added,
                "candidates_skipped": r.candidates_skipped,
                "events": r.events,
                "files_processed": r.files_processed,
                "files_failed": r.files_failed,
            })
        })
        .collect();
    let errors: Vec<Value> = results
        .iter()
        .filter(|r| !r.ok)
        .map(|r| {
            json!({
                "name": r.name,
                "error": r.error,
            })
        })
        .collect();
    json!({ "sources": sources, "errors": errors })
}

fn parse_since(spec: Option<&str>, lookback_days: i64) -> Result<DateTime<Local>> {
    match spec {
        None => Ok(Local::now() - Duration::days(lookback_days)),
        Some(s) => {
            if let Some(rest) = s.strip_suffix('d').or_else(|| s.strip_suffix('D')) {
                let n: i64 = rest.parse()?;
                Ok(Local::now() - Duration::days(n))
            } else {
                let d = crate::util::parse_date(s)?;
                d.and_hms_opt(0, 0, 0)
                    .and_then(|ndt| ndt.and_local_timezone(Local).earliest())
                    .ok_or_else(|| anyhow::anyhow!("since を解釈できません: {s}"))
            }
        }
    }
}

#[cfg(test)]
mod sync_result_tests {
    use super::*;

    #[test]
    fn fetched_adapter_failure_is_retained_and_sanitized_for_every_source() {
        for name in ["github", "devops", "jira", "teams"] {
            let failed = run_adapter(
                name,
                true,
                || Ok(vec!["synthetic"]),
                |_| {
                    Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(19),
                        Some("secret-body".into()),
                    )
                    .into())
                },
            )
            .unwrap();
            assert_eq!(failed.name, name);
            assert_eq!(failed.status(), "failed");
            assert_eq!(failed.candidates_added, 0);
            assert!(failed.error.as_deref().unwrap().contains("store"));
            assert!(failed
                .error
                .as_deref()
                .unwrap()
                .contains("ConstraintViolation"));
            assert!(!failed.error.as_deref().unwrap().contains("secret-body"));
            let json = results_json(&[failed]);
            assert_eq!(json["sources"].as_array().unwrap().len(), 1);
            assert_eq!(json["errors"].as_array().unwrap().len(), 1);
            assert_eq!(json["sources"][0]["status"], "failed");
        }
    }

    #[test]
    fn unconfigured_zero_and_fetch_failure_are_distinct() {
        let skipped = run_adapter::<()>(
            "github",
            false,
            || panic!("must not fetch"),
            |_| panic!("must not ingest"),
        );
        assert!(skipped.is_none());
        let empty = run_adapter("github", true, || Ok(()), |_| Ok(BatchCounts::default())).unwrap();
        assert_eq!(empty.status(), "success");
        assert_eq!(empty.candidates_added, 0);
        let failed = run_adapter::<()>(
            "github",
            true,
            || anyhow::bail!("secret token"),
            |_| panic!("must not ingest"),
        )
        .unwrap();
        assert_eq!(failed.status(), "failed");
        assert_eq!(
            failed.error.as_deref(),
            Some("fetch: source retrieval failed")
        );
    }

    #[test]
    fn ledger_failure_appends_to_import_failure_and_preserves_counts() {
        let mut result = counted("minutes", 2);
        result.fail("read", "invalid UTF-8");
        persist_result(&mut result, |r, status| {
            assert_eq!(r.candidates_added, 2);
            assert_eq!(status, "partial");
            Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(8),
                Some("secret path".into()),
            )
            .into())
        });
        assert_eq!(result.status(), "partial");
        let error = result.error.as_deref().unwrap();
        assert!(error.contains("read:"));
        assert!(error.contains("sync_record:"));
        assert!(error.contains("ReadOnly"));
        assert!(!error.contains("secret"));
        assert!(result.serve_line().contains("候補 +2"));
    }

    #[test]
    fn operational_zero_keeps_conservative_coverage_and_failure_is_recorded() {
        for (ok, expected) in [(true, "partial"), (false, "failed")] {
            let mut result = counted("github", 0);
            result.ok = ok;
            persist_result(&mut result, |_, status| {
                assert_eq!(status, expected);
                Ok(())
            });
            assert_eq!(result.ok, ok);
        }
    }
}
