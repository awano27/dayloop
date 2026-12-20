//! Meeting notes. A generator emits statements, then a closed set decides
//! which of them are task candidates.

use anyhow::Result;
use std::{collections::BTreeMap, path::Path};

use super::recap::{action_body, heading, Section};
use crate::store::Store;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MinuteLine {
    Action(String),
    Info,
    Ignore,
}

pub fn classify(text: &str) -> Vec<MinuteLine> {
    text.lines().map(classify_line).collect()
}

pub fn classify_line(line: &str) -> MinuteLine {
    let line = line.trim();
    for (prefix, action) in [
        ("決定", true),
        ("TODO", true),
        ("アクション", true),
        ("共有", false),
        ("情報", false),
    ] {
        let Some(rest) = line.strip_prefix(prefix) else {
            continue;
        };
        let rest = rest.trim_start();
        let body = if let Some(rest) = rest.strip_prefix(':') {
            rest.trim()
        } else if let Some(rest) = rest.strip_prefix('：') {
            rest.trim()
        } else {
            continue;
        };
        if body.is_empty() {
            return MinuteLine::Ignore;
        }
        return if action {
            MinuteLine::Action(body.to_string())
        } else {
            MinuteLine::Info
        };
    }
    MinuteLine::Ignore
}

pub fn read_minutes(text: &str) -> Vec<MinuteLine> {
    let mut section = Section::Other;
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(next) = heading(line) {
            section = next;
            continue;
        }
        match classify_line(line) {
            MinuteLine::Ignore => {}
            other => {
                out.push(other);
                continue;
            }
        }
        let bullet = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .map(str::trim)
            .filter(|body| !body.is_empty());
        let item = match section {
            Section::Decision => bullet.map(|body| MinuteLine::Action(body.to_owned())),
            Section::Actions => action_body(line).map(|body| MinuteLine::Action(body.to_owned())),
            Section::Share => bullet.map(|_| MinuteLine::Info),
            Section::Other => None,
        };
        out.push(item.unwrap_or(MinuteLine::Ignore));
    }
    out
}

pub trait DecisionSource {
    fn statements(&mut self, text: &str) -> Vec<String>;
}

pub fn from_source(source: &mut dyn DecisionSource, text: &str) -> Vec<MinuteLine> {
    source
        .statements(text)
        .iter()
        .filter_map(|line| match classify_line(line) {
            MinuteLine::Ignore => None,
            other => Some(other),
        })
        .collect()
}

/// Lines the rules already classified stay as they are.
/// Each remaining line is one closed choice: 決定, 共有, or 無視.
pub fn judge_ignored(
    text: &str,
    decider: &mut dyn crate::jev::Decider,
    floor: f64,
) -> Vec<MinuteLine> {
    let choices = vec!["決定".to_string(), "共有".to_string(), "無視".to_string()];
    let ruled = read_minutes(text);
    let raws: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && heading(line).is_none())
        .collect();
    ruled
        .into_iter()
        .zip(raws)
        .map(|(line, raw)| match line {
            MinuteLine::Ignore => {
                let body = raw.trim_start_matches(['-', '*']).trim();
                if body.is_empty() {
                    MinuteLine::Ignore
                } else {
                    judge_one(decider, &choices, floor, body)
                }
            }
            other => other,
        })
        .collect()
}

fn judge_one(
    decider: &mut dyn crate::jev::Decider,
    choices: &[String],
    floor: f64,
    body: &str,
) -> MinuteLine {
    let floor=floor.max(crate::jev::DEFAULT_FLOOR);
    match decider.decide_for(crate::jev::Input::Minutes, body, choices) {
        crate::jev::JevOutcome::Answer { choice, confidence }
            if confidence >= floor && choice == "決定" =>
        {
            MinuteLine::Action(body.to_string())
        }
        crate::jev::JevOutcome::Answer { choice, confidence }
            if confidence >= floor && choice == "共有" =>
        {
            MinuteLine::Info
        }
        _ => MinuteLine::Ignore,
    }
}

#[derive(Default)]
pub struct MinuteReport {
    pub actions: usize,
    pub skipped: usize,
    pub info: usize,
    pub ignored: usize,
}

pub fn ingest(store: &Store, text: &str) -> Result<MinuteReport> {
    // Anonymous input has no document identity. Preserve the original API and
    // its replay keys without attributing old rows to an arbitrary file.
    save_lines(store, parse(text), None)
}

fn parse(text: &str) -> Vec<MinuteLine> {
    let cfg = crate::config::load();
    if cfg.minutes.generator.eq_ignore_ascii_case("llm") && jev_ready(&cfg) {
        let mut decider = crate::jev::HttpDecider {
            route: crate::jev::route_of(&cfg.jev.route),
            timeout_ms: cfg.jev.timeout_ms,
        };
        let floor = cfg
            .jev
            .commit_confidence
            .unwrap_or(crate::jev::DEFAULT_FLOOR);
        judge_ignored(text, &mut decider, floor)
    } else {
        read_minutes(text)
    }
}

// Stable FNV-1a identifiers, not credentials. Keep paths and the raw note
// out of source_ref; only the display name travels with a candidate or task.
fn fingerprint(bytes: &[u8]) -> u128 {
    bytes
        .iter()
        .fold(0x6c62272e07bb014262b821756295c58d, |hash, &byte| {
            (hash ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013b)
        })
}

struct Document {
    id: u128,
    name: String,
    inbox_recap: bool,
}

/// Both CLI and inbox imports use the same document and item identities.
/// The inbox is portable with a restored ledger. Outside it, two identically
/// named files in different directories are distinct documents.
pub fn ingest_file(store: &Store, path: &Path) -> Result<MinuteReport> {
    let path = path.canonicalize()?;
    let raw = std::fs::read_to_string(&path)?;
    let text = if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("html" | "htm")
    ) {
        super::strip_tags(&raw)
    } else {
        raw
    };
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let inbox = crate::paths::inbox_dir().canonicalize().ok();
    let in_inbox = inbox
        .as_deref()
        .is_some_and(|dir| path.parent() == Some(dir));
    let id = if in_inbox {
        fingerprint(format!("inbox/{name}").as_bytes())
    } else {
        fingerprint(path.as_os_str().as_encoded_bytes())
    };
    // Preserve deterministic local parsing for meeting recaps, including
    // their inline labels, decisions and non-action sections in source order.
    let has_recap = text.lines().any(|line| heading(line) == Some(Section::Actions));
    let document = Document {
        id,
        name,
        inbox_recap: in_inbox && has_recap,
    };
    let lines = if has_recap {
        read_minutes(&text)
    } else {
        parse(&text)
    };
    save_lines(store, lines, Some(document))
}

fn save_lines(
    store: &Store,
    lines: Vec<MinuteLine>,
    document: Option<Document>,
) -> Result<MinuteReport> {
    store.write_atomic(|| {
        let mut report = MinuteReport::default();
        let mut occurrences = BTreeMap::<String, usize>::new();
        for (i, line) in lines.into_iter().enumerate() {
            let title = match line {
                MinuteLine::Action(title) => title,
                MinuteLine::Info => {
                    report.info += 1;
                    continue;
                }
                MinuteLine::Ignore => {
                    report.ignored += 1;
                    continue;
                }
            };
            let source_ref = if let Some(doc) = &document {
                // An inserted paragraph must not turn every later action into
                // a new one. Repeated actions in one document remain distinct.
                let n = occurrences.entry(title.clone()).or_default();
                *n += 1;
                if doc.inbox_recap && *n == 1 {
                    // The old recap importer already stored the inbox basename.
                    let old = format!("minutes:{}:{title}", doc.name);
                    let seen: bool = store.connection().query_row(
                        "SELECT EXISTS(SELECT 1 FROM candidates WHERE source_ref=?1
                         UNION ALL SELECT 1 FROM rejected_refs WHERE source_ref=?1)",
                        [old],
                        |row| row.get(0),
                    )?;
                    if seen {
                        report.skipped += 1;
                        continue;
                    }
                }
                format!(
                    "minutes:file:{:032x}:{:032x}-{n}:{}",
                    doc.id,
                    fingerprint(title.as_bytes()),
                    doc.name
                )
            } else {
                format!("minutes:{i}:{title}")
            };
            if store
                .add_candidate(&title, "meeting", Some(&source_ref))?
                .is_some()
            {
                report.actions += 1;
            } else {
                report.skipped += 1;
            }
        }
        Ok(report)
    })
}

fn jev_ready(cfg: &crate::config::Config) -> bool {
    crate::privacy::ai_allowed(&cfg.jev.route, true)
        && crate::jev::ready(&cfg.jev.mode, &cfg.jev.route)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_split_action_info_and_noise() {
        let text = "決定: 見積を直す\n共有: 来週は休会\nこんにちは\nTODO：会場を押さえる\n";
        let lines = classify(text);
        assert_eq!(
            lines,
            vec![
                MinuteLine::Action("見積を直す".into()),
                MinuteLine::Info,
                MinuteLine::Ignore,
                MinuteLine::Action("会場を押さえる".into()),
            ]
        );
    }

    struct Script {
        lines: Vec<String>,
    }

    impl DecisionSource for Script {
        fn statements(&mut self, _text: &str) -> Vec<String> {
            self.lines.clone()
        }
    }

    #[test]
    fn an_unmarked_line_becomes_an_action_only_when_jev_says_so() {
        struct Pick;
        impl crate::jev::Decider for Pick {
            fn decide(&mut self, _: &str, _: &[String]) -> crate::jev::JevOutcome {
                panic!("minutes require body consent")
            }
            fn decide_for(
                &mut self, input: crate::jev::Input, state: &str, _choices: &[String],
            ) -> crate::jev::JevOutcome {
                assert_eq!(input, crate::jev::Input::Minutes);
                if state == "見積を直す" {
                    crate::jev::JevOutcome::Answer {
                        choice: "決定".into(),
                        confidence: 0.9,
                    }
                } else {
                    crate::jev::JevOutcome::Answer {
                        choice: "無視".into(),
                        confidence: 0.9,
                    }
                }
            }
        }
        let lines = judge_ignored("見積を直す\n雑談\n", &mut Pick, 0.5);
        assert_eq!(
            lines,
            vec![MinuteLine::Action("見積を直す".into()), MinuteLine::Ignore]
        );
    }

    #[test]
    fn model_lines_outside_the_closed_set_are_dropped() {
        let mut source = Script {
            lines: vec!["決定: 見積を直す".into(), "来週よろしく".into()],
        };
        let lines = from_source(&mut source, "本文");
        assert_eq!(lines, vec![MinuteLine::Action("見積を直す".into())]);
    }
}
