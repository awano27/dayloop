//! Exercise the real executable against closed, synthetic SQLite files. Pass the
//! home only to the child so these tests can also run concurrently.
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

const DB: &str = "dayloop.db";
const JOURNAL: &str = "days/2026-09-01.md";
const NOTE: &str = "# 2026-09-01\r\n\r\n確定後の手書きメモ\r\n";
const TASK: &str = "01KJKYSR2YFKA8QR32XBHE0AZZ";
const WAIT: &str = "01KJKYSR2YFKA8QR32XBHE0AYY";

struct Sample(PathBuf);

impl Sample {
    fn empty() -> Self {
        let path = std::env::temp_dir().join(format!("dayloop-migrate-{}", ulid::Ulid::new()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("days")).unwrap();
        Self(path)
    }

    fn legacy(version: i64) -> Self {
        let sample = Self::empty();
        fs::write(sample.0.join(JOURNAL), NOTE).unwrap();
        let db = sample.db();
        db.execute_batch(
            "CREATE TABLE days(date TEXT PRIMARY KEY,plan_confirmed_at TEXT,closed_at TEXT,retro_note TEXT);
             INSERT INTO days VALUES('2026-09-01',NULL,'2026-09-01T18:00:00+09:00','当時の記録');
             CREATE TABLE tasks(
               id TEXT PRIMARY KEY,title TEXT NOT NULL,source TEXT NOT NULL,source_ref TEXT,
               due TEXT,estimate_min INTEGER,plan_date TEXT,state TEXT NOT NULL,state_reason TEXT,
               carried_count INTEGER NOT NULL,evidence TEXT,created_at TEXT NOT NULL,closed_at TEXT);",
        ).unwrap();
        db.execute(
            "INSERT INTO tasks VALUES(?1,'提案書を作成','manual','提案-原本','2099-01-05',45,
             NULL,'backlog',NULL,2,NULL,'2026-09-01T15:00:00+09:00',NULL)",
            [TASK],
        )
        .unwrap();
        if version >= 2 {
            db.execute_batch(
                "ALTER TABLE tasks ADD COLUMN carried_from TEXT;
                 ALTER TABLE tasks ADD COLUMN proposed_state TEXT;
                 ALTER TABLE tasks ADD COLUMN proposed_reason_code TEXT;
                 ALTER TABLE tasks ADD COLUMN proposal_confidence REAL;
                 ALTER TABLE tasks ADD COLUMN state_note TEXT;
                 ALTER TABLE tasks ADD COLUMN decided_by TEXT;
                 CREATE TABLE commitments(id TEXT PRIMARY KEY,revision INTEGER NOT NULL,
                   status TEXT NOT NULL,next_check TEXT,data TEXT NOT NULL);",
            )
            .unwrap();
            db.execute(
                "INSERT INTO commitments VALUES(?1,4,'waiting',?2,?3)",
                params![
                    WAIT,
                    promise()["next_check"].as_str(),
                    promise().to_string()
                ],
            )
            .unwrap();
        }
        db.pragma_update(None, "user_version", version).unwrap();
        sample
    }

    fn db(&self) -> Connection {
        Connection::open(self.0.join(DB)).unwrap()
    }

    // The original file has no open connections or uncheckpointed WAL. A live
    // ledger must be backed up as a consistent set, never just its main file.
    fn copy_closed(&self) -> Self {
        assert!(!self.0.join("dayloop.db-wal").exists());
        let destination = Self::empty();
        for name in [DB, JOURNAL] {
            fs::copy(self.0.join(name), destination.0.join(name)).unwrap();
        }
        destination
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dayloop"));
        command
            .current_dir(&self.0)
            .env_clear()
            .env("DAYLOOP_HOME", &self.0)
            .env("PATH", "");
        for name in ["SystemRoot", "WINDIR", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.args(args).output().unwrap()
    }

    fn success(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn verify_original(&self, version: i64, has_wait: bool) {
        assert_eq!(fs::read(self.0.join(JOURNAL)).unwrap(), NOTE.as_bytes());
        let db = self.db();
        let number = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(number("PRAGMA user_version"), version);
        assert_eq!(number("SELECT COUNT(*) FROM tasks"), 1);
        assert_eq!(
            number(
                "SELECT COUNT(*) FROM days WHERE date='2026-09-01'
                    AND closed_at='2026-09-01T18:00:00+09:00' AND retro_note='当時の記録'"
            ),
            1
        );
        assert_eq!(
            number(
                "SELECT COUNT(*) FROM tasks WHERE title='提案書を作成' AND source_ref='提案-原本'
                    AND estimate_min=45 AND carried_count=2 AND state='backlog'"
            ),
            1
        );
        if has_wait {
            let raw: String = db
                .query_row(
                    "SELECT data FROM commitments WHERE id=?1 AND revision=4",
                    [WAIT],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(raw, promise().to_string());
        }
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn promise() -> Value {
    json!({"id":WAIT,"revision":4,"status":"waiting","request":"納期","counterparty":"調達部",
        "source":"manual","evidence":"依頼の控え","related_task_roots":[TASK],"blocked_task_roots":[TASK],
        "next_check":"2099-01-05T05:00:00.000000000Z","created_at":"2026-09-01T03:00:00.000000000Z"})
}

#[test]
fn older_task_schemas_upgrade_in_place_and_reopen_without_duplicates() {
    for version in [0, 1] {
        let old = Sample::legacy(version);
        for _ in 0..2 {
            let view = old.success(&["work", "portfolio"]);
            assert_eq!(view["tasks"][0]["id"], TASK);
            assert!(view["tasks"][0]["carried_from"].is_null());
            old.verify_original(3, false);
        }
    }
}

#[test]
fn migrated_promises_and_new_operations_survive_reopen_and_backup_restores_separately() {
    let old = Sample::legacy(2);
    let backup = old.copy_closed();
    let original_file = fs::read(backup.0.join(DB)).unwrap();
    let draft = json!({"op_id":"create-once","expected_revision":0,"confirmed":true,
        "recipient":"A社","artifact":"提案書","deadline":"2099-01-05T17:00:00+09:00",
        "source":"manual","evidence":"確定済み","task_ids":[TASK],"commitment_ids":[WAIT]})
    .to_string();
    let args = ["work", "delivery", "--json", &draft];
    let first = old.success(&args);
    assert_eq!(first["delivery"]["revision"], 1);
    assert_eq!(old.success(&args), first);
    let view = old.success(&["work", "portfolio"]);
    assert_eq!(view["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(view["deliveries"][0]["lineage_ids"], json!([TASK]));
    assert_eq!(
        old.success(&["commitment", "list"])["commitments"][0]["blocked_task_ids"],
        json!([TASK])
    );
    old.verify_original(3, true);

    let restored = backup.copy_closed();
    restored.verify_original(2, true);
    assert_eq!(
        restored.success(&["work", "portfolio"])["deliveries"],
        json!([])
    );
    restored.verify_original(3, true);
    assert!(fs::read(backup.0.join(DB)).unwrap() == original_file);
    backup.verify_original(2, true);
    assert_eq!(
        old.success(&["work", "portfolio"])["deliveries"],
        view["deliveries"]
    );
}

#[test]
fn late_schema_failure_rolls_back_column_additions_history_tables_and_version() {
    let old = Sample::legacy(1);
    // Force SQLite to fail at CREATE TABLE work_operations, after the task
    // column additions and the new history table and triggers.
    old.db()
        .execute_batch("CREATE INDEX work_operations ON tasks(id);")
        .unwrap();
    let before = fs::read(old.0.join(DB)).unwrap();
    let output = old.run(&["work", "portfolio"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("work_operations"),
        "{output:?}"
    );
    assert!(fs::read(old.0.join(DB)).unwrap() == before);
    old.verify_original(1, false);
    let db = old.db();
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT COUNT(*) FROM pragma_table_info('tasks') WHERE name='carried_from'"),
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN
               ('work_records','work_changes','commitments','work_history_immutable')"
        ),
        0
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='work_operations'"),
        1
    );
}

#[test]
fn unknown_newer_ledger_is_never_downgraded() {
    let newer = Sample::legacy(100);
    let before = fs::read(newer.0.join(DB)).unwrap();
    let output = newer.run(&["work", "portfolio"]);
    assert!(!output.status.success());
    assert!(fs::read(newer.0.join(DB)).unwrap() == before);
    newer.verify_original(100, true);
    let created: bool = newer
        .db()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='work_records')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!created);
}
