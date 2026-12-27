//! External evidence. A task becomes done only when a source says it is closed.

use std::collections::BTreeMap;

use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::State;
use crate::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sight {
    Closed,
    Open,
}

#[derive(Deserialize)]
struct Row {
    source_ref: String,
    state: String,
}

pub fn parse_fixture(text: &str) -> Result<BTreeMap<String, Sight>> {
    let rows: Vec<Row> = serde_json::from_str(text)?;
    let mut map = BTreeMap::new();
    for row in rows {
        let sight = match row.state.as_str() {
            "closed" | "merged" => Sight::Closed,
            "open" => Sight::Open,
            other => return Err(anyhow!("未知の観測状態: {other}")),
        };
        map.insert(row.source_ref, sight);
    }
    Ok(map)
}

pub fn lookup(map: &BTreeMap<String, Sight>, source_ref: Option<&str>) -> Option<Sight> {
    source_ref.and_then(|key| map.get(key).copied())
}

pub fn load_map(cfg: &crate::config::ObserveConfig) -> Result<BTreeMap<String, Sight>> {
    if cfg.fixture.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let text = std::fs::read_to_string(&cfg.fixture)?;
    parse_fixture(&text)
}

pub fn apply(store: &Store, date: &str, map: &BTreeMap<String, Sight>) -> Result<usize> {
    let mut n = 0;
    let protected = crate::commitment::protected_task_ids(store)?;
    for t in store.open_tasks_for_day(date)? {
        if protected.contains(&t.id) { continue; }
        if lookup(map, t.source_ref.as_deref()) != Some(Sight::Closed) {
            continue;
        }
        let key = t.source_ref.clone().unwrap_or_default();
        if crate::work::source_distrusted(store, &key)? { continue; }
        let marker = format!("observe:{key}");
        store.transition_silent(&t.id, State::Done, None, Some(&marker))?;
        store.mark_observed(&t.id, &key)?;
        n += 1;
    }
    Ok(n)
}

pub fn meeting_ended(source_ref: &str, events: &[crate::model::Event], now: DateTime<Utc>) -> bool {
    let Some(rest) = source_ref
        .strip_prefix("outlook:cal:")
        .or_else(|| source_ref.strip_prefix("graph:cal:"))
    else {
        return false;
    };
    let Some(id) = rest.strip_suffix(":prep") else {
        return false;
    };
    events.iter().any(|event| {
        if event.entry_id != id && event.entry_id != format!("dayloop:continuation:{}:{id}", event.date) {
            return false;
        }
        match (
            DateTime::parse_from_rfc3339(&event.start),
            DateTime::parse_from_rfc3339(&event.end),
        ) {
            (Ok(start), Ok(end)) => start <= end && end <= now,
            _ => false,
        }
    })
}

pub fn apply_day(
    store: &Store,
    date: &str,
    map: &BTreeMap<String, Sight>,
    now: DateTime<Utc>,
) -> Result<usize> {
    let map = with_github(store, date, map);
    let mut n = apply(store, date, &map)?;
    let events = store.events_for_day(date)?;
    let protected = crate::commitment::protected_task_ids(store)?;
    for t in store.open_tasks_for_day(date)? {
        if protected.contains(&t.id) { continue; }
        let Some(source_ref) = t.source_ref.as_deref() else {
            continue;
        };
        if !meeting_ended(source_ref, &events, now) || crate::work::source_distrusted(store, source_ref)? {
            continue;
        }
        let marker = format!("observe:{source_ref}");
        store.transition_silent(&t.id, State::Done, None, Some(&marker))?;
        store.mark_observed(&t.id, source_ref)?;
        n += 1;
    }
    Ok(n)
}

fn with_github(store: &Store, date: &str, map: &BTreeMap<String, Sight>) -> BTreeMap<String, Sight> {
    let mut map = map.clone();
    let sources = crate::privacy::current().sources;
    let Ok(tasks) = store.open_tasks_for_day(date) else {
        return map;
    };
    for task in tasks {
        let Some(key) = task.source_ref else {
            continue;
        };
        if map.contains_key(&key) {
            continue;
        }
        let sight = match key.split(':').next() {
            Some("github") if sources.contains("github") => crate::github::credential(store)
                .and_then(|token| crate::github::fetch_sight_with(&key, &token)),
            Some("jira") if sources.contains("jira") => crate::jira::fetch_sight(&key),
            Some("devops") if sources.contains("devops") => crate::devops::fetch_sight(&key),
            _ => None,
        };
        if let Some(sight) = sight {
            map.insert(key, sight);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_and_merged_are_closed() {
        let text = r#"[
            {"source_ref":"ticket:ABC-1","state":"closed"},
            {"source_ref":"github:pr:dayloop#7","state":"merged"},
            {"source_ref":"ticket:ABC-2","state":"open"}
        ]"#;
        let map = parse_fixture(text).unwrap();
        assert_eq!(map.get("ticket:ABC-1"), Some(&Sight::Closed));
        assert_eq!(map.get("github:pr:dayloop#7"), Some(&Sight::Closed));
        assert_eq!(map.get("ticket:ABC-2"), Some(&Sight::Open));
    }

    #[test]
    fn unknown_state_is_rejected() {
        let text = r#"[{"source_ref":"ticket:ABC-3","state":"done"}]"#;
        assert!(parse_fixture(text).is_err());
    }
}
