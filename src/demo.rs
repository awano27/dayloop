//! An explicitly launched, synthetic local session. Never touch the normal
//! data directory, even when the user already has a configured instance.
use crate::{
    commitment, dashboard,
    model::{Event, State},
    paths,
    store::Store,
    util,
};
use anyhow::Result;
use chrono::{Duration, Local};
use serde_json::json;

pub fn active() -> bool {
    paths::data_dir().join(".demo").is_file()
}

pub fn run(no_open: bool) -> Result<()> {
    // This entrypoint is reached before starting any threads or opening the store.
    let dir = std::env::temp_dir().join(format!("dayloop-demo-{}", ulid::Ulid::new()));
    std::fs::create_dir(&dir)?;
    std::env::set_var("DAYLOOP_HOME", &dir);
    std::fs::write(dir.join(".demo"), "Dayloop sample data")?;
    let store = Store::open()?;
    seed(&store)?;
    dashboard::run(&store, no_open)
}

fn seed(store: &Store) -> Result<()> {
    let date = util::today();
    let now = Local::now();
    let work = |name: &str, minutes: i64, due: Option<&str>| {
        store.add_task(name, due, Some(minutes), "manual", None, Some(&date))
    };
    work("仕様書の変更点をレビューする", 30, Some(&date))?;
    work("新機能の実装を進める", 90, None)?;
    work("週次報告をまとめる", 30, None)?;
    let waiting = work("見積書を確認する", 20, None)?;
    let done = work("朝会で進捗を共有する", 15, None)?;
    store.transition(&done.id, State::Done, None, None)?;
    store.add_candidate("リリース前の動作確認を依頼されました", "sample", None)?;
    store.add_candidate("来週の打ち合わせ資料を準備する", "sample", None)?;
    commitment::dispatch(
        store,
        "commitment_register",
        &json!({
            "op_id":"sample-wait","request":"見積書の回答","counterparty":"サンプル商事",
            "source":"manual","next_check":(now+Duration::minutes(45)).to_rfc3339(),
            "evidence":"デモ用の依頼","blocked_task_ids":[waiting.id],"related_task_ids":[waiting.id]
        }),
    )?;
    store.upsert_events(
        &date,
        vec![Event {
            entry_id: "sample".into(),
            date: date.clone(),
            start: "14:00".into(),
            end: "14:45".into(),
            subject: "プロジェクト定例".into(),
            location: Some("会議室 A".into()),
            organizer: None,
            is_organizer: false,
            source: "sample".into(),
            synced_at: util::now(),
        }],
    )?;
    Ok(())
}
