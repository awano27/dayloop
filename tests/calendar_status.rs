//! Synthetic calendar sources only. A successful fetch is not necessarily
//! complete, and an unavailable calendar must not erase an existing meeting.
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone};
use dayloop::{
    graph_office::Loaded,
    intake::{
        self,
        fixture::FixtureSource,
        model::{CalendarItem, MailItem},
        Source,
    },
    store::Store,
    tools,
};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};

const DAY: &str = "2099-01-05";
const NEXT: &str = "2099-01-06";
static LOCK: Mutex<()> = Mutex::new(());

struct Home {
    path: PathBuf,
    old: Option<OsString>,
    _guard: MutexGuard<'static, ()>,
}

impl Home {
    fn new() -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path =
            std::env::temp_dir().join(format!("dayloop-calendar-status-{}", ulid::Ulid::new()));
        std::fs::create_dir(&path).unwrap();
        let old = std::env::var_os("DAYLOOP_HOME");
        std::env::set_var("DAYLOOP_HOME", &path);
        Self {
            path,
            old,
            _guard: guard,
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        match &self.old {
            Some(old) => std::env::set_var("DAYLOOP_HOME", old),
            None => std::env::remove_var("DAYLOOP_HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn at(day: u32, hour: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(2099, 1, day, hour, 0, 0)
        .single()
        .unwrap()
}

fn meeting(id: &str, start: DateTime<Local>, end: DateTime<Local>) -> CalendarItem {
    CalendarItem {
        entry_id: id.into(),
        subject: "社内会議".into(),
        start,
        end,
        location: None,
        organizer: None,
        is_organizer: false,
        response_required: false,
        all_day: false,
    }
}

struct Offline;
impl Source for Offline {
    fn name(&self) -> &'static str {
        "graph"
    }
    fn mails(&self, _: DateTime<Local>) -> anyhow::Result<Vec<MailItem>> {
        Ok(vec![])
    }
    fn events(&self, _: NaiveDate, _: NaiveDate) -> anyhow::Result<Vec<CalendarItem>> {
        anyhow::bail!("synthetic fetch error")
    }
}

fn ingest(store: &Store, source: &dyn Source, dry: bool) -> anyhow::Result<intake::SyncResult> {
    let now = at(5, 8);
    intake::ingest(
        store,
        source,
        &Default::default(),
        now - Duration::days(1),
        now,
        dry,
    )
}
fn view(store: &Store, date: &str) -> Value {
    let data = tools::dispatch(store, "work_calendar", &json!({"date":date}));
    assert!(data.get("error").is_none(), "{data}");
    data
}
fn confirm(rev: i64, op: &str) -> Value {
    json!({"date":DAY,"op_id":op,"expected_revision":rev,"confirmed":true,
        "off":false,"start":"10:00","end":"17:00",
        "busy":[{"start":"12:00","end":"13:00","subject":"移動"}]})
}

#[test]
fn empty_unknown_partial_and_failed_are_distinct_and_preview_never_writes() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let initial = view(&store, DAY);
    assert_eq!(initial["status"], "unknown");
    assert_eq!(initial["revision"], 0);
    assert_eq!(initial["scheduled_workday"], true);
    assert_eq!(view(&store, "2099-01-04")["scheduled_workday"], false);
    let fixture = FixtureSource {
        mails: vec![],
        events: vec![],
    };
    ingest(&store, &fixture, true).unwrap();
    assert!(ingest(&store, &Offline, true).is_err());
    assert_eq!(view(&store, DAY), initial);
    ingest(&store, &fixture, false).unwrap();
    for d in [DAY, NEXT] {
        let empty = view(&store, d);
        assert_eq!(empty["status"], "complete");
        assert_eq!(empty["events"], json!([]));
    }
    let partial = Loaded {
        mails: vec![],
        events: vec![meeting("a", at(5, 16), at(6, 10))],
    };
    ingest(&store, &partial, false).unwrap();
    let before = view(&store, DAY);
    assert_eq!(before["status"], "partial");
    assert_eq!(before["source"], "graph");
    assert!(ingest(&store, &Offline, false).is_err());
    let failed = view(&store, DAY);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["imported_at"], before["imported_at"]);
    assert_eq!(failed["events"], before["events"]);
    assert_eq!(view(&store, NEXT)["events"][0]["subject"], "社内会議");
    let mut retry = confirm(failed["revision"].as_i64().unwrap(), "checked");
    retry["busy"] = json!([]);
    let checked = tools::dispatch(&store, "work_day", &retry);
    assert_eq!(checked["status"], "confirmed");
    assert_eq!(checked["import_status"], "failed");
    assert_eq!(checked["events"], failed["events"]);
}

#[test]
fn confirmed_hours_local_meetings_and_explicit_holidays_survive_imports() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let draft = confirm(0, "manual");
    let saved = tools::dispatch(&store, "work_day", &draft);
    assert_eq!(saved["status"], "confirmed");
    assert_eq!(saved["revision"], 1);
    assert_eq!(tools::dispatch(&store, "work_day", &draft), saved);
    let previous = store.plan_revision(DAY).unwrap();
    let fixture = FixtureSource {
        mails: vec![],
        events: vec![meeting("b", at(5, 9), at(5, 11))],
    };
    ingest(&store, &fixture, false).unwrap();
    let changed = view(&store, DAY);
    assert_ne!(store.plan_revision(DAY).unwrap(), previous);
    assert_eq!(changed["status"], "complete");
    assert_eq!(changed["start"], "10:00");
    assert_eq!(changed["end"], "17:00");
    assert_eq!(changed["busy"], draft["busy"]);
    assert_eq!(changed["events"].as_array().unwrap().len(), 1);
    assert!(tools::dispatch(&store, "work_day", &confirm(1, "old"))["error"].is_string());
    assert_eq!(view(&store, DAY), changed);
    let mut holiday = confirm(2, "holiday");
    holiday["off"] = json!(true);
    assert_eq!(
        tools::dispatch(&store, "work_day", &holiday)["status"],
        "off"
    );
    assert!(ingest(&store, &Offline, false).is_err());
    let restored = view(&Store::open().unwrap(), DAY);
    assert_eq!(restored["status"], "off");
    assert_eq!(restored["import_status"], "failed");
    assert_eq!(restored["busy"], draft["busy"]);
    assert!(!dayloop::paths::config_path().exists());
}

#[test]
fn invalid_intervals_and_unconfirmed_edits_do_not_change_a_day() {
    let _home = Home::new();
    let store = Store::open().unwrap();
    let initial = view(&store, DAY);
    for change in [
        json!({"start":"09:60"}),
        json!({"end":"10:00"}),
        json!({"off":true,"confirmed":false}),
        json!({"busy":[{"start":"13:00","end":"12:00","subject":"逆転"}]}),
        json!({"busy":[{"start":"12:00","end":"12:00","subject":"長さゼロ"}]}),
        json!({"busy":[{"start":"12:00","end":"13:00","subject":"会議","approved":true}]}),
        json!({"date":"2099-1-5"}),
    ] {
        let mut v = confirm(0, "invalid");
        v.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(
            tools::dispatch(&store, "work_day", &v)["error"].is_string(),
            "{v}"
        );
    }
    assert_eq!(view(&store, DAY), initial);
}

#[test]
fn failure_on_second_day_rolls_back_first_day_and_candidate_together() {
    let home = Home::new();
    let store = Store::open().unwrap();
    let before = FixtureSource {
        mails: vec![],
        events: vec![meeting("existing", at(5, 13), at(5, 14))],
    };
    ingest(&store, &before, false).unwrap();
    let original = view(&store, DAY);
    let db = rusqlite::Connection::open(home.path.join("dayloop.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stop_insert BEFORE INSERT ON events
        WHEN NEW.date='2099-01-06' BEGIN SELECT RAISE(ABORT,'second day failed'); END;",
    )
    .unwrap();
    let mut call = meeting("must-rollback", at(5, 16), at(6, 10));
    call.response_required = true;
    let changed = FixtureSource {
        mails: vec![],
        events: vec![call],
    };
    assert!(ingest(&store, &changed, false).is_err());
    assert!(store.open_candidates().unwrap().is_empty());
    assert_eq!(view(&store, DAY)["events"], original["events"]);
    assert_eq!(view(&store, DAY)["status"], "failed");
    assert_eq!(view(&store, NEXT)["status"], "failed");
    assert_eq!(view(&store, NEXT)["events"], json!([]));
}
