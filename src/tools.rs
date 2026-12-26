//! MCP tool implementations. Transport-agnostic: take JSON args, return JSON.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::engine;
use crate::markdown;
use crate::model::State;
use crate::store::{CarryBlocked, Store};
use crate::util::{next_workday, parse_date, resolve_date};

pub fn list() -> Vec<Value> {
    let mut tools = vec![
        tool("learned_rules","有効な判断・過去の判断・直近100件の適用記録・指定週の評価。",obj(&[("date",str_date())],&[])),
        tool("edit_rule","本人の確認後、表示したルールだけを変更する。ask は毎回確認。",obj(&[
            ("edge_id",str_id()),("choice",schema("string","options から選択")),("support",schema("integer","表示時の support")),
            ("reason",schema("string","変更理由")),("confirmed",schema("boolean","本人による確認"))],
            &["edge_id","choice","support","reason","confirmed"])),
        tool("review_decision","適用済みの自動判断の正誤を本人が評価。",obj(&[
            ("activity_id",str_id()),("correct",schema("boolean","正しい場合 true")),("confirmed",schema("boolean","本人による確認"))],
            &["activity_id","correct","confirmed"])),
        tool("followup_draft", "相手待ちの催促文をローカルで作成。送信しない。", obj(&[("commitment_id",str_id())],&["commitment_id"])),
        tool("record_reply", "本人が確認した返答を記録。関連タスクは完了しない。",obj(&[
            ("commitment_id",str_id()),("op_id",schema("string","操作ID。再試行は同じ値")),
            ("expected_revision",schema("integer","表示された版番号")),("occurred_at",schema("string","返答を確認した時刻 RFC3339")),
            ("evidence",schema("string","返答を確認した根拠")),("confirmed",schema("boolean","本人の確認")),
            ("received_items",json!({"type":"array","items":{"type":"string"},"description":"今回受け取った項目名だけ。項目ごとの依頼では必須"}))
        ], &["commitment_id","op_id","expected_revision","occurred_at","evidence","confirmed"])),
        tool("adjust_estimate","未確定の仕事の残り時間を変更。現在の状態と見積を照合する。",obj(&[
            ("id",str_id()),("estimate_min",schema("integer","残りの分数。1分以上")),
            ("previous_min",schema("integer","表示時の見積。未見積なら省略")),
            ("state",schema("string","表示時の状態"))],&["id","estimate_min","state"])),
        tool("replan", "残りの空き枠に合わせ、作業可能な時刻と要調整の仕事を提案。台帳は変更しない。", obj(&[("date",str_date())],&[])),
        tool("parse_entry", "短い日本語から仕事または相手待ちを下書き。保存せず、本人の確認後に add_task または commitment_register を使う。", obj(&[("text",schema("string","明日までに報告 30分 など"))],&["text"])),
        tool("get_today", "今日（または指定日）のタスクと Day の状態、未処理候補数、未クローズの過去日を返す。会話の最初に呼ぶ。", obj(&[("date", str_date())], &[])),
        tool("plan_day", "朝に呼ぶ。未クローズ日・候補・未計画・今日の予定と questions を返す。本人に1問ずつ聞き、options の tool と needs で反映してから confirm_plan する。", obj(&[("date", str_date())], &[])),
        tool("confirm_plan", "plan_day の確認事項に回答したあと、最後の確定質問の plan_revision と日付で計画を確定する。未回答や表示後の変更があれば再表示を要求する。", obj(&[("date", str_date()), ("plan_revision", schema("string", "plan_day の確定質問が返した表示内容の版"))], &["plan_revision"])),
        tool("add_task", "タスクを追加する。backlog=true なら未計画、そうでなければ date（省略時は今日）の予定になる。", obj(&[("title", schema("string", "タスク名")), ("due", schema("string", "期限 YYYY-MM-DD")), ("requested_at",schema("string","回答希望（現地 YYYY-MM-DDTHH:MM）")), ("estimate_min", schema("integer", "見積（分）")), ("date", str_date()), ("backlog", schema("boolean", "未計画に入れる"))], &["title"])),
        tool("schedule_task", "未計画のタスクを指定日の予定に入れる。plan_day の backlog 質問への回答。", obj(&[("id", str_id()), ("date", schema("string", "予定日 YYYY-MM-DD"))], &["id", "date"])),
        tool("start_task", "タスクを進行中にする。未計画なら date（省略時は今日）の予定に入れてから着手する。", obj(&[("id", str_id()), ("date", str_date()), ("expected_plan_date",schema("string","登録直後の着手用。今日の予定のままか照合"))], &["id"])),
        tool("finish_task", "タスクを完了にする。close_day の「完了」回答。", obj(&[("id", str_id()), ("evidence", schema("string", "完了の根拠（PR URL など）"))], &["id"])),
        tool("continue_waiting", "本人確認後、相手待ちを日誌に記録して未計画に戻す。持ち越し回数は変えない。", obj(&[
            ("id", str_id()), ("expected_links", json!({"type":"array","items":{"type":"object"},"description":"質問にある待ち相手と版番号の一覧をそのまま返す"})),
            ("confirmed", schema("boolean","本人の確認"))], &["id","expected_links","confirmed"])),
        tool("reopen_task", "誤って完了にしたタスクを、完了前の状態（予定・進行中・未計画）に戻す。日誌の確定後と提出済みの仕事は戻せない。本人の訂正にだけ使う。", obj(&[("id", str_id())], &["id"])),
        tool("set_not_done", "タスクを未完了にする。reason は空にできない。", obj(&[("id", str_id()), ("reason", schema("string", "未完了の理由"))], &["id", "reason"])),
        tool("carry_over", "移動先省略時は元の日より後、かつ今日以降の最初の勤務日。3回持ち越し済みなら error=carry_blocked と question を返す。期限を変更するときは reschedule_due を付ける。", obj(&[("id", str_id()), ("reason", schema("string", "持ち越し理由")), ("to", schema("string", "持ち越し先 YYYY-MM-DD")), ("reschedule_due", schema("string", "新しい期限。付けると持ち越し回数をリセット"))], &["id", "reason"])),
        tool("drop_task", "タスクを取り下げる。reason は空にできない。", obj(&[("id", str_id()), ("reason", schema("string", "取り下げ理由"))], &["id", "reason"])),
        tool("split_task", "タスクを2つ以上に分割する。元は取り下げ、titles が to（省略時は次の営業日）の予定になる。持ち越し上限の解消に使う。", obj(&[("id", str_id()), ("titles", json!({"type":"array","items":{"type":"string"},"description":"分割後のタイトル（2つ以上）"})), ("reason", schema("string", "分割理由")), ("to", schema("string", "分割先 YYYY-MM-DD"))], &["id", "titles", "reason"])),
        tool("check_in", "昼に呼ぶ。進行中・未着手と questions を返す。本人に1問ずつ聞き、options の tool と needs で反映する。", obj(&[("date", str_date())], &[])),
        tool("close_day", "夕方に呼ぶ。closed は既に閉じた事実、pending_count と questions は現在の未回答。閉じた後の確認も消さない。本人に1問ずつ聞き、options の tool と needs で回答して再実行する。", obj(&[("date", str_date())], &[])),
        tool("retro_week", "週の集計・前週比・次の提案・メモ・日別と持ち越し上限の質問を返す。", obj(&[("date", str_date())], &[])),
        tool("save_retro_note", "本人が確認した振り返りメモを保存。古い内容での上書きを防ぐ。",obj(&[
            ("date",str_date()),("note",schema("string","今週のメモ")),("previous_note",schema("string","元のメモ。未登録なら省略")),
            ("confirmed",schema("boolean","本人による確認"))],&["date","note","confirmed"])),
        tool("list_candidates", "採用/却下待ちの候補を返す。age_days と stale（7日以上）付き。", obj(&[], &[])),
        tool("add_candidate", "候補箱に追加する。同じ source_ref が既にあるか却下済みなら skipped を返す。", obj(&[("title", schema("string", "候補のタイトル")), ("source", schema("string", "teams / outlook / meeting / alert / manual")), ("source_ref", schema("string", "元メッセージ等への参照"))], &["title", "source"])),
        tool("accept_candidate", "候補をタスクにする。backlog=true なら未計画、そうでなければ date（省略時は今日）の予定。", obj(&[("id", str_id()), ("date", str_date()), ("backlog", schema("boolean", "未計画に入れる"))], &["id"])),
        tool("reject_candidate", "候補を却下する。同じ source_ref は再提示されない。", obj(&[("id", str_id())], &["id"])),
        tool("export_markdown", "指定日の Markdown を書き出し、パスを返す。", obj(&[("date", str_date())], &[])),
        tool("import_markdown", "指定日の Markdown の手編集を取り込む。[x] は完了、新しい - [ ] は追加。", obj(&[("date", str_date())], &[])),
        tool("sync_sources", "有効な取り込みアダプタを実行する。Outlook が無い環境でも部分失敗を返し、isError にはしない。", obj(&[], &[])),
        tool(
            "prefer_order",
            "同順位の2件について、先にやるタイトルを覚える。",
            obj(
                &[
                    ("first", schema("string", "先にやるタイトル")),
                    ("second", schema("string", "あとでやるタイトル")),
                ],
                &["first", "second"],
            ),
        ),
    ];
    tools.extend(commitment_tools());
    tools.extend(crate::work::specs());
    tools
}

fn commitment_tools() -> Vec<Value> {
    let text = |description: &str| schema("string", description);
    let requirements = || json!({"type":"array","items":{"type":"object","required":["name","task_ids"],
        "properties":{"name":{"type":"string"},"task_ids":{"type":"array","items":{"type":"string"}}}},"description":"必要な回答の項目名と回答まで待つ仕事の完全ID"});
    let received = || json!({"type":"array","items":{"type":"string"},"description":"本人が今回確認した項目名"});
    let ids = || json!({"type":"array","items":{"type":"string"},"description":"完全なタスクID。件名では照合しない"});
    let mut tools = Vec::new();
    for (name, description, props, required) in [
        ("commitment_register", "依頼と相手待ちを台帳へ登録。日を閉じても残り、タスクは完了にしない。", vec![
            ("op_id", text("操作の一意ID。同じ内容の再実行に再利用")), ("request", text("依頼内容")), ("counterparty", text("待ち相手")),
            ("reply_due", text("返答期限 RFC3339")), ("next_check", text("次の確認日時 RFC3339")), ("source", text("情報元")),
            ("source_ref", text("元情報の参照")), ("evidence", text("登録の根拠")), ("related_task_ids", ids()), ("blocked_task_ids", ids()), ("requirements",requirements())
        ], vec!["op_id","request","counterparty","next_check","source","evidence"]),
        ("commitment_list", "未決着を含む約束と同期状況。取得失敗は返答なしを意味しない。", vec![("at",text("確認時点 RFC3339。省略時は現在"))],vec![]),
        ("commitment_ingest", "新規依頼・追加情報・期限変更・取消・返答を提案として保存。確定しない。件名だけで統合しない。",vec![
            ("source",text("情報元")),("external_id",text("情報元内のイベント一意ID")),("kind",json!({"type":"string","enum":["new_request","additional_info","deadline_change","cancellation","reply"]})),
            ("occurred_at",text("元情報の発生日時 RFC3339")),("commitment_id",text("対応する約束の完全ID。不明時は省略し候補を本人に確認")),
            ("request",text("依頼内容")),("counterparty",text("待ち相手")),("reply_due",text("新しい返答期限 RFC3339")),("next_check",text("新しい確認日時 RFC3339")),
            ("source_ref",text("元情報の参照")),("evidence",text("変更等の根拠")),("related_task_ids",ids()),("blocked_task_ids",ids())
        ],vec!["source","external_id","kind","occurred_at","evidence"]),
        ("commitment_apply", "本人が確認した変更だけ確定。画面提示後に版が変わったら再読込。古い変更は上書き不可。",vec![
            ("op_id",text("操作の一意ID")),("update_id",text("変更提案の完全ID")),("commitment_id",text("本人が選んだ約束の完全ID")),
            ("expected_revision",schema("integer","提示時の版番号。新規は0")),("confirmed",schema("boolean","本人の明示確認後だけtrue。無回答では送らない")),
            ("action",json!({"type":"string","enum":["apply","reject"]})),("evidence",text("却下の根拠")),("received_items",received())
        ],vec!["op_id","update_id","expected_revision","confirmed"]),
        ("commitment_check", "本人の確認で次回確認、返答後の作業リンク、決着を記録。返答だけでタスク完了にしない。",vec![
            ("op_id",text("操作の一意ID")),("commitment_id",text("約束の完全ID")),("expected_revision",schema("integer","提示時の版番号")),
            ("confirmed",schema("boolean","本人の明示確認後だけtrue")),("action",json!({"type":"string","enum":["defer","acknowledge","settle","requirements","cancel"]})),
            ("requirements",requirements()),("confirm_release",schema("boolean","未回答の項目や待ちの解除を本人が確認")),
            ("reply_due",json!({"type":["string","null"],"description":"相手が約束した返答期限 RFC3339。defer で変更。null は未定に戻す"})),
            ("evidence",text("確認・決着の根拠")),("next_check",text("次の確認日時 RFC3339")),("next_task_id",text("別途本人が登録した次の自分の作業の完全ID"))
        ],vec!["op_id","commitment_id","expected_revision","confirmed","action","evidence"]),
        ("commitment_history", "変更前後・根拠・提案・判断の履歴。閉じた日のタスク履歴を書き換えない。",vec![("commitment_id",text("約束の完全ID"))],vec!["commitment_id"]),
        ("commitment_sync", "取込の成功・部分取得・失敗・利用不可を保存。変更なしや返答なしを推測しない。",vec![
            ("op_id",text("同期操作の一意ID")),("source",text("情報元")),("status",json!({"type":"string","enum":["success","partial","failed","unavailable"]})),
            ("at",text("取得時刻 RFC3339")),("evidence",text("件数、取得範囲または失敗の根拠"))
        ],vec!["op_id","source","status","at","evidence"]),
    ] {
        let mut input = obj(&props, &required);
        input["additionalProperties"] = json!(false);
        tools.push(tool(name, description, input));
    }
    tools
}

pub fn dispatch(store: &Store, name: &str, args: &Value) -> Value {
    match call(store, name, args) {
        Ok(v) => v,
        Err(e) => {
            if let Some(cb) = e.downcast_ref::<CarryBlocked>() {
                let question = match crate::work::jobs::active(store) {
                    Ok(jobs) if jobs.contains_key(&cb.task.id) => engine::Question::job_pending(&cb.task),
                    Ok(_) => engine::Question::carry_blocked(&cb.task),
                    Err(err) => return json!({"error":err.to_string()}),
                };
                return json!({
                    "error": "carry_blocked",
                    "question": question,
                });
            }
            json!({ "error": e.to_string() })
        }
    }
}

fn call(store: &Store, name: &str, args: &Value) -> Result<Value> {
    if name.starts_with("work_") {
        return crate::work::dispatch(store, name, args);
    }
    if name.starts_with("commitment_") {
        return crate::commitment::dispatch(store, name, args);
    }
    match name {
        "learned_rules" => crate::learning::view(store, &date_arg(args)?),
        "edit_rule" => crate::learning::edit(store, args),
        "review_decision" => crate::learning::review(store, args),
        "followup_draft" => crate::followup::draft(store, &req_str(args, "commitment_id")?),
        "record_reply" => crate::followup::record_reply(store, args),
        "parse_entry" => crate::quick::parse(&req_str(args, "text")?, crate::demo::planning_instant()?.with_timezone(&chrono::Local)),
        "get_today" => engine::today_view(store, &date_arg(args)?),
        "replan" => Ok(serde_json::to_value(crate::capacity::plan(
            store,
            &date_arg(args)?,
        )?)?),
        "adjust_estimate" => {
            let t = store.adjust_estimate(
                &req_str(args, "id")?,
                opt_i64(args, "estimate_min").ok_or_else(|| anyhow!("分数を指定してください"))?,
                opt_i64(args, "previous_min"),
                &req_str(args, "state")?,
            )?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "plan_day" => {
            let d = date_arg(args)?;
            observe_first(store, &d)?;
            crate::graph::apply_known_candidates(store, &d)?;
            crate::graph::apply_known_tasks(store, &d)?;
            crate::jev::grow_if_configured(store, &d)?;
            engine::plan_view(store, &d)
        }
        "confirm_plan" => {
            let d = date_arg(args)?;
            store.confirm_plan(&d, opt_str(args, "plan_revision").as_deref())?;
            markdown::export_if_open(store, &d)?;
            let day = store.get_day(&d)?;
            Ok(json!({ "plan_confirmed_at": day.and_then(|x| x.plan_confirmed_at) }))
        }
        "add_task" => {
            let title = req_str(args, "title")?;
            if let Some(d) = opt_str(args, "due") {
                parse_date(&d)?;
            }
            let backlog = opt_bool(args, "backlog");
            let plan = if backlog { None } else { Some(date_arg(args)?) };
            let t = store.write_atomic(|| {
                let t = store.add_task(
                &title,
                opt_str(args, "due").as_deref(),
                opt_i64(args, "estimate_min"),
                "manual",
                None,
                plan.as_deref(),
                )?;
                crate::work::entry::remember(store, &t.id, opt_str(args, "requested_at").as_deref())?;
                Ok(t)
            })?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "schedule_task" => {
            let id = req_str(args, "id")?;
            let date = req_str(args, "date")?;
            parse_date(&date)?;
            let t = store.schedule(&id, &date)?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "start_task" => {
            let id = req_str(args, "id")?;
            let t = if let Some(expected) = opt_str(args, "expected_plan_date") {
                store.write_atomic(|| {
                    let current = store.get_task(&id)?;
                    if expected != crate::util::today()
                        || current.plan_date.as_deref() != Some(&expected)
                        || current.state != crate::model::State::Planned
                    {
                        anyhow::bail!("仕事の状態か予定日が変わりました。今日の予定を確認してください。");
                    }
                    if crate::work::calendar::view(store, &expected)?["off"] == true {
                        anyhow::bail!("今日は休業日です。勤務枠を確認してください。");
                    }
                    store.start(&id, None)
                })?
            } else {
                store.start(&id,opt_str(args,"date").as_deref())?
            };
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "continue_waiting" => {
            if !opt_bool(args, "confirmed") {
                anyhow::bail!("本人の確認が必要です");
            }
            let t = store.get_task(&req_str(args, "id")?)?;
            let links = args["expected_links"]
                .as_array()
                .ok_or_else(|| anyhow!("expected_links が必要です"))?;
            let child = store.continue_waiting(&t.id, links)?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(child)?)
        }
        "finish_task" => {
            let id = req_str(args, "id")?;
            let t =
                store.transition(&id, State::Done, None, opt_str(args, "evidence").as_deref())?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "reopen_task" => {
            let t = store.reopen(&req_str(args, "id")?)?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "set_not_done" => {
            let id = req_str(args, "id")?;
            let reason = req_str(args, "reason")?;
            if reason.trim().is_empty() {
                anyhow::bail!("未完了には理由が必須です");
            }
            let t = store.transition(&id, State::NotDone, Some(&reason), None)?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "carry_over" => {
            let id = req_str(args, "id")?;
            let reason = req_str(args, "reason")?;
            let old = store.get_task(&id)?;
            let base = old.plan_date.clone().unwrap_or_else(crate::util::today);
            let to = match opt_str(args, "to") {
                Some(t) => {
                    parse_date(&t)?;
                    t
                }
                None => crate::work::carry::default_target(store, &base)?,
            };
            if let Some(r) = opt_str(args, "reschedule_due") {
                parse_date(&r)?;
            }
            let t = store.carry_over(
                &old.id,
                &reason,
                &to,
                opt_str(args, "reschedule_due").as_deref(),
            )?;
            export_task(store, &old)?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "drop_task" => {
            let id = req_str(args, "id")?;
            let reason = req_str(args, "reason")?;
            if reason.trim().is_empty() {
                anyhow::bail!("取り下げには理由が必須です");
            }
            let t = store.transition(&id, State::Dropped, Some(&reason), None)?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "split_task" => {
            let id = req_str(args, "id")?;
            let reason = req_str(args, "reason")?;
            let titles = args
                .get("titles")
                .and_then(|v| v.as_array())
                .ok_or_else(|| anyhow!("titles が必要です"))?
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>();
            let old = store.get_task(&id)?;
            let base = old.plan_date.clone().unwrap_or_else(crate::util::today);
            let to = match opt_str(args, "to") {
                Some(t) => {
                    parse_date(&t)?;
                    t
                }
                None => next_workday(&base)?,
            };
            let news = store.split(&old.id, &titles, &reason, &to)?;
            export_task(store, &old)?;
            markdown::export_if_open(store, &to)?;
            Ok(serde_json::to_value(news)?)
        }
        "check_in" => {
            let d = date_arg(args)?;
            observe_first(store, &d)?;
            crate::graph::apply_known_tasks(store, &d)?;
            crate::jev::grow_if_configured(store, &d)?;
            engine::check_view(store, &d)
        }
        "close_day" => {
            let d = date_arg(args)?;
            observe_first(store, &d)?;
            crate::graph::apply_known_tasks(store, &d)?;
            crate::jev::grow_if_configured(store, &d)?;
            let status = store.close_day_with_journal(&d)?;
            engine::close_status_view(store, &d, &status)
        }
        "retro_week" => engine::retro_view(store, &date_arg(args)?),
        "save_retro_note" => crate::weekly::save_note(store,args),
        "list_candidates" => {
            let cands = store.open_candidates()?;
            Ok(json!(cands
                .iter()
                .map(engine::candidate_json)
                .collect::<Vec<_>>()))
        }
        "add_candidate" => {
            let title = req_str(args, "title")?;
            let source = req_str(args, "source")?;
            match store.add_candidate(&title, &source, opt_str(args, "source_ref").as_deref())? {
                Some(c) => Ok(engine::candidate_json(&c)),
                None => Ok(json!({ "skipped": "duplicate_or_rejected" })),
            }
        }
        "accept_candidate" => {
            let id = req_str(args, "id")?;
            let backlog = opt_bool(args, "backlog");
            let plan = if backlog { None } else { Some(date_arg(args)?) };
            let t = store.accept_candidate(&id, plan.as_deref())?;
            export_task(store, &t)?;
            Ok(serde_json::to_value(t)?)
        }
        "reject_candidate" => {
            let id = req_str(args, "id")?;
            store.reject_candidate(&id)?;
            Ok(json!({ "ok": true }))
        }
        "export_markdown" => {
            let d = date_arg(args)?;
            let p = markdown::export(store, &d)?;
            Ok(json!({ "path": p.to_string_lossy() }))
        }
        "import_markdown" => {
            let d = date_arg(args)?;
            let r = markdown::import(store, &d)?;
            markdown::export_if_open(store, &d)?;
            Ok(json!({ "completed": r.completed, "added": r.added }))
        }
        "sync_sources" => {
            let cfg = crate::config::load();
            Ok(crate::intake::sync_all_json(store, &cfg))
        }
        "prefer_order" => {
            let first = req_str(args, "first")?;
            let second = req_str(args, "second")?;
            crate::graph::record_order(store, &first, &second)?;
            Ok(json!({ "first": first, "second": second }))
        }
        _ => anyhow::bail!("unknown tool: {name}"),
    }
}

fn observe_first(store: &Store, date: &str) -> Result<()> {
    let cfg = crate::config::load();
    let map = crate::observe::load_map(&cfg.observe)?;
    crate::observe::apply_day(store, date, &map, chrono::Utc::now())?;
    Ok(())
}

fn export_task(store: &Store, t: &crate::model::Task) -> Result<()> {
    if let Some(d) = &t.plan_date {
        markdown::export_if_open(store, d)?;
    }
    Ok(())
}

fn date_arg(args: &Value) -> Result<String> {
    resolve_date(opt_str(args, "date").as_deref())
}

fn req_str(args: &Value, k: &str) -> Result<String> {
    opt_str(args, k).ok_or_else(|| anyhow!("{k} が必要です"))
}

fn opt_str(args: &Value, k: &str) -> Option<String> {
    args.get(k)
        .and_then(|v| {
            if v.is_null() {
                None
            } else {
                v.as_str().map(|s| s.to_string())
            }
        })
        .filter(|s| !s.is_empty())
}

fn opt_i64(args: &Value, k: &str) -> Option<i64> {
    args.get(k)
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
}

fn opt_bool(args: &Value, k: &str) -> bool {
    args.get(k)
        .and_then(|v| {
            v.as_bool()
                .or_else(|| v.as_str().map(|s| s == "true" || s == "1"))
        })
        .unwrap_or(false)
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

fn obj(props: &[(&str, Value)], required: &[&str]) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        map.insert((*k).to_string(), v.clone());
    }
    let mut schema = json!({
        "type": "object",
        "properties": map,
    });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn schema(ty: &str, description: &str) -> Value {
    json!({ "type": ty, "description": description })
}

fn str_date() -> Value {
    schema("string", "YYYY-MM-DD。省略時は今日")
}

fn str_id() -> Value {
    schema("string", "タスクまたは候補の ID（末尾8文字でも可）")
}
