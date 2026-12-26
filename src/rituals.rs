//! The daily loop: plan (morning) → check (midday) → close (evening) → retro (weekly).
//! Ask for unresolved tasks and promises after permitted observation and rule
//! reuse. An unanswered question can never be treated as consent.

use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::Result;

use crate::engine::Question;
use crate::graph;
use crate::model::{State, Task};
use crate::store::{CarryBlocked, Store, CANDIDATE_STALE_DAYS, MAX_CARRY};
use crate::util::{days_since, hhmm, parse_date, short};

pub struct Ui {
    interactive: bool,
}

impl Ui {
    pub fn new(yes: bool) -> Ui {
        // DAYLOOP_INTERACTIVE=1 forces prompts even when stdin is piped (tests, wrappers).
        let forced = std::env::var("DAYLOOP_INTERACTIVE")
            .map(|v| v == "1")
            .unwrap_or(false);
        Ui {
            interactive: !yes && (forced || io::stdin().is_terminal()),
        }
    }

    /// One question, up to 4 options, first is the default. None = not answered.
    pub fn choose(&self, q: &str, opts: &[&str]) -> Option<usize> {
        println!();
        println!("? {q}");
        for (i, o) in opts.iter().enumerate() {
            println!(
                "  {}) {}{}",
                i + 1,
                o,
                if i == 0 { "  (Enter で既定)" } else { "" }
            );
        }
        if !self.interactive {
            println!("  -> 対話できないため未回答のまま残します");
            return None;
        }
        loop {
            print!("  > ");
            io::stdout().flush().ok();
            let mut s = String::new();
            match io::stdin().lock().read_line(&mut s) {
                Ok(0) | Err(_) => {
                    // EOF: nobody answered. Never fall back to the default here.
                    println!("(入力終了。未回答のまま残します)");
                    return None;
                }
                Ok(_) => {}
            }
            let s = s.trim();
            if s.is_empty() {
                return Some(0);
            }
            if let Ok(n) = s.parse::<usize>() {
                if (1..=opts.len()).contains(&n) {
                    return Some(n - 1);
                }
            }
            println!("  1〜{} で答えてください", opts.len());
        }
    }

    /// Free text; empty allowed.
    pub fn line(&self, q: &str) -> Option<String> {
        println!();
        println!("? {q}");
        if !self.interactive {
            println!("  -> 対話できないため未回答のまま残します");
            return None;
        }
        print!("  > ");
        io::stdout().flush().ok();
        let mut s = String::new();
        match io::stdin().lock().read_line(&mut s) {
            Ok(0) | Err(_) => {
                println!("(入力終了。未回答のまま残します)");
                None
            }
            Ok(_) => Some(s.trim().to_string()),
        }
    }

    /// Free text; must be non-empty.
    pub fn text(&self, q: &str) -> Option<String> {
        loop {
            let s = self.line(q)?;
            if !s.is_empty() {
                return Some(s);
            }
            println!("  空にはできません");
        }
    }
}

pub enum Outcome {
    Done,
    /// Number of items still waiting for the person.
    Pending(usize),
}

/// Common ledger commands are the same as MCP; only human input differs.
fn commitment_ritual(store: &Store, ui: &Ui, date: &str) -> Result<usize> {
    let questions = crate::commitment::due_questions(store, &crate::commitment::day_cutoff(date)?)?;
    for question in questions {
        let options = question["options"].as_array().expect("ledger options");
        let labels: Vec<&str> = options
            .iter()
            .map(|option| option["label"].as_str().unwrap_or("確認"))
            .collect();
        let Some(index) = ui.choose(
            question["question"].as_str().unwrap_or("約束を確認"),
            &labels,
        ) else {
            continue;
        };
        let option = &options[index];
        let Some(tool) = option["tool"].as_str() else {
            continue;
        };
        let mut args = option["args"].clone();
        let mut answered = true;
        for need in option["needs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
        {
            if need == "confirmed" {
                answered &= ui.choose(
                    "この状態変更を確定しますか",
                    &["まだ確定しない", "確定する"],
                ) == Some(1);
                args[need] = serde_json::json!(answered);
            } else {
                match ui.text(&format!("{need} を入力（日時は RFC3339、IDは完全ID）")) {
                    Some(value) if need == "expected_revision" => match value.parse::<i64>() {
                        Ok(revision) => args[need] = serde_json::json!(revision),
                        Err(_) => {
                            println!("版番号は整数です。再表示して確認してください");
                            answered = false;
                        }
                    },
                    Some(value) if need == "received_items" => {
                        args[need] = serde_json::json!(value.split(['、', ',']).map(str::trim).collect::<Vec<_>>());
                    }
                    Some(value) => args[need] = serde_json::json!(value),
                    None => answered = false,
                }
            }
        }
        if !answered {
            continue;
        }
        let result = crate::tools::dispatch(store, tool, &args);
        println!("{}", serde_json::to_string_pretty(&result)?);
    }
    crate::commitment::due_count(store, &crate::commitment::day_cutoff(date)?)
}

fn meta(t: &Task) -> String {
    let mut m = Vec::new();
    if let Some(d) = &t.due {
        m.push(format!("期限 {d}"));
    }
    if let Some(e) = t.estimate_min {
        m.push(format!("{e}分"));
    }
    if t.carried_count > 0 {
        m.push(format!("持ち越し{}回", t.carried_count));
    }
    if t.source != "manual" {
        m.push(t.source.clone());
    }
    if m.is_empty() {
        String::new()
    } else {
        format!("  ({})", m.join("・"))
    }
}

pub fn print_day(store: &Store, date: &str) -> Result<()> {
    let day = store.get_day(date)?;
    let tasks = crate::order::day_tasks(store, date)?;
    let open = tasks.iter().filter(|t| t.state.is_open()).count();
    println!("== {date}");
    // plan_ritual already holds the read transaction for this display.
    let preview=crate::engine::today_view(store,date)?;
    let decision=&preview["brief"]["decision"];
    if let Some(title)=decision["title"].as_str(){
        println!("   まず  {title}  {}{}",decision["reason"].as_str().unwrap_or_default(),decision["consequence"].as_str().unwrap_or_default());
    }
    if let Some(days)=preview["brief"]["previous"].as_array().filter(|ds|!ds.is_empty()){
        println!("   過去の未確定日 {} 日。仮計画は dayloop work brief で確認できます。",days.len());
    }
    let ledger = crate::commitment::dispatch(store, "commitment_list", &serde_json::json!({}))?;
    let blocked = crate::commitment::blocked_task_ids(store)?;
    for promise in ledger["commitments"].as_array().into_iter().flatten() {
        if matches!(promise["status"].as_str(), Some("settled" | "cancelled")) {
            continue;
        }
        println!(
            "   {} {} / {} / 次回確認 {} / {}",
            if promise["status"] == "waiting" { "相手待ち" } else { "返答あり" },
            short(promise["id"].as_str().unwrap_or_default()),
            promise["counterparty"].as_str().unwrap_or_default(),
            crate::util::local_datetime(promise["next_check"].as_str().unwrap_or("未指定")),
            promise["request"].as_str().unwrap_or_default()
        );
    }
    match &day {
        Some(d) if d.closed_at.is_some() => {
            println!(
                "   クローズ済み {}",
                hhmm(d.closed_at.as_deref().unwrap_or(""))
            )
        }
        Some(_) if preview["brief"]["plan_changed"]==true => println!("   計画の変更を確認 / 未確定 {open} 件"),
        Some(d) if d.plan_confirmed_at.is_some() => println!(
            "   計画確定 {} / 未確定 {open} 件",
            hhmm(d.plan_confirmed_at.as_deref().unwrap_or(""))
        ),
        _ => println!("   計画未確定 / 未確定 {open} 件"),
    }
    let events = store.events_for_day(date)?;
    if open > 0 {
        crate::capacity::plan(store,date)?.describe(store,false)?;
    }
    if !events.is_empty() {
        println!("   [今日の予定]");
        for e in &events {
            let loc = e
                .location
                .as_deref()
                .map(|l| format!("  {l}"))
                .unwrap_or_default();
            println!(
                "     {}-{}  {}{}",
                hhmm(&e.start),
                hhmm(&e.end),
                e.subject,
                loc
            );
        }
    }
    if tasks.is_empty() {
        println!("   タスクなし");
    }
    let order = [
        State::InProgress,
        State::Planned,
        State::Done,
        State::NotDone,
        State::Waiting,
        State::Carried,
        State::Dropped,
    ];
    for st in order {
        let group: Vec<&Task> = tasks.iter().filter(|t| t.state == st).collect();
        if group.is_empty() {
            continue;
        }
        println!("   [{}]", st.label_ja());
        for t in group {
            let overdue = match (&t.due, st.is_open()) {
                (Some(d), true) if d.as_str() < date => "  !! 期限超過",
                _ => "",
            };
            let reason = t
                .state_reason
                .as_ref()
                .map(|r| format!("  理由: {r}"))
                .unwrap_or_default();
            println!(
                "     {}  {}{}{}{}",
                short(&t.id),
                t.title,
                if !preview["brief"]["jobs"][&t.id].is_null() { format!("{} [AI依頼を確認]",meta(t)) }
                else if t.state.is_open() && blocked.contains(&t.id) { format!("{} [相手待ち]", meta(t)) } else { meta(t) },
                overdue,
                reason
            );
        }
    }
    let cands = store.open_candidates()?;
    if !cands.is_empty() {
        let stale = cands
            .iter()
            .filter(|c| days_since(&c.created_at) >= CANDIDATE_STALE_DAYS)
            .count();
        println!(
            "   候補 {} 件が採用/却下待ち{}",
            cands.len(),
            if stale > 0 {
                format!("（うち {stale} 件が {CANDIDATE_STALE_DAYS} 日以上放置）")
            } else {
                String::new()
            }
        );
    }
    let unclosed = store.unclosed_days_before(date)?;
    if !unclosed.is_empty() {
        println!("   !! 未クローズの日があります: {}", unclosed.join(", "));
    }
    Ok(())
}

/// Resolve one task that must leave the open state. Returns false if left undecided.
fn carry_flow(store: &Store, ui: &Ui, t: &Task, date: &str) -> Result<bool> {
    let to = crate::work::carry::default_target(store, date)?;
    println!("  持ち越し先　{to}");
    if t.carried_count >= MAX_CARRY {
        println!(
            "  「{}」は既に {} 回持ち越されています。",
            t.title, t.carried_count
        );
        return resolve_blocked(store, ui, t, &to);
    }
    let Some(reason) = ui.text("持ち越す理由") else {
        return Ok(false);
    };
    match store.carry_over(&t.id, &reason, &to, None) {
        Ok(n) => {
            println!("  -> {to} に持ち越し（{}回目）", n.carried_count);
            Ok(true)
        }
        Err(e) if e.downcast_ref::<CarryBlocked>().is_some() => resolve_blocked(store, ui, t, &to),
        Err(e) => Err(e),
    }
}

/// Invariant 3: split / drop / reschedule.
fn resolve_blocked(store: &Store, ui: &Ui, t: &Task, to: &str) -> Result<bool> {
    let chosen=if crate::work::jobs::active(store)?.contains_key(&t.id) {
        // Only a deadline change can carry an active delegation past its limit.
        let q=Question::job_pending(t);
        if ui.choose(&q.question,&option_labels(&q))==Some(1) { Some(2) } else { None }
    } else {
        let q = Question::carry_blocked(t);
        ui.choose(&q.question, &option_labels(&q))
    };
    match chosen {
        Some(0) => {
            let mut titles = Vec::new();
            loop {
                let Some(s) = ui.line(&format!(
                    "分割後のタスク {}（空行で終了）",
                    titles.len() + 1
                )) else {
                    return Ok(false);
                };
                if s.is_empty() {
                    if titles.len() >= 2 {
                        break;
                    }
                    println!("  2 つ以上に分けてください");
                    continue;
                }
                titles.push(s);
            }
            let news = store.split(&t.id, &titles, "持ち越し上限", to)?;
            println!("  -> {} 件に分割し {to} の予定にしました", news.len());
            Ok(true)
        }
        Some(1) => {
            let Some(r) = ui.text("取り下げる理由") else {
                return Ok(false);
            };
            store.transition(&t.id, State::Dropped, Some(&r), None)?;
            println!("  -> 取り下げ");
            Ok(true)
        }
        Some(2) => {
            let due = loop {
                let Some(d) = ui.text("新しい期限 (YYYY-MM-DD)") else {
                    return Ok(false);
                };
                if parse_date(&d).is_ok() {
                    break d;
                }
                println!("  日付の形式が違います");
            };
            let Some(r) = ui.text("持ち越す理由") else {
                return Ok(false);
            };
            store.carry_over(&t.id, &r, to, Some(&due))?;
            println!("  -> 期限を {due} にして {to} に持ち越し（回数はリセット）");
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Jev may label an unknown node. The line is a hint; only `revise` writes an edge.
fn print_jev_hints(store: &Store, date: &str) {
    let cfg = crate::config::load();
    if !cfg.jev.mode.eq_ignore_ascii_case("on") {
        return;
    }
    if !crate::jev::ready(&cfg.jev.mode, &cfg.jev.route) {
        return;
    }
    let mut decider = crate::jev::HttpDecider {
        route: crate::jev::route_of(&cfg.jev.route),
        timeout_ms: cfg.jev.timeout_ms,
    };
    let min = cfg.jev.commit_confidence.unwrap_or(0.0);
    let Ok(rows) = crate::jev::propose_unknown(store, date, &mut decider, min) else {
        return;
    };
    for row in rows {
        println!(
            "  新しい節: {} -> {} ({})",
            row.title, row.choice, row.confidence
        );
    }
    let tasks = match crate::order::day_tasks(store, date) {
        Ok(tasks) => tasks,
        Err(_) => return,
    };
    let spans = crate::order::spans_from_events(&store.events_for_day(date).unwrap_or_default());
    if let Some((a, b)) = crate::order::first_open_tie(date, &tasks, &spans) {
        if crate::graph::saved_first(store, &a.title, &b.title)
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
        if let Some(choice) = crate::jev::tie_hint(&mut decider, a, b) {
            let other = if choice == a.title {
                &b.title
            } else {
                &a.title
            };
            println!("  順番のヒント: 「{choice}」を先に。覚えるには prefer {choice} {other}");
        }
    }
}

fn option_labels(q: &Question) -> Vec<&str> {
    q.options.iter().map(|o| o.label.as_str()).collect()
}

fn apply_observations(store: &Store, date: &str) -> Result<()> {
    let cfg = crate::config::load();
    let map = crate::observe::load_map(&cfg.observe)?;
    crate::observe::apply_day(store, date, &map, chrono::Utc::now())?;
    Ok(())
}

/// Evening: every open task becomes done / not_done / carried / dropped, then the day closes.
pub fn close_ritual(store: &Store, ui: &Ui, date: &str) -> Result<Outcome> {
    crate::intake::link(store);
    apply_observations(store, date)?;
    graph::apply_known_tasks(store, date)?;
    crate::jev::grow_if_configured(store, date)?;
    print_jev_hints(store, date);
    let open = crate::order::day_tasks(store, date)?
        .into_iter()
        .filter(|t| t.state.is_open())
        .collect::<Vec<_>>();
    println!("== {date} のクローズ: 未確定 {} 件", open.len());
    commitment_ritual(store, ui, date)?;
    let links = crate::commitment::blockers(store)?;
    let jobs = crate::work::jobs::active(store)?;
    for t in open {
        if jobs.contains_key(&t.id) {
            if t.carried_count >= MAX_CARRY {
                resolve_blocked(store,ui,&t,&crate::work::carry::default_target(store, date)?)?;
            } else {
                let q=Question::job_pending(&t);
                if ui.choose(&q.question,&option_labels(&q))==Some(1) {
                    carry_flow(store,ui,&t,date)?;
                }
            }
            continue;
        }
        let q = Question::close_or_wait(&t, links.get(&t.id));
        let labels = option_labels(&q);
        if let Some(waiting) = links.get(&t.id) {
            match ui.choose(&q.question, &labels) {
                Some(0) => {
                    store.continue_waiting(&t.id, waiting)?;
                    println!("  -> 相手待ち継続。持ち越し回数は変わりません");
                }
                Some(2) => {
                    if let Some(r) = ui.text("取り下げる理由") {
                        store.transition(&t.id, State::Dropped, Some(&r), None)?;
                    }
                }
                _ => {}
            }
            continue;
        }
        match ui.choose(&q.question, &labels) {
            None => {},
            Some(0) => {
                store.transition(&t.id, State::Done, None, None)?;
                println!("  -> 完了");
            }
            Some(1) => {
                if let Some(r) = ui.text("未完了の理由") {
                    store.transition(&t.id, State::NotDone, Some(&r), None)?;
                    println!("  -> 未完了");
                }
            },
            Some(2) => {
                carry_flow(store, ui, &t, date)?;
            }
            Some(_) => {
                if let Some(r) = ui.text("取り下げる理由") {
                    store.transition(&t.id, State::Dropped, Some(&r), None)?;
                    println!("  -> 取り下げ");
                }
            },
        }
    }
    let status = store.close_day_with_journal(date)?;
    let pending = status.pending_count();
    println!();
    if status.already_closed {
        println!("{date} はクローズ済みです。元の終了日時は維持します。");
        if pending > 0 {
            println!("閉じた後の未回答確認 {pending} 件。回答後に close を再実行してください。");
        }
    } else if status.closed {
        println!("{date} を閉じました。");
        print_day(store, date)?;
    } else {
        println!("未確定 {pending} 件。全件確定するまで {date} は閉じられません。");
    }
    Ok(if pending > 0 { Outcome::Pending(pending) } else { Outcome::Done })
}

/// Morning: close leftovers first, triage candidates, pull backlog, confirm today's plan.
pub fn plan_ritual(store: &Store, ui: &Ui, date: &str) -> Result<Outcome> {
    crate::intake::link(store);
    for d in store.unclosed_days_before(date)? {
        if store.open_tasks_for_day(&d)?.is_empty()
            && crate::commitment::due_count(store, &crate::commitment::day_cutoff(&d)?)? == 0
        {
            let status = store.close_day_with_journal(&d)?;
            if status.pending_count() > 0 {
                return Ok(Outcome::Pending(status.pending_count()));
            }
            continue;
        }
        println!("!! {d} が未確定のままです。先に確定します。");
        if let Outcome::Pending(n) = close_ritual(store, ui, &d)? {
            return Ok(Outcome::Pending(n));
        }
        println!();
    }

    apply_observations(store, date)?;
    graph::apply_known_candidates(store, date)?;
    graph::apply_known_tasks(store, date)?;
    crate::jev::grow_if_configured(store, date)?;

    let mut pending = commitment_ritual(store, ui, date)?;

    let mut cands = store.open_candidates()?;
    cands.sort_by_key(|c| std::cmp::Reverse(days_since(&c.created_at) >= CANDIDATE_STALE_DAYS));
    if !cands.is_empty() {
        println!("== 候補 {} 件", cands.len());
    }
    for c in cands {
        let q = Question::candidate(&c, date);
        let labels = option_labels(&q);
        match ui.choose(&q.question, &labels) {
            None => pending += 1,
            Some(0) => {
                store.accept_candidate(&c.id, Some(date))?;
                println!("  -> 今日の予定");
            }
            Some(1) => {
                store.accept_candidate(&c.id, None)?;
                println!("  -> 未計画");
            }
            Some(2) => {
                store.reject_candidate(&c.id)?;
                println!("  -> 却下");
            }
            Some(_) => {}
        }
    }

    let backlog = store.backlog()?;
    let blocked = crate::commitment::blocked_task_ids(store)?;
    if !backlog.is_empty() {
        println!();
        println!("== 未計画 {} 件", backlog.len());
    }
    for t in backlog {
        if blocked.contains(&t.id) { continue; }
        let q = Question::backlog(&t, date);
        let labels = option_labels(&q);
        if let Some(0) = ui.choose(&q.question, &labels) {
            store.schedule(&t.id, date)?;
            println!("  -> 今日の予定");
        }
    }

    println!();
    let (revision, n) = store.read_snapshot(|| {
        print_day(store, date)?;
        Ok((store.plan_revision(date)?, store.open_tasks_for_day(date)?.len()))
    })?;
    if pending > 0 {
        println!();
        println!("未回答 {pending} 件。回答後に plan を再実行してください。");
        return Ok(Outcome::Pending(pending));
    }
    let q = Question::confirm_plan(date, n, &revision);
    let labels = option_labels(&q);
    match ui.choose(&q.question, &labels) {
        Some(0) => {
            if let Err(error) = store.confirm_plan(date, Some(&revision)) {
                if let Some(blocked) = error.downcast_ref::<crate::store::PlanConfirmationBlocked>() {
                    println!("{}", blocked.message);
                    return Ok(Outcome::Pending(blocked.pending_count));
                }
                return Err(error);
            }
            println!("確定しました。");
            Ok(Outcome::Done)
        }
        _ => Ok(Outcome::Pending(1)),
    }
}

/// Midday: untouched tasks get a decision.
pub fn check_ritual(store: &Store, ui: &Ui, date: &str) -> Result<Outcome> {
    crate::intake::link(store);
    apply_observations(store, date)?;
    graph::apply_known_tasks(store, date)?;
    crate::jev::grow_if_configured(store, date)?;
    let open = crate::order::day_tasks(store, date)?
        .into_iter()
        .filter(|t| t.state.is_open())
        .collect::<Vec<_>>();
    let doing: Vec<&Task> = open
        .iter()
        .filter(|t| t.state == State::InProgress)
        .collect();
    let untouched: Vec<&Task> = open.iter().filter(|t| t.state == State::Planned).collect();
    println!(
        "== {date} の途中確認: 未着手 {} 件 / 進行中 {} 件",
        untouched.len(),
        doing.len()
    );
    for t in &doing {
        println!("   進行中  {}  {}{}", short(&t.id), t.title, meta(t));
    }
    let mut pending = commitment_ritual(store, ui, date)?;
    crate::capacity::plan(store,date)?.describe(store,false)?;
    let checks=store.read_snapshot(||crate::work::brief::checks(store,date))?;
    for t in untouched {
        if checks[&t.id]["answered"]!=false { continue; }
        let q = Question::check_task(t,&checks[&t.id]["revision"]);
        let labels = option_labels(&q);
        match ui.choose(&q.question, &labels) {
            None => pending += 1,
            Some(0) => {
                let mut args=q.options[0].args.clone();
                args["confirmed"]=serde_json::json!(true);
                crate::work::dispatch(store,"work_check",&args)?;
            }
            Some(1) => {
                store.transition(&t.id, State::InProgress, None, None)?;
                println!("  -> 進行中");
            }
            Some(2) => {
                if !carry_flow(store, ui, t, date)? {
                    pending += 1;
                }
            }
            Some(_) => match ui.text("取り下げる理由") {
                Some(r) => {
                    store.transition(&t.id, State::Dropped, Some(&r), None)?;
                    println!("  -> 取り下げ");
                }
                None => pending += 1,
            },
        }
    }
    if pending > 0 {
        return Ok(Outcome::Pending(pending));
    }
    Ok(Outcome::Done)
}

/// Weekly: numbers, repeat offenders, a note.
pub fn retro_ritual(store: &Store, ui: &Ui, date: &str) -> Result<Outcome> {
    let report = crate::weekly::report(store, date)?;
    let now = &report["totals"];
    let prev = &report["previous"]["totals"];
    let display = |v: &serde_json::Value, unit: &str| {
        v.as_i64()
            .map_or_else(|| "—".to_string(), |n| format!("{n}{unit}"))
    };
    println!(
        "== 振り返り {} 〜 {}",
        report["from"].as_str().unwrap_or(""),
        report["to"].as_str().unwrap_or("")
    );
    println!(
        "   予定 {}  完了 {}  未完了 {}  持ち越し {}  取り下げ {}  相手待ち継続 {}  未確定 {}",
        now["planned"],
        now["done"],
        now["not_done"],
        now["carried"],
        now["dropped"],
        now["waiting"],
        now["open"]
    );
    println!("   選択週 / 前週");
    for (label, path, unit) in [
        ("予定全体の完了率", "/plan_completion_pct", "%"),
        ("確定分の完了率", "/done_rate_pct", "%"),
        ("持ち越し", "/carried", "件"),
        ("期限超過", "/overdue", "件"),
        ("確認時刻の到来", "/commitments/due_checks", "件"),
        ("集計時点の未確認", "/commitments/outstanding_checks", "件"),
        ("初回返答までの平均", "/commitments/average_reply_min", "分"),
        ("初回返答の件数", "/commitments/first_replies", "件"),
        ("自動判断の修正率", "/learning/correction_pct", "%"),
        ("評価済みの誤り率", "/learning/error_pct", "%"),
        ("本人が評価した件数", "/learning/reviewed", "件"),
    ] {
        let get = |v: &serde_json::Value| {
            display(v.pointer(path).unwrap_or(&serde_json::Value::Null), unit)
        };
        println!("   {label}　{} / {}", get(now), get(prev));
    }
    println!("   日付         予定  完了  未完了  持越  取下  待ち");
    for d in report["by_day"].as_array().into_iter().flatten() {
        println!(
            "   {}  {:>4}  {:>4}  {:>6}  {:>4}  {:>4}  {:>4}",
            d["date"].as_str().unwrap_or(""),
            d["count"],
            d["done"],
            d["not_done"],
            d["carried"],
            d["dropped"],
            d["waiting"]
        );
    }
    for t in report["repeat_offenders"].as_array().into_iter().flatten() {
        println!(
            "   持ち越し {}回  {}  [{}]",
            t["carried_count"],
            t["title"].as_str().unwrap_or(""),
            State::parse(t["state"].as_str().unwrap_or("")).map_or("", State::label_ja)
        );
    }
    for text in report["actions"].as_array().into_iter().flatten() {
        println!("   提案　{}", text.as_str().unwrap_or(""));
    }
    if let Some(note) = report["note"].as_str() {
        println!("   メモ　{note}");
    }

    let mut pending = 0usize;
    let blocked = store.blocked_carry_tasks()?;
    if !blocked.is_empty() {
        println!();
        println!(
            "== {MAX_CARRY} 回以上持ち越したタスク {} 件。方針を決めてください。",
            blocked.len()
        );
    }
    for t in blocked {
        println!();
        println!("   {}  {}{}", short(&t.id), t.title, meta(&t));
        let to = crate::work::carry::default_target(store, t.plan_date.as_deref().unwrap_or(date))?;
        if !resolve_blocked(store, ui, &t, &to)? {
            pending += 1;
        }
    }

    if let Some(note) = ui.line("振り返りメモ（空でも可）") {
        if !note.is_empty() {
            crate::weekly::save_note(
                store,
                &serde_json::json!({
                    "date":date,"previous_note":report["note"],"note":note,"confirmed":true
                }),
            )?;
            println!("  -> 記録しました");
        }
    }
    if pending > 0 {
        return Ok(Outcome::Pending(pending));
    }
    Ok(Outcome::Done)
}
