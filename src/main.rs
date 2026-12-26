use anyhow::Result;
use clap::{Parser, Subcommand};

use dayloop::config;
use dayloop::doctor;
use dayloop::graph;
use dayloop::jev;
use dayloop::jev::Decider;
use dayloop::jev_eval;
use dayloop::markdown;
use dayloop::mcp;
use dayloop::model;
use dayloop::model::State;
use dayloop::order;
use dayloop::paths;
use dayloop::rituals::{self, Outcome, Ui};
use dayloop::screen;
use dayloop::serve;
use dayloop::startup;
use dayloop::store::{self, Store};
use dayloop::util::{self, next_workday, parse_date, resolve_date, short};

#[derive(Parser)]
#[command(
    name = "dayloop",
    version,
    about = "今日の仕事と相手待ちを管理します。引数なしでブラウザ画面を開きます。",
    after_help = "終了コード: 0 完了 / 1 エラー / 2 本人の回答待ち"
)]
struct Cli {
    /// 対話せずに実行する（回答が必要な項目は未回答のまま残し、終了コード 2）
    #[arg(long, global = true)]
    yes: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 学習した判断、利用履歴、正誤の確認
    Rules {
        #[command(subcommand)]
        action: Option<RuleAction>,
    },
    /// 催促文の下書きだけを表示。相手には送信しません
    Followup { id: String },
    /// 本人が確認した返答を記録。関連する仕事は完了にしません
    Reply {
        id: String,
        evidence: String,
        /// 今回受け取った項目名。複数なら --item を繰り返す
        #[arg(long = "item")]
        items: Vec<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// 一時フォルダのサンプルだけで画面を試す。外部連携なし
    Demo {
        #[arg(long)]
        no_open: bool,
    },
    /// 仕事の残り時間を分単位で更新
    Estimate { id: String, minutes: i64 },
    /// 残り時間と空き枠ごとの作業案を表示。予定は変更しません
    Replan {
        #[arg(long)]
        date: Option<String>,
    },
    /// 日本語の文から仕事・相手待ちを下書きし、確認後に登録
    Quick {
        text: String,
        #[arg(long, conflicts_with = "preview")]
        confirm: bool,
        #[arg(long)]
        preview: bool,
    },
    /// 相手待ちを登録（例　wait 見積 --who A社 --check 明日15時）
    Wait {
        request: String,
        #[arg(long)]
        who: String,
        #[arg(long)]
        check: String,
        #[arg(long)]
        reply_due: Option<String>,
        /// 返答まで着手できない仕事のID
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        evidence: Option<String>,
        #[arg(long)]
        op_id: Option<String>,
    },
    /// このPCのブラウザで今日の仕事を開く
    Dashboard {
        /// 自動でブラウザを開かず、一時URLを表示する
        #[arg(long)]
        no_open: bool,
    },
    /// 外部連携とAIの許可を表示・置換。--confirm なしでは保存しない
    Privacy {
        /// 全ての外部連携と AI を解除
        #[arg(long, conflicts_with_all=["allow", "ai", "body"])]
        local: bool,
        /// 許可する連携先の完全な一覧（カンマ区切り）
        #[arg(long, value_delimiter = ',')]
        allow: Vec<String>,
        /// 自分で確認した AI 送信先の完全な HTTPS URL
        #[arg(long)]
        ai: Option<String>,
        /// 本文の送信も許可（capture にはさらに毎回 --send が必要）
        #[arg(long, requires = "ai")]
        body: bool,
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        history: bool,
    },
    /// 確認時刻を過ぎた約束を通知。--snooze 分だけ通知を休止（0 で解除）
    Remind {
        /// 確認時刻の通知だけを毎分実行。終了は Ctrl+C
        #[arg(long)]
        watch: bool,
        #[arg(long, conflicts_with = "watch")]
        snooze: Option<u32>,
        /// 1件だけ再通知する約束のID。省略時は全体を一時停止
        #[arg(long, requires = "snooze")]
        id: Option<String>,
    },
    /// 約束台帳。JSONをCLI/MCP共通処理へ渡す（本文の外部送信なし）
    Commitment {
        #[arg(value_parser = ["register", "list", "ingest", "apply", "check", "history", "sync"])]
        action: String,
        /// 入力JSON（--file とどちらか一方）
        #[arg(long, conflicts_with = "file")]
        json: Option<String>,
        /// UTF-8 JSONファイル
        #[arg(long, conflicts_with = "json")]
        file: Option<std::path::PathBuf>,
    },
    /// 提出の約束、試算など。work portfolio は参照のみ。入力は MCP と共通の JSON
    Work {
        action: String,
        #[arg(long, conflicts_with = "file")]
        json: Option<String>,
        #[arg(long, conflicts_with = "json")]
        file: Option<std::path::PathBuf>,
    },
    /// 今日の状態を表示
    Today {
        #[arg(long)]
        date: Option<String>,
    },
    /// 次に手を付ける未完了タスクを1件出す
    Next {
        #[arg(long)]
        date: Option<String>,
    },
    /// 同順位の2件について、先にやるタイトルを覚える
    Prefer { first: String, second: String },
    /// タスクを追加（既定は今日の予定）
    Add {
        title: String,
        /// 期限 YYYY-MM-DD、明日、水曜など
        #[arg(long)]
        due: Option<String>,
        /// 見積（分）
        #[arg(long)]
        estimate: Option<i64>,
        /// 予定日（既定は今日）
        #[arg(long)]
        date: Option<String>,
        /// 日付を決めず未計画に入れる
        #[arg(long)]
        backlog: bool,
    },
    /// 朝: 前日の未確定 → 候補 → 未計画 → 今日の予定を確定
    Plan {
        #[arg(long)]
        date: Option<String>,
    },
    /// 昼: 未着手タスクの確認
    Check {
        #[arg(long)]
        date: Option<String>,
    },
    /// 着手
    Start {
        id: String,
        /// 未計画のタスクを予定に入れて着手する日（既定は今日）
        #[arg(long)]
        date: Option<String>,
    },
    /// 完了
    Done {
        id: String,
        /// 完了の根拠（PR URL など）
        #[arg(long)]
        evidence: Option<String>,
    },
    /// 未完了（理由必須）
    Notdone {
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// 持ち越し（理由必須。移動先省略時は元の日より後、かつ今日以降の最初の勤務日）
    Carry {
        id: String,
        #[arg(long)]
        reason: String,
        /// 持ち越し先 YYYY-MM-DD
        #[arg(long)]
        to: Option<String>,
        /// 期限を変更して持ち越す（持ち越し回数をリセット）
        #[arg(long)]
        reschedule: Option<String>,
    },
    /// 取り下げ（理由必須）
    Drop {
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// 学習した枝を書き換え、開いている対象へすぐ適用する
    Revise {
        id: String,
        /// done | not_done | carry | drop | start | shelve | today | backlog | reject
        choice: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// 分割（元は取り下げ、分割先は次の営業日の予定）
    Split {
        id: String,
        #[arg(long)]
        reason: String,
        /// 分割後のタイトル（2つ以上）
        #[arg(long, required = true)]
        into: Vec<String>,
        /// 分割先の予定日（既定は次の営業日）
        #[arg(long)]
        to: Option<String>,
    },
    /// 夕: 全タスクを確定して日を閉じる
    Close {
        #[arg(long)]
        date: Option<String>,
    },
    /// 週次の振り返り（指定日を含む週）
    Retro {
        #[arg(long)]
        date: Option<String>,
    },
    /// 候補箱（外部から拾ったタスク候補）
    #[command(subcommand)]
    Candidates(CandCmd),
    /// 当日の Markdown を書き出す
    Export {
        #[arg(long)]
        date: Option<String>,
    },
    /// Markdown の手編集を取り込む
    Import {
        #[arg(long)]
        date: Option<String>,
    },
    /// この PC で何が使えるかを診断
    Doctor,
    /// データの場所を表示
    Where,
    /// MCP サーバー（stdio）。stdout は JSON-RPC 専用
    Mcp {
        /// 承認済みのAI依頼だけを受ける専用クライアント用
        #[arg(long)]
        worker: bool,
    },
    /// 常駐し、設定した時刻に非対話で plan / check / close / retro を実行する
    Serve {
        /// コンソールウィンドウを出さない（ログオン時向け）
        #[arg(long)]
        quiet: bool,
    },
    /// ログオン時常駐の登録・解除
    #[command(subcommand)]
    Startup(StartupCmd),
    /// 設定ファイル
    #[command(subcommand)]
    Config(ConfigCmd),
    /// 外部ソースから Candidate / 予定を取り込む
    #[command(subcommand)]
    Intake(IntakeCmd),
    /// 作業の枝を見る。set で枝を替える
    Steps {
        #[command(subcommand)]
        action: Option<StepAction>,
    },
    /// 前面の Outlook か Teams に出ている文章を取り込む
    Capture {
        /// この1回だけ本文を Jev に送って評価する。既定では送らない
        #[arg(long)]
        send: bool,
        #[command(subcommand)]
        action: Option<CaptureCmd>,
    },
    /// 未知20件の一致を帯で出す。設定も台帳も変えない
    JevEval {
        #[arg(long)]
        live: bool,
    },
}

#[derive(Subcommand)]
enum IntakeCmd {
    /// Outlook デスクトップ（COM）からメール・予定を読む
    Outlook {
        /// 例: 3d （既定は config の lookback_days）
        #[arg(long)]
        since: Option<String>,
        /// 保存せず抽出結果を表示
        #[arg(long)]
        dry_run: bool,
    },
    /// フィクスチャ JSON を同じパイプラインに流す
    Fixture { dir: std::path::PathBuf },
    /// 決定 / TODO / アクション の行を会議候補にする
    Note { file: std::path::PathBuf },
    /// チケットのフィクスチャを候補にする
    Tickets { file: std::path::PathBuf },
    /// Teams のフィクスチャを候補にする
    Teams { file: std::path::PathBuf },
    /// 自分に割り当てられた GitHub の Issue と PR を候補にする
    Github,
    /// 自分に割り当てられた Jira を候補にする
    Jira,
    /// 直近の Teams チャットを候補にする
    Chat,
    /// 自分に割り当てられた Azure DevOps Boards の作業項目を候補にする
    Devops,
    /// 届いている入口をまとめて読む
    Sync,
    /// ブラウザの Outlook か Teams を、開く・次へ・終わりだけで読む
    Browse {
        /// mail、gmail、teams、boards
        #[arg(long, default_value = "mail")]
        site: String,
    },
}

#[derive(Subcommand)]
enum StepAction {
    /// 枝を替える。次からこの選択を使う
    Set { key: String, choice: String },
}

#[derive(Subcommand)]
enum CaptureCmd {
    /// 取り込みを候補にする。今日の予定には入れない
    Accept { id: String },
    /// 候補名を直す。評価は残す
    Revise {
        id: String,
        #[arg(long)]
        title: String,
    },
    /// 保留する。記録は消さない
    Hold { id: String },
    /// 最近の取り込み
    List,
}

#[derive(Subcommand)]
enum StartupCmd {
    /// HKCU Run（失敗時はスタートアップフォルダ）に登録
    Install,
    /// 登録を削除
    Remove,
    /// どちらで登録されているかを表示
    Status,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// 既定の config.toml を生成
    Init,
}

#[derive(Subcommand)]
enum RuleAction {
    /// 有効なルールと履歴をJSONで表示
    List,
    /// 表示した版を指定し、次回からの判断だけを修正（ask で毎回確認）
    Edit {
        edge_id: String,
        choice: String,
        #[arg(long)]
        support: i64,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        confirm: bool,
    },
    /// 適用履歴の正誤を評価
    Review {
        activity_id: String,
        #[arg(value_parser=["correct","incorrect"])]
        verdict: String,
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand)]
enum CandCmd {
    /// 採用/却下待ちの候補を表示
    List,
    /// 候補を追加
    Add {
        title: String,
        /// 出所（teams / outlook / meeting / alert / manual）
        #[arg(long, default_value = "manual")]
        source: String,
        /// 元メッセージ等への参照。同じ参照は二度と候補にならない
        #[arg(long = "ref")]
        source_ref: Option<String>,
    },
    /// 候補をタスクにする（既定は今日の予定）
    Accept {
        id: String,
        #[arg(long)]
        backlog: bool,
        #[arg(long)]
        date: Option<String>,
    },
    /// 候補を却下
    Reject { id: String },
}

fn finish(outcome: Outcome) -> i32 {
    match outcome {
        Outcome::Done => 0,
        Outcome::Pending(_) => 2,
    }
}

fn parse_command(mut args: Vec<std::ffi::OsString>) -> Cli {
    // A portable exe can be opened directly from Explorer.
    if args.len() == 1 {
        args.push("dashboard".into());
    }
    Cli::parse_from(args)
}

fn run() -> Result<i32> {
    let cli = parse_command(std::env::args_os().collect());
    if let Cmd::Demo { no_open } = cli.cmd {
        dayloop::demo::run(no_open)?;
        return Ok(0);
    }
    if let Cmd::Privacy {
        local,
        allow,
        ai,
        body,
        confirm,
        history,
    } = cli.cmd
    {
        use dayloop::privacy;
        let current = privacy::current();
        println!("現在  {}", current.summary());
        println!("連携先の選択肢  {}", privacy::SOURCES.join(", "));
        println!(
            "AI 設定先  {}",
            privacy::configured_endpoint().as_deref().unwrap_or("無効")
        );
        if history {
            for row in privacy::history()? {
                println!("{row}");
            }
        }
        if local || !allow.is_empty() || ai.is_some() {
            let p = privacy::Permissions {
                sources: allow.into_iter().collect(),
                ai_endpoint: ai,
                body,
            };
            p.validate()?;
            println!("変更後  {}\n{}", p.summary(), privacy::DISCLOSURE);
            if confirm {
                p.save()?;
                println!("許可を保存しました");
            } else {
                println!("未保存です。指定した一覧で置き換えるには --confirm を追加してください");
            }
        } else {
            println!("{}", privacy::DISCLOSURE);
        }
        return Ok(0);
    }
    if let Cmd::Intake(ref sub) = cli.cmd {
        let source = match sub {
            IntakeCmd::Github => Some("github"),
            IntakeCmd::Devops => Some("devops"),
            IntakeCmd::Outlook { .. } => Some("outlook"),
            IntakeCmd::Jira => Some("jira"),
            IntakeCmd::Chat => Some("teams"),
            _ => None,
        };
        if let Some(s) = source.filter(|s| !dayloop::privacy::allows(s)) {
            println!("{s} の取込は未許可です。dayloop privacy で連携先を確認してください");
            return Ok(0);
        }
    }
    if let Cmd::Doctor = cli.cmd {
        doctor::run();
        return Ok(0);
    }
    if let Cmd::Where = cli.cmd {
        println!("{}", paths::data_dir().display());
        return Ok(0);
    }
    if let Cmd::Mcp { worker } = cli.cmd {
        mcp::run_with_role(worker)?;
        return Ok(0);
    }
    if let Cmd::Serve { quiet } = cli.cmd {
        serve::run(quiet)?;
        return Ok(0);
    }
    if let Cmd::Startup(s) = cli.cmd {
        match s {
            StartupCmd::Install => startup::install()?,
            StartupCmd::Remove => startup::remove()?,
            StartupCmd::Status => startup::status()?,
        }
        return Ok(0);
    }
    if let Cmd::Config(c) = cli.cmd {
        match c {
            ConfigCmd::Init => config::init()?,
        }
        return Ok(0);
    }
    let store = Store::open()?;
    let ui = Ui::new(cli.yes);

    let code = match cli.cmd {
        Cmd::Rules { action } => {
            use dayloop::learning;
            let view = match action {
                Some(RuleAction::Edit {
                    edge_id,
                    choice,
                    support,
                    reason,
                    confirm,
                }) => learning::edit(
                    &store,
                    &serde_json::json!({"edge_id":edge_id,"choice":choice,"support":support,"reason":reason,"confirmed":confirm}),
                )?,
                Some(RuleAction::Review {
                    activity_id,
                    verdict,
                    confirm,
                }) => learning::review(
                    &store,
                    &serde_json::json!({"activity_id":activity_id,"correct":verdict=="correct","confirmed":confirm}),
                )?,
                _ => learning::view(&store, &util::today())?,
            };
            println!("{}", serde_json::to_string_pretty(&view)?);
            0
        }
        Cmd::Followup { id } => {
            let v = dayloop::followup::draft(&store, &id)?;
            println!(
                "下書き（未送信）\n{}",
                v["draft"].as_str().unwrap_or_default()
            );
            0
        }
        Cmd::Reply {
            id,
            evidence,
            items,
            confirm,
        } => {
            let c = dayloop::followup::lookup(&store, &id)?;
            println!(
                "{} / {}\n返答　{}",
                c["counterparty"], c["request"], evidence
            );
            if !confirm
                && ui.choose("この返答を記録しますか", &["記録しない", "記録する"]) != Some(1)
            {
                return Ok(2);
            }
            let mut args=serde_json::json!({
                "op_id":ulid::Ulid::new().to_string(),"commitment_id":c["id"],"expected_revision":c["revision"],
                "confirmed":true,"evidence":evidence,"occurred_at":chrono::Utc::now().to_rfc3339()
            });
            if !items.is_empty() { args["received_items"]=serde_json::json!(items); }
            let reply=dayloop::followup::record_reply(&store, &args)?;
            if reply["commitment"]["status"] == "waiting" {
                println!("未回答　{}",reply["commitment"]["missing_items"]);
            }
            println!("返答を記録しました。関連する仕事は完了していません。check で次の対応を確認してください");
            0
        }
        Cmd::Estimate { id, minutes } => {
            let t = store.get_task(&id)?;
            let result = dayloop::tools::dispatch(
                &store,
                "adjust_estimate",
                &serde_json::json!({
                    "id":t.id,"estimate_min":minutes,"previous_min":t.estimate_min,"state":t.state
                }),
            );
            if let Some(err) = result["error"].as_str() {
                anyhow::bail!("{err}");
            }
            println!("{}　残り {minutes}分", t.title);
            0
        }
        Cmd::Replan { date } => {
            let d = resolve_date(date.as_deref())?;
            dayloop::capacity::plan(&store, &d)?.describe(&store, true)?;
            0
        }
        Cmd::Quick {
            text,
            confirm,
            preview,
        } => {
            let draft = dayloop::quick::parse(&text, chrono::Local::now())?;
            let waiting = draft["kind"] == "wait";
            if waiting {
                println!(
                    "相手待ち　{} / {} / 次回確認 {}",
                    draft["counterparty"].as_str().unwrap(),
                    draft["request"].as_str().unwrap(),
                    util::local_datetime(draft["next_check"].as_str().unwrap())
                );
                if let Some(due) = draft["reply_due"].as_str() {
                    println!("返答期限　{}", util::local_datetime(due));
                }
            } else {
                println!(
                    "今日の仕事　{} / 期限 {} / 見積 {}",
                    draft["title"].as_str().unwrap(),
                    draft["due"].as_str().unwrap_or("なし"),
                    draft["estimate_min"]
                        .as_i64()
                        .map_or("なし".into(), |n| format!("{n}分"))
                );
            }
            if let Some(at) = draft["requested_at"].as_str() {
                println!("回答希望　{}　原文　{}", at.replace('T', " "), text);
            }
            if let Some(note) = draft["timing_note"].as_str() {
                println!("{note}");
                if !preview && draft["requested_at"].is_null() {
                    anyhow::bail!("日時を確かめてから登録してください");
                }
            }
            if preview {
                return Ok(0);
            }
            if !confirm
                && ui.choose("この内容で登録しますか", &["登録しない", "登録する"]) != Some(1)
            {
                println!("保存していません");
                return Ok(2);
            }
            let mut args = draft;
            args.as_object_mut().unwrap().remove("kind");
            if waiting {
                args["source"] = serde_json::json!("manual");
                args["op_id"] = serde_json::json!(ulid::Ulid::new().to_string());
                register_wait(&store, &args)?;
            } else {
                let result = dayloop::tools::dispatch(&store, "add_task", &args);
                if let Some(err) = result["error"].as_str() {
                    anyhow::bail!("{err}");
                }
                println!("登録 {}", result["id"].as_str().unwrap_or_default());
            }
            0
        }
        Cmd::Wait {
            request,
            who,
            check,
            reply_due,
            task,
            evidence,
            op_id,
        } => {
            let now = chrono::Local::now();
            let at = dayloop::quick::datetime(&check, now)?;
            let due = reply_due
                .map(|s| dayloop::quick::datetime(&s, now))
                .transpose()?;
            let mut ids = Vec::new();
            if let Some(id) = task {
                let task = store.get_task(&id)?;
                if task.state.is_terminal() {
                    anyhow::bail!("終了した仕事は関連付けられません");
                }
                ids.push(task.id);
            }
            let evidence =
                evidence.unwrap_or_else(|| format!("本人の手入力　{who} に {request} を依頼"));
            register_wait(
                &store,
                &serde_json::json!({
                    "counterparty":who,"request":request,"next_check":at,"reply_due":due,"source":"manual",
                    "evidence":evidence,"op_id":op_id.unwrap_or_else(||ulid::Ulid::new().to_string()),
                    "related_task_ids":ids,"blocked_task_ids":ids
                }),
            )?;
            0
        }
        Cmd::Dashboard { no_open } => {
            dayloop::dashboard::run(&store, no_open)?;
            0
        }
        Cmd::Remind { snooze, id, watch } => {
            if watch {
                println!("Dayloop　約束の確認時刻を毎分チェックしています。終了するには Ctrl+C を押してください。");
                loop {
                    let method = config::load().notify.method;
                    match dayloop::reminders::watch_tick(&store, &method, chrono::Utc::now()) {
                        Ok(n) if n > 0 => println!("{}　通知 {n}件", util::now()),
                        Ok(_) => {}
                        Err(e) => eprintln!("通知できませんでした。次回再試行します。{e}"),
                    }
                    std::thread::sleep(std::time::Duration::from_secs(60));
                }
            }
            let now = chrono::Utc::now();
            if let Some(minutes) = snooze {
                let until = dayloop::reminders::snooze(&store, id.as_deref(), minutes, now)?;
                if id.is_some() {
                    println!("再通知の希望を保存しました　{}。配信には同じ台帳で remind --watch または serve の稼働が必要です。",util::local_datetime(&until));
                } else {
                    println!("通知休止の終了日時 {}", util::local_datetime(&until));
                }
            } else {
                let n = dayloop::reminders::tick(&store, &config::load().notify.method, now)?;
                println!("通知 {n} 件");
            }
            0
        }
        Cmd::Work { action, json, file } => {
            let text = match (json, file) {
                (Some(text), _) => text,
                (_, Some(path)) => std::fs::read_to_string(path)?,
                _ => "{}".to_string(),
            };
            let args = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
            let name = format!("work_{}", action.replace('-', "_"));
            let result = dayloop::tools::dispatch(&store, &name, &args);
            println!("{}", serde_json::to_string_pretty(&result)?);
            i32::from(result.get("error").is_some())
        }
        Cmd::Commitment { action, json, file } => {
            let text = match (json, file) {
                (Some(text), _) => text,
                (_, Some(path)) => std::fs::read_to_string(path)?,
                _ => "{}".to_string(),
            };
            let args: serde_json::Value = serde_json::from_str(&text)?;
            let result = dayloop::tools::dispatch(&store, &format!("commitment_{action}"), &args);
            println!("{}", serde_json::to_string_pretty(&result)?);
            if result.get("error").is_some() {
                1
            } else {
                0
            }
        }
        Cmd::Today { date } => {
            let d = resolve_date(date.as_deref())?;
            rituals::print_day(&store, &d)?;
            0
        }
        Cmd::Next { date } => {
            let date = resolve_date(date.as_deref())?;
            match order::prepare_next(&store, &date)? {
                Some(t) => {
                    println!("{}  {}", t.id, t.title);
                    let plan = dayloop::capacity::plan(&store, &date)?;
                    if let Some(slot) = plan.slots.iter().find(|s|s.id==t.id) {
                        println!("  作業の目安 {}〜{}", slot.start, slot.end);
                    } else if plan.overflow.contains(&t.id) {
                        println!("  残りの空き時間に収まりません。replan で調整できます");
                    }
                    0
                }
                None => {
                    let links = dayloop::commitment::blockers(&store)?;
                    let view=dayloop::work::dispatch(&store,"work_brief",&serde_json::json!({"date":date}))?;
                    let q=&view["brief"]["decision"];
                    if let Some(title)=q["title"].as_str(){
                        println!("まず {title}。{}{}",q["reason"].as_str().unwrap_or_default(),q["consequence"].as_str().unwrap_or_default());
                    }
                    let mut open = store.open_tasks_for_day(&date)?;
                    open.extend(
                        store
                            .backlog()?
                            .into_iter()
                            .filter(|t| links.contains_key(&t.id)),
                    );
                    if open.is_empty() && q.is_null() {
                        println!("{date} に未完了はありません");
                    } else if !open.is_empty() {
                        let waiting=open.iter().filter(|t|links.contains_key(&t.id)).count();
                        println!(
                            "今すぐ着手できる仕事はありません。未完了 {} 件のうち相手待ち {} 件",
                            open.len(),waiting
                        );
                        for task in open {
                            if let Some(waiting) = links.get(&task.id) {
                                println!(
                                    "  {} — {}",
                                    task.title,
                                    dayloop::commitment::wait_summary(waiting)
                                );
                            }
                        }
                    }
                    0
                }
            }
        }
        Cmd::Prefer { first, second } => {
            graph::record_order(&store, &first, &second)?;
            println!("覚えました: 「{first}」を「{second}」より先");
            0
        }
        Cmd::Add {
            title,
            due,
            estimate,
            date,
            backlog,
        } => {
            let due = due.map(|d| dayloop::quick::date(&d,chrono::Local::now().date_naive())).transpose()?;
            let plan = if backlog {
                None
            } else {
                Some(resolve_date(date.as_deref())?)
            };
            let t = store.add_task(
                &title,
                due.as_deref(),
                estimate,
                "manual",
                None,
                plan.as_deref(),
            )?;
            println!(
                "追加: {}  {}  [{}]",
                short(&t.id),
                t.title,
                t.state.label_ja()
            );
            if let Some(d) = plan {
                markdown::export_if_open(&store, &d)?;
            }
            0
        }
        Cmd::Plan { date } => {
            let d = resolve_date(date.as_deref())?;
            let o = rituals::plan_ritual(&store, &ui, &d)?;
            markdown::export_if_open(&store, &d)?;
            finish(o)
        }
        Cmd::Check { date } => {
            let d = resolve_date(date.as_deref())?;
            let o = rituals::check_ritual(&store, &ui, &d)?;
            markdown::export_if_open(&store, &d)?;
            finish(o)
        }
        Cmd::Start { id, date } => {
            let t = store.start(&id,date.as_deref())?;
            println!("着手: {}  {}", short(&t.id), t.title);
            export_for(&store, &t)?;
            0
        }
        Cmd::Done { id, evidence } => {
            let t = store.transition(&id, State::Done, None, evidence.as_deref())?;
            println!("完了: {}  {}", short(&t.id), t.title);
            export_for(&store, &t)?;
            0
        }
        Cmd::Notdone { id, reason } => {
            let t = store.transition(&id, State::NotDone, Some(&reason), None)?;
            println!("未完了: {}  {}  理由: {reason}", short(&t.id), t.title);
            export_for(&store, &t)?;
            0
        }
        Cmd::Carry {
            id,
            reason,
            to,
            reschedule,
        } => {
            let old = store.get_task(&id)?;
            let base = old.plan_date.clone().unwrap_or_else(util::today);
            let to = match to {
                Some(t) => {
                    parse_date(&t)?;
                    t
                }
                None => dayloop::work::carry::default_target(&store, &base)?,
            };
            if let Some(r) = &reschedule {
                parse_date(r)?;
            }
            let t = store.carry_over(&old.id, &reason, &to, reschedule.as_deref())?;
            println!(
                "持ち越し: {}  {}  -> {to}（{}回目）",
                short(&t.id),
                t.title,
                t.carried_count
            );
            export_for(&store, &old)?;
            export_for(&store, &t)?;
            0
        }
        Cmd::Drop { id, reason } => {
            let t = store.transition(&id, State::Dropped, Some(&reason), None)?;
            println!("取り下げ: {}  {}  理由: {reason}", short(&t.id), t.title);
            export_for(&store, &t)?;
            0
        }
        Cmd::Revise { id, choice, reason } => match choice.as_str() {
            "shelve" | "today" | "backlog" | "reject" => {
                let c = store.revise_candidate(&id, &choice)?;
                println!("枝を更新: {}  {}  -> {choice}", short(&c.id), c.title);
                0
            }
            "done" | "not_done" | "carry" | "drop" | "start" => {
                let t = store.revise_current_task(&id, &choice, reason.as_deref())?;
                println!(
                    "枝を更新: {}  {}  [{}]",
                    short(&t.id),
                    t.title,
                    t.state.label_ja()
                );
                export_for(&store, &t)?;
                0
            }
            other => {
                anyhow::bail!("選択肢が不正です: {other}");
            }
        },
        Cmd::Split {
            id,
            reason,
            into,
            to,
        } => {
            let old = store.get_task(&id)?;
            let base = old.plan_date.clone().unwrap_or_else(util::today);
            let to = match to {
                Some(t) => {
                    parse_date(&t)?;
                    t
                }
                None => next_workday(&base)?,
            };
            let news = store.split(&old.id, &into, &reason, &to)?;
            println!("分割: {} -> {} 件（{to}）", old.title, news.len());
            for n in &news {
                println!("  {}  {}", short(&n.id), n.title);
            }
            export_for(&store, &old)?;
            markdown::export_if_open(&store, &to)?;
            0
        }
        Cmd::Close { date } => {
            let d = resolve_date(date.as_deref())?;
            let o = rituals::close_ritual(&store, &ui, &d)?;
            markdown::export_if_open(&store, &d)?;
            finish(o)
        }
        Cmd::Retro { date } => {
            let d = resolve_date(date.as_deref())?;
            finish(rituals::retro_ritual(&store, &ui, &d)?)
        }
        Cmd::Candidates(c) => match c {
            CandCmd::List => {
                let cands = store.open_candidates()?;
                if cands.is_empty() {
                    println!("候補なし");
                }
                for c in cands {
                    let age = util::days_since(&c.created_at);
                    let stale = if age >= store::CANDIDATE_STALE_DAYS {
                        "  !! 放置"
                    } else {
                        ""
                    };
                    println!(
                        "{}  {}  ({}、{age}日前){stale}",
                        short(&c.id),
                        c.title,
                        c.source
                    );
                }
                0
            }
            CandCmd::Add {
                title,
                source,
                source_ref,
            } => {
                match store.add_candidate(&title, &source, source_ref.as_deref())? {
                    Some(c) => println!("候補追加: {}  {}", short(&c.id), c.title),
                    None => println!("同じ参照が既に存在するか却下済みのため追加しません"),
                }
                0
            }
            CandCmd::Accept { id, backlog, date } => {
                let plan = if backlog {
                    None
                } else {
                    Some(resolve_date(date.as_deref())?)
                };
                let t = store.accept_candidate(&id, plan.as_deref())?;
                println!(
                    "採用: {}  {}  [{}]",
                    short(&t.id),
                    t.title,
                    t.state.label_ja()
                );
                export_for(&store, &t)?;
                0
            }
            CandCmd::Reject { id } => {
                store.reject_candidate(&id)?;
                println!("却下しました");
                0
            }
        },
        Cmd::Export { date } => {
            let d = resolve_date(date.as_deref())?;
            let p = markdown::export(&store, &d)?;
            println!("{}", p.display());
            0
        }
        Cmd::Import { date } => {
            let d = resolve_date(date.as_deref())?;
            let r = markdown::import(&store, &d)?;
            println!("取り込み: 完了 {} 件、新規 {} 件", r.completed, r.added);
            markdown::export_if_open(&store, &d)?;
            0
        }
        Cmd::Steps { action } => {
            if let Some(StepAction::Set { key, choice }) = action {
                dayloop::graph::remember_step(&store, &key, &choice, Some("person"))?;
                println!("枝を替えました: {key} {choice}");
            }
            println!("{}", dayloop::graph::list_steps(&store)?);
            0
        }
        Cmd::Capture { send, action } => match action {
            Some(CaptureCmd::Accept { id }) => {
                println!("{}", screen::accept(&store, &id)?);
                0
            }
            Some(CaptureCmd::Revise { id, title }) => {
                println!("{}", screen::revise(&store, &id, &title)?);
                0
            }
            Some(CaptureCmd::Hold { id }) => {
                println!("{}", screen::hold(&store, &id)?);
                0
            }
            Some(CaptureCmd::List) => {
                println!("{}", screen::list(&store)?);
                0
            }
            None => {
                println!("{}", screen::run_foreground(&store, send)?);
                0
            }
        },
        Cmd::Intake(sub) => match sub {
            IntakeCmd::Outlook { since, dry_run } => {
                let cfg = config::load();
                let r = dayloop::intake::run_outlook(&store, &cfg, since.as_deref(), dry_run);
                println!("{}", r.summary_line());
                0
            }
            IntakeCmd::Fixture { dir } => {
                let cfg = config::load();
                let r = dayloop::intake::run_fixture(&store, &dir, &cfg)?;
                println!("{}", r.summary_line());
                0
            }
            IntakeCmd::Note { file } => {
                let r = dayloop::intake::minutes::ingest_file(&store, &file)?;
                println!(
                    "議事録: 候補 {} 件、共有 {} 件、無視 {} 件",
                    r.actions, r.info, r.ignored
                );
                0
            }
            IntakeCmd::Tickets { file } => {
                let text = std::fs::read_to_string(&file)?;
                let n = dayloop::intake::tickets::ingest(&store, &text)?;
                println!("チケット候補: {n} 件");
                0
            }
            IntakeCmd::Teams { file } => {
                let text = std::fs::read_to_string(&file)?;
                let n = dayloop::intake::teams::ingest(&store, &text)?;
                println!("Teams 候補: {n} 件");
                0
            }
            IntakeCmd::Github => {
                match dayloop::graph::follow_step(&store, "github:credential")?.as_deref() {
                    Some("skip") => {
                        println!("GitHub はグラフの枝で読まないことになっています");
                        0
                    }
                    _ => {
                        let Some(token) = dayloop::github::credential(&store) else {
                            println!("GitHub に聞けません。GITHUB_TOKEN を置くか、gh auth login を済ませてください");
                            return Ok(0);
                        };
                        match dayloop::github::assigned_with(&token) {
                            Ok(items) => {
                                let n = dayloop::intake::github_intake::ingest(&store, &items)?;
                                println!("GitHub 候補: {n} 件");
                                0
                            }
                            Err(_) => {
                                println!("GitHub に聞けません。GITHUB_TOKEN を置くか、gh auth login を済ませてください");
                                0
                            }
                        }
                    }
                }
            }
            IntakeCmd::Jira => match dayloop::jira::fetch_assigned() {
                Ok(items) => {
                    let n = dayloop::intake::jira_live::ingest(&store, &items)?;
                    println!("Jira 候補: {n} 件");
                    0
                }
                Err(_) => {
                    println!("Jira に聞けません。JIRA_BASE_URL、JIRA_EMAIL、JIRA_API_TOKEN を置くとチケットを候補にします");
                    0
                }
            },
            IntakeCmd::Devops => match dayloop::devops::fetch_assigned() {
                Ok(items) => {
                    let n = dayloop::intake::devops_live::ingest(&store, &items)?;
                    println!("DevOps 候補: {n} 件");
                    0
                }
                Err(err) => {
                    let msg = err.to_string();
                    if msg.contains("401") {
                        let _ = dayloop::graph::follow_step(&store, "devops:api_denied")?;
                        println!("Azure DevOps の API は 401 です。グラフの枝に従い、ブラウザの作業項目とは別のまま止めます");
                    } else {
                        println!("Azure DevOps に聞けません。AZURE_DEVOPS_ORG と、PAT または az login が必要です");
                    }
                    0
                }
            },
            IntakeCmd::Browse { site } => {
                let n = dayloop::browse::run(&store, &site)?;
                println!("ブラウザから候補: {n} 件");
                0
            }
            IntakeCmd::Sync => {
                let results = dayloop::intake::link(&store);
                if results
                    .iter()
                    .all(|r| r.ok && r.candidates_added == 0 && r.events == 0)
                {
                    println!("新しい候補はありません");
                }
                0
            }
            IntakeCmd::Chat => match dayloop::chat::fetch_batch() {
                Ok(batch) => {
                    let n = dayloop::intake::chat_live::ingest_with_replies(&store, &batch)?;
                    println!("Teams 候補: {n} 件");
                    0
                }
                Err(_) => {
                    println!("Teams に聞けません。TEAMS_TOKEN か GRAPH_TOKEN を置くとチャットを候補にします");
                    0
                }
            },
        },
        Cmd::JevEval { live } => run_jev_eval(live)?,
        Cmd::Privacy { .. }
        | Cmd::Demo { .. }
        | Cmd::Doctor
        | Cmd::Where
        | Cmd::Mcp { .. }
        | Cmd::Serve { .. }
        | Cmd::Startup(_)
        | Cmd::Config(_) => unreachable!(),
    };
    Ok(code)
}

fn register_wait(store: &Store, args: &serde_json::Value) -> Result<()> {
    let v = dayloop::commitment::dispatch(store, "commitment_register", args)?;
    let c = &v["commitment"];
    println!(
        "相手待ちを登録 {} / {} / {} / 次回確認 {}",
        c["id"].as_str().unwrap_or_default(),
        c["counterparty"].as_str().unwrap_or_default(),
        c["request"].as_str().unwrap_or_default(),
        util::local_datetime(c["next_check"].as_str().unwrap_or_default())
    );
    Ok(())
}

fn run_jev_eval(live: bool) -> Result<i32> {
    let mut rows = jev_eval::load_sheet(include_str!("../fixtures/jev-band-20.json"))?;
    if live {
        let cfg = config::load();
        if !jev::ready(&cfg.jev.mode, &cfg.jev.route) {
            eprintln!("Jev の送信許可、送信先と API キーを確認してください（dayloop privacy）");
            return Ok(2);
        }
        let mut decider = jev::HttpDecider {
            route: jev::route_of(&cfg.jev.route),
            timeout_ms: cfg.jev.timeout_ms,
        };
        let choices = vec!["task".to_string(), "info".to_string(), "ask".to_string()];
        for row in &mut rows {
            match decider.decide(&format!("subject={}", row.subject), &choices) {
                jev::JevOutcome::Answer { choice, confidence }
                    if choices.iter().any(|c| c == &choice) =>
                {
                    row.choice = choice;
                    row.confidence = confidence;
                }
                _ => {
                    row.choice.clear();
                    row.confidence = 0.0;
                }
            }
        }
    }
    print!("{}", jev_eval::report(&rows));
    Ok(0)
}

fn export_for(store: &Store, t: &model::Task) -> Result<()> {
    if let Some(d) = &t.plan_date {
        markdown::export_if_open(store, d)?;
    }
    Ok(())
}

#[cfg(windows)]
fn set_utf8_console() {
    // Legacy conhost defaults to the OEM code page (932 on Japanese Windows).
    // Switching this process's console to UTF-8 needs no admin rights.
    use windows_sys::Win32::System::Console::{SetConsoleCP, SetConsoleOutputCP};
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}

#[cfg(not(windows))]
fn set_utf8_console() {}

fn main() {
    set_utf8_console();
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("エラー: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    #[test]
    fn portable_launch_defaults_to_dashboard_and_preserves_explicit_commands() {
        let default = parse_command(vec!["dayloop.exe".into()]);
        assert!(matches!(default.cmd, Cmd::Dashboard { no_open: false }));
        let explicit = parse_command(vec![
            "dayloop.exe".into(),
            "demo".into(),
            "--no-open".into(),
        ]);
        assert!(matches!(explicit.cmd, Cmd::Demo { no_open: true }));
    }
}
