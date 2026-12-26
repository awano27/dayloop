use dayloop::store::Store;

static MINUTES_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Home {
    dir: std::path::PathBuf,
    _guard: std::sync::MutexGuard<'static, ()>,
    old: Option<String>,
}

impl Home {
    fn new() -> Self {
        let guard = MINUTES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old = std::env::var("DAYLOOP_HOME").ok();
        let dir = std::env::temp_dir().join(format!("dayloop-minutes-{}", ulid::Ulid::new()));
        std::fs::create_dir(&dir).unwrap();
        unsafe { std::env::set_var("DAYLOOP_HOME", &dir) };
        Self { dir, _guard: guard, old }
    }
    fn store(&self) -> Store { Store::open().unwrap() }
}

impl Drop for Home {
    fn drop(&mut self) {
        unsafe {
            match &self.old {
                Some(v) => std::env::set_var("DAYLOOP_HOME", v),
                None => std::env::remove_var("DAYLOOP_HOME"),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn actions_become_meeting_candidates_and_info_does_not() {
    let home = Home::new();
    let store = home.store();
    let text = "決定: 見積を直す\n共有: 来週は休会\n雑談\n";
    let report = dayloop::intake::minutes::ingest(&store, text).unwrap();
    assert_eq!(report.actions, 1);
    assert_eq!(report.info, 1);
    assert_eq!(report.ignored, 1);
    let cands = store.open_candidates().unwrap();
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].title, "見積を直す");
    assert_eq!(cands[0].source, "meeting");
    assert!(cands[0].source_ref.as_deref().unwrap().starts_with("minutes:"));
}

#[test]
fn decision_heading_becomes_a_candidate_and_share_heading_does_not() {
    let home = Home::new();
    let store = home.store();
    let text = "\
決定事項
- 見積を直す
共有事項
- 来週は休会
雑談
";
    let report = dayloop::intake::minutes::ingest(&store, text).unwrap();
    assert_eq!(report.actions, 1);
    assert_eq!(report.info, 1);
    let cands = store.open_candidates().unwrap();
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].title, "見積を直す");
    assert_eq!(cands[0].source, "meeting");
}

#[test]
fn named_notes_keep_distinct_sources_and_replay_across_inbox_and_cli() {
    let home = Home::new();
    let store = home.store();
    let dir = home.dir.join("inbox");
    std::fs::create_dir(&dir).unwrap();
    let first = dir.join("A社 打合せ.md");
    let second = dir.join("B社 打合せ.md");
    let text = "アクション: 納期を確認\n共有: 次回は未定\n";
    std::fs::write(&first, text).unwrap();
    std::fs::write(&second, text).unwrap();
    let sync = || dayloop::intake::run_inbox(&store).unwrap();
    assert_eq!(sync().candidates_added, 2);
    let mut items = store.open_candidates().unwrap();
    items.sort_by_key(|item| {
        item.source_ref
            .as_deref()
            .unwrap()
            .ends_with("B社 打合せ.md")
    });
    assert_eq!(items[0].title, "納期を確認");
    assert_eq!(items[0].title, items[1].title);
    for (item, name) in items.iter().zip(["A社 打合せ.md", "B社 打合せ.md"]) {
        let reference = item.source_ref.as_deref().unwrap();
        assert!(reference.starts_with("minutes:file:"));
        assert!(reference.ends_with(name));
        assert!(!reference.contains(&home.dir.to_string_lossy().into_owned()));
    }
    let task = store.accept_candidate(&items[0].id, None).unwrap();
    assert_eq!(task.source_ref, items[0].source_ref);
    store.reject_candidate(&items[1].id).unwrap();

    // Adding minutes before the existing action must not re-create it.
    std::fs::write(&first, format!("共有: 進捗\n{text}")).unwrap();
    assert_eq!(
        dayloop::intake::minutes::ingest_file(&store, &first)
            .unwrap()
            .skipped,
        1
    );
    assert_eq!(sync().candidates_skipped, 2);
    assert!(store.open_candidates().unwrap().is_empty());

    let third = home.dir.join("A社 打合せ.md");
    std::fs::write(&third, text).unwrap();
    assert_eq!(
        dayloop::intake::minutes::ingest_file(&store, &third)
            .unwrap()
            .actions,
        1
    );
    assert_ne!(
        store.open_candidates().unwrap()[0].source_ref,
        task.source_ref
    );
}

#[test]
fn unknown_legacy_document_is_never_assigned_by_title_alone() {
    let home = Home::new();
    let store = home.store();
    let text = "TODO: 提出する";
    assert_eq!(
        dayloop::intake::minutes::ingest(&store, text)
            .unwrap()
            .actions,
        1
    );
    assert_eq!(
        dayloop::intake::minutes::ingest(&store, text)
            .unwrap()
            .skipped,
        1
    );
    let old = store.open_candidates().unwrap().pop().unwrap();
    assert_eq!(old.source_ref.as_deref(), Some("minutes:0:提出する"));
    let file = home.dir.join("会議.md");
    std::fs::write(&file, text).unwrap();
    assert_eq!(
        dayloop::intake::minutes::ingest_file(&store, &file)
            .unwrap()
            .actions,
        1
    );
    assert_eq!(store.get_candidate(&old.id).unwrap(), old);
    assert_eq!(store.open_candidates().unwrap().len(), 2);
}

#[test]
fn known_inbox_recap_replays_old_reference_and_keeps_repeated_actions_distinct() {
    let home = Home::new();
    let store = home.store();
    let dir = home.dir.join("inbox");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("会議.html");
    store
        .add_candidate("確認", "meeting", Some("minutes:会議.html:確認"))
        .unwrap();
    std::fs::write(
        &file,
        "<h1>Action items</h1>\n<li>- 確認</li>\n<li>- 確認</li>",
    )
    .unwrap();
    let result = dayloop::intake::run_inbox(&store).unwrap();
    assert_eq!((result.candidates_added, result.candidates_skipped), (1, 1));
    let retry = dayloop::intake::minutes::ingest_file(&store, &file).unwrap();
    assert_eq!((retry.actions, retry.skipped), (0, 2));
    assert_eq!(store.open_candidates().unwrap().len(), 2);
}

#[test]
fn mixed_minutes_keep_decisions_and_end_the_action_section_at_the_next_heading() {
    let home = Home::new();
    let store = home.store();
    let dir = home.dir.join("inbox");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("混合議事録.md");
    let text = "# 決定事項\n- 作成\n# アクション アイテム\n- 提出\n# 共有事項\n- 参考";
    std::fs::write(&file, text).unwrap();
    let result = dayloop::intake::run_inbox(&store).unwrap();
    let mut titles = store
        .open_candidates()
        .unwrap()
        .into_iter()
        .map(|candidate| candidate.title)
        .collect::<Vec<_>>();
    titles.sort();
    assert_eq!(titles, ["作成", "提出"]);
    assert_eq!(result.candidates_added, 2);
    let again = dayloop::intake::minutes::ingest_file(&store, &file).unwrap();
    assert_eq!((again.actions, again.skipped, again.info), (0, 2, 1));
}

#[test]
fn recap_blocks_end_at_ordinary_headings_and_keep_numbered_work_and_inline_actions() {
    use dayloop::intake::minutes::{read_minutes, MinuteLine};
    let text = "Action items:\n1. 宿題を確認\n- 2027年度の予算\n共有: 参考\n## 備考\n- 雑談\n\
                共有事項\n- 不要\n決定事項\n* 合意\nNext steps\n連絡\nDiscussion\n続き\nアクション: 見直し";
    let tasks = read_minutes(text)
        .into_iter()
        .filter_map(|item| match item {
            MinuteLine::Action(title) => Some(title),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(tasks, ["宿題を確認", "2027年度の予算", "合意", "連絡", "見直し"]);
}

#[test]
fn concurrent_imports_share_one_candidate_per_document_action() {
    let home = Home::new();
    let store = home.store();
    let file = home.dir.join("並行取込.md");
    std::fs::write(&file, "TODO: 確認\nTODO: 提出").unwrap();
    let barrier = std::sync::Barrier::new(2);
    let reports = std::thread::scope(|s| {
        let import = |store: Store| {
            barrier.wait();
            dayloop::intake::minutes::ingest_file(&store, &file).unwrap()
        };
        let other = home.store();
        let handle = s.spawn(move || import(other));
        let report = import(store);
        [report, handle.join().unwrap()]
    });
    assert_eq!(reports.iter().map(|r| r.actions).sum::<usize>(), 2);
    assert_eq!(reports.iter().map(|r| r.skipped).sum::<usize>(), 2);
    assert_eq!(home.store().open_candidates().unwrap().len(), 2);
}
