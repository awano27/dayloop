//! The dashboard only exposes an explicit subset of local dayloop actions.
//! Rendering a page must never trigger live intake, AI, or automatic decisions.
mod server;
pub use server::run;

use crate::{commitment, engine, privacy, reminders, store::Store, tools, util};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

fn snapshot(store: &Store) -> Result<Value> {
    let date = util::today();
    let mut view = store.read_snapshot(|| {
        let mut view = engine::today_view(store, &date)?;
        view["candidates"] = json!(store
            .open_candidates()?
            .iter()
            .map(engine::candidate_json)
            .collect::<Vec<_>>());
        view["backlog"] = json!(store.backlog()?);
        view["has_tasks"] = json!(store.has_tasks()?);
        view["revision"] = json!(store.plan_revision(&date)?);
        view["portfolio"] = crate::work::portfolio(store)?;
        view["calendar"] = crate::work::calendar::view(store, &date)?;
        view["timing"] = crate::work::timing::view(store)?;
        let links = commitment::blockers(store)?;
        view["blockers"] = json!(links);
        view["paused_until"] = json!(reminders::paused_until(store)?);
        Ok(view)
    })?;
    view["now"] = json!(util::now());
    view["planning_at"] = json!(crate::demo::planning_now().format("%Y-%m-%dT%H:%M:%S").to_string());
    view["privacy"] = json!(privacy::current());
    view["initialized"] = json!(privacy::initialized());
    view["demo"] = json!(crate::demo::active());
    view["endpoint"] = json!(privacy::configured_endpoint());
    view["notice"] = json!(privacy::DISCLOSURE);
    view["notify"] = json!(crate::config::load().notify.method);
    if !crate::demo::active() {
        view["mcp"] = json!({"mcpServers":{"dayloop":{
            "command":std::env::current_exe()?, "args":["mcp"],
            "env":{"DAYLOOP_HOME":crate::paths::data_dir()}
        }}});
    }
    Ok(view)
}

fn handle(store: &Store, action: &str, args: &Value) -> Result<Value> {
    match action {
        "snapshot" | "refresh" => snapshot(store),
        "permissions" => {
            if crate::demo::active() {
                bail!("デモ中は外部連携を変更できません");
            }
            if args["confirmed"] != true {
                bail!("送信先と送信範囲を確認してください");
            }
            let p: privacy::Permissions = serde_json::from_value(args["settings"].clone())?;
            p.save()?;
            Ok(json!({"saved":true}))
        }
        "history" => Ok(json!(privacy::history()?)),
        "reminder_status" => store.read_snapshot(||reminders::status(store,&crate::config::load().notify.method,chrono::Utc::now())),
        "reserve_reminder" => reminders::reserve(store,args,&crate::config::load().notify.method,chrono::Utc::now()),
        "sync" => {
            if crate::demo::active() {
                bail!("デモでは取込を実行できません");
            }
            if args["confirmed"] != true || args["permissions"] != json!(privacy::current()) {
                bail!("許可の内容が変わりました。取込元を再確認してください");
            }
            Ok(tools::dispatch(store, "sync_sources", &json!({})))
        }
        "snooze" => {
            let minutes = args["minutes"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("分数が必要です")?;
            if !args["id"].is_null() {
                bail!("再通知は依頼を開いて予約してください");
            }
            let until = reminders::snooze(store, None, minutes, chrono::Utc::now())?;
            Ok(json!({"until":until}))
        }
        "undo_entry" => crate::work::entry::undo(store, args["op_id"].as_str().context("登録を指定してください")?),
        "closure" => engine::close_view(store, &util::resolve_date(args["date"].as_str())?),
        "close" => {
            let date = util::resolve_date(args["date"].as_str())?;
            if date > util::today() || args["confirmed"] != true {
                bail!("終了する日を確認してください");
            }
            let status = store.close_day_with_journal(&date)?;
            engine::close_status_view(store, &date, &status)
        }
        "work_entry" | "work_portfolio" | "work_delivery" | "work_suggest" | "work_link" | "work_submit"
        | "work_delivery_check" | "work_carry_preview" | "work_carry"
        | "work_day" | "work_calendar"
        | "work_compare" | "work_accept" | "work_reply_record"
        | "work_brief" | "work_check"
        | "work_resumes" | "work_resume"
        | "work_forecast" | "work_advance" | "work_dependency" | "work_dependencies"
        | "work_report"
        | "work_timing" | "work_insights" | "work_clock" | "work_time_review" | "work_allowance"
        | "work_decisions" | "work_correct"
        | "work_jobs" | "work_job_draft" | "work_job_decide"
        | "learned_rules"
        | "edit_rule"
        | "review_decision"
        | "followup_draft"
        | "record_reply"
        | "parse_entry"
        | "confirm_plan"
        | "add_task"
        | "adjust_estimate"
        | "schedule_task"
        | "start_task"
        | "finish_task"
        | "reopen_task"
        | "set_not_done"
        | "carry_over"
        | "continue_waiting"
        | "drop_task"
        | "split_task"
        | "accept_candidate"
        | "reject_candidate"
        | "commitment_register"
        | "commitment_check"
        | "commitment_apply"
        | "commitment_history"
        | "retro_week"
        | "save_retro_note" => Ok(tools::dispatch(store, action, args)),
        _ => bail!("この画面では実行できない操作です"),
    }
}
