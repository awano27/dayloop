//! Offline calendar sync. The dates are in the future so plan() uses full workdays.
use chrono::{DateTime, Duration, Local, TimeZone};
use dayloop::{
    capacity,
    graph_office::Loaded,
    intake::{self, fixture::FixtureSource, model::CalendarItem, Source},
    store::Store,
};
use std::{ffi::OsString, path::PathBuf};

fn at(day: u32, hour: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(2099, 1, day, hour, 0, 0)
        .single()
        .unwrap()
}

fn event(id: &str, start: DateTime<Local>, end: DateTime<Local>) -> CalendarItem {
    CalendarItem {
        entry_id: id.into(),
        subject: id.into(),
        start,
        end,
        location: None,
        organizer: None,
        is_organizer: false,
        response_required: false,
        all_day: false,
    }
}

#[test]
fn fixture_and_graph_select_overlapping_intervals_with_exclusive_ends() {
    let events = vec![
        event("ended", at(4, 21), at(5, 0)),
        event("overnight", at(4, 23), at(5, 12)),
        event("whole-range", at(3, 0), at(8, 0)),
        event("single", at(5, 10), at(5, 11)),
        event("midnight", at(6, 18), at(7, 0)),
        event("later", at(7, 0), at(7, 1)),
    ];
    let fixture = FixtureSource {
        mails: vec![],
        events: events.clone(),
    };
    let graph = Loaded {
        mails: vec![],
        events,
    };
    for source in [&fixture as &dyn Source, &graph] {
        let selected = source
            .events(at(5, 0).date_naive(), at(6, 0).date_naive())
            .unwrap();
        assert_eq!(
            selected
                .iter()
                .map(|e| e.entry_id.as_str())
                .collect::<Vec<_>>(),
            ["overnight", "whole-range", "single", "midnight"],
            "{}",
            source.name()
        );
    }
}

struct Home(PathBuf, Option<OsString>);

impl Drop for Home {
    fn drop(&mut self) {
        match &self.1 {
            Some(value) => std::env::set_var("DAYLOOP_HOME", value),
            None => std::env::remove_var("DAYLOOP_HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sync(store: &Store, source: &dyn Source, day: u32) -> usize {
    let now = at(day, 8);
    intake::ingest(
        store,
        source,
        &Default::default(),
        now - Duration::days(1),
        now,
        false,
    )
    .unwrap()
    .events
}

#[test]
fn sync_preserves_all_days_real_times_and_capacity_across_refreshes() {
    let home = Home(
        std::env::temp_dir().join(format!("dayloop-calendar-{}", ulid::Ulid::new())),
        std::env::var_os("DAYLOOP_HOME"),
    );
    std::fs::create_dir(&home.0).unwrap();
    std::env::set_var("DAYLOOP_HOME", &home.0);
    let store = Store::open().unwrap();
    let date = "2099-01-05";
    let tomorrow = "2099-01-06";
    store
        .add_task("資料作成", None, Some(60), "manual", None, Some(date))
        .unwrap();
    let mut graph = Loaded {
        mails: vec![],
        events: vec![
            event("overnight", at(4, 23), at(5, 12)),
            event("single", at(5, 14), at(5, 15)),
            event("midnight", at(5, 17), at(6, 0)),
        ],
    };
    assert_eq!(sync(&store, &graph, 4), 3);
    assert_eq!(sync(&store, &graph, 5), 3);
    assert_eq!(
        store.events_for_day("2099-01-04").unwrap()[0].entry_id,
        "overnight"
    );
    let today = store.events_for_day(date).unwrap();
    assert_eq!(today.len(), 3);
    assert_eq!(today[0].start, at(4, 23).to_rfc3339());
    assert_eq!(today[0].end, at(5, 12).to_rfc3339());
    assert_eq!(today[1].entry_id, "single");
    assert_eq!(today[2].entry_id, "midnight");
    assert!(store.events_for_day(tomorrow).unwrap().is_empty());
    let plan = capacity::plan(&store, date).unwrap();
    assert_eq!(plan.busy_min, 300);
    assert_eq!(plan.free_min, 240);
    assert_eq!(plan.slots[0].start, "12:00");
    assert_eq!(capacity::plan(&store, tomorrow).unwrap().busy_min, 0);

    graph.events = vec![event("vacation", at(3, 0), at(7, 12))];
    graph.events[0].all_day = true;
    for _ in 0..2 {
        assert_eq!(sync(&store, &graph, 5), 1);
        for day in [date, tomorrow] {
            assert_eq!(store.events_for_day(day).unwrap().len(), 1);
            let full = capacity::plan(&store, day).unwrap();
            assert_eq!((full.free_min, full.busy_min), (0, 540));
            assert!(full.slots.is_empty());
        }
    }
    assert_eq!(sync(&store, &graph, 6), 1);
    assert_eq!(capacity::plan(&store, date).unwrap().free_min, 0);
    assert_eq!(capacity::plan(&store, "2099-01-07").unwrap().busy_min, 180);
    graph.events.clear();
    assert_eq!(sync(&store, &graph, 6), 0);
    assert_eq!(capacity::plan(&store, tomorrow).unwrap().free_min, 540);
}
