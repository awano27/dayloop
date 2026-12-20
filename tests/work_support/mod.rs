//! Each integration binary has its own gate for the process-scoped home.
#![allow(dead_code)]
use chrono::{Local, TimeZone};
use dayloop::{store::Store, tools};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};

static LOCK: Mutex<()> = Mutex::new(());
pub const DAY: &str = "2099-01-05"; // Monday
pub struct Home {
    _guard: MutexGuard<'static, ()>,
    previous: Option<OsString>,
    pub path: PathBuf,
}
impl Home {
    pub fn new() -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("dayloop-work-{}", uid()));
        std::fs::create_dir(&path).unwrap();
        let previous = std::env::var_os("DAYLOOP_HOME");
        std::env::set_var("DAYLOOP_HOME", &path);
        Home {
            _guard: guard,
            previous,
            path,
        }
    }
    pub fn open(&self) -> Store {
        Store::open().unwrap()
    }
    pub fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.path.join("dayloop.db")).unwrap()
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        if let Some(p) = &self.previous {
            std::env::set_var("DAYLOOP_HOME", p)
        } else {
            std::env::remove_var("DAYLOOP_HOME")
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
pub fn uid() -> String {
    ulid::Ulid::new().to_string()
}
pub fn at(day: &str, time: &str) -> String {
    let local =
        chrono::NaiveDateTime::parse_from_str(&format!("{day} {time}"), "%Y-%m-%d %H:%M").unwrap();
    Local
        .from_local_datetime(&local)
        .single()
        .unwrap()
        .to_rfc3339()
}
pub fn call(s: &Store, action: &str, v: Value) -> Value {
    let result = tools::dispatch(s, action, &v);
    assert!(result.get("error").is_none(), "{action} {v}: {result}");
    result
}
pub fn confirmed(mut v: Value) -> Value {
    v["op_id"] = json!(uid());
    v["confirmed"] = json!(true);
    v
}
pub fn write(s: &Store, action: &str, v: Value) -> Value {
    call(s, action, confirmed(v))
}
pub fn reject(s: &Store, action: &str, v: Value) {
    let result = tools::dispatch(s, action, &v);
    assert!(
        result["error"].is_string(),
        "{action} unexpectedly succeeded: {result}"
    );
}
pub fn day(s: &Store, date: &str, start: &str, end: &str, busy: Value) -> Value {
    let r = call(s, "work_calendar", json!({"date":date}));
    write(
        s,
        "work_day",
        json!({"date":date,"expected_revision":r["revision"],"start":start,"end":end,"off":false,"busy":busy}),
    )
}
pub fn task(s: &Store, label: &str, min: i64, date: &str) -> String {
    s.add_task(
        label,
        None,
        (min > 0).then_some(min),
        "manual",
        None,
        Some(date),
    )
    .unwrap()
    .id
}
pub fn delivery(s: &Store, ids: &[&str], deadline: &str, buffer: i64, continuous: bool) -> Value {
    write(s,"work_delivery",json!({"expected_revision":0,"recipient":"A社","artifact":"提案書",
        "deadline":deadline,"source":"manual","evidence":"定例で確認","buffer_min":buffer,"continuous":continuous,
        "task_ids":ids,"commitment_ids":[]}))["delivery"].clone()
}
pub fn wait(s: &Store, id: &str, reply: Option<&str>) -> Value {
    let r = call(
        s,
        "commitment_register",
        json!({"op_id":uid(),"request":"金額と納期","counterparty":"仕入先",
        "source":"manual","next_check":at(DAY,"15:05"),"reply_due":reply,"evidence":"合意",
        "requirements":[{"name":"納期","task_ids":[id]}]}),
    );
    r["commitment"].clone()
}
pub fn meeting() -> Value {
    json!([{"start":"16:00","end":"16:30","subject":"打合せ"}])
}
