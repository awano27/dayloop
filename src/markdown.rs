//! Daily Markdown mirror. The person can edit it by hand; `import` pulls edits back.

use anyhow::Result;

use crate::model::State;
use crate::paths;
use crate::store::{Store, CANDIDATE_STALE_DAYS};
use crate::util::{days_since, hhmm};

// Imported text is content. Keep it on its own row and prevent it from
// introducing an editable task, section or a second identity on re-import.
fn inline(s: &str) -> String {
    s.replace(['\r','\n'], " ").replace('<', "&lt;").replace('>', "&gt;")
}

/// Routine refreshes preserve historical journals, including hand edits.
/// Explicit export and first closure deliberately use `export` instead.
pub fn export_if_open(store: &Store, date: &str) -> Result<()> {
    store.journal_refresh(|| {
        if store.get_day(date)?.and_then(|day| day.closed_at).is_none() {
            export(store, date)?;
        }
        Ok(())
    })
}

pub fn export(store: &Store, date: &str) -> Result<std::path::PathBuf> {
    let day = store.get_day(date)?;
    let tasks = store.tasks_for_day(date)?;
    let cands = store.open_candidates()?;
    let mut out = String::new();
    out.push_str(&format!("# {date}\n\n"));
    out.push_str("<!-- dayloop: 手で編集できます。[x] を付けた行は `dayloop import` で完了になります。\n");
    out.push_str("     「今日のタスク」に `- [ ] 新しい行` を足すと新規タスクになります。 -->\n\n");

    let events = store.events_for_day(date)?;
    if !events.is_empty() {
        out.push_str("## 今日の予定\n");
        for e in &events {
            let loc = e.location.as_deref().map(|l| format!("（{l}）")).unwrap_or_default();
            out.push_str(&format!(
                "- {}-{} {}{}\n",
                hhmm(&e.start),
                hhmm(&e.end),
                inline(&e.subject),
                inline(&loc)
            ));
        }
        out.push('\n');
    }

    out.push_str("## 今日のタスク\n");
    let open: Vec<_> = tasks.iter().filter(|t| t.state.is_open()).collect();
    let done: Vec<_> = tasks.iter().filter(|t| t.state == State::Done).collect();
    let other: Vec<_> = tasks
        .iter()
        .filter(|t| !t.state.is_open() && t.state != State::Done)
        .collect();
    if tasks.is_empty() {
        out.push_str("- [ ] \n");
    }
    for t in open {
        let mark = if t.state == State::InProgress { "着手中 " } else { "" };
        out.push_str(&format!("- [ ] {mark}{}{} <!-- id:{} -->\n", inline(&t.title), meta(t), t.id));
    }
    for t in done {
        out.push_str(&format!("- [x] {}{} <!-- id:{} -->\n", inline(&t.title), meta(t), t.id));
    }
    for t in other {
        let reason = inline(t.state_reason.as_deref().unwrap_or(""));
        out.push_str(&format!(
            "- [-] {}: {}{} ({reason}) <!-- id:{} -->\n",
            t.state.label_ja(),
            inline(&t.title),
            meta(t),
            t.id
        ));
    }

    if !cands.is_empty() {
        out.push_str("\n## 候補（採用 / 却下待ち）\n");
        for c in cands {
            let age = days_since(&c.created_at);
            let stale = if age >= CANDIDATE_STALE_DAYS { " **放置**" } else { "" };
            out.push_str(&format!(
                "- {} （{}、{age}日前）{stale} <!-- cand:{} -->\n",
                inline(&c.title), inline(&c.source), c.id
            ));
        }
    }

    out.push_str("\n## 状態\n");
    match &day {
        Some(d) => {
            out.push_str(&format!(
                "- 計画確定: {}\n",
                d.plan_confirmed_at.as_deref().map(hhmm).unwrap_or("未")
            ));
            out.push_str(&format!(
                "- クローズ: {}\n",
                d.closed_at.as_deref().map(hhmm).unwrap_or("未")
            ));
            if let Some(n) = &d.retro_note {
                out.push_str(&format!("- 振り返り: {}\n", inline(n)));
            }
        }
        None => {
            out.push_str("- 計画確定: 未\n- クローズ: 未\n");
        }
    }

    let path = paths::day_md_path(date);
    std::fs::write(&path, out)?;
    Ok(path)
}

fn meta(t: &crate::model::Task) -> String {
    let mut m = Vec::new();
    if let Some(d) = &t.due {
        m.push(format!("期限 {}", inline(d)));
    }
    if t.carried_count > 0 {
        m.push(format!("持ち越し{}回", t.carried_count));
    }
    if m.is_empty() {
        String::new()
    } else {
        format!(" ({})", m.join("・"))
    }
}

pub struct ImportReport {
    pub completed: usize,
    pub added: usize,
}

/// Apply hand edits: `[x]` completes an open task; new `- [ ]` lines become tasks.
pub fn import(store: &Store, date: &str) -> Result<ImportReport> {
    let path = paths::day_md_path(date);
    let text = std::fs::read_to_string(&path)?;
    let mut in_tasks = false;
    let mut completed_ids = Vec::new();
    let mut additions = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.starts_with("## ") {
            in_tasks = line.starts_with("## 今日のタスク");
            continue;
        }
        if !in_tasks {
            continue;
        }
        let Some(rest) = line.strip_prefix("- [") else { continue };
        let Some(mark) = rest.chars().next() else { continue };
        let body = rest.get(2..).unwrap_or("").trim();
        let (title_part, id) = match body.find("<!-- id:") {
            Some(i) => {
                let Some(end) = body[i + 8..].find("-->") else {
                    anyhow::bail!("Markdown の task ID コメントが閉じていません: {line}");
                };
                let id = body[i + 8..i + 8 + end].trim().to_string();
                (body[..i].trim().to_string(), Some(id))
            }
            None => (body.to_string(), None),
        };
        match (mark, id) {
            ('x' | 'X', Some(id)) if !id.is_empty() => completed_ids.push(id),
            ('x' | 'X', _) => anyhow::bail!("完了行に task ID がありません: {line}"),
            (' ', None) if !title_part.is_empty() => {
                additions.push(title_part);
            }
            _ => {}
        }
    }
    let (completed, added) = store.apply_markdown_import(date, &completed_ids, &additions)?;
    Ok(ImportReport { completed, added })
}
