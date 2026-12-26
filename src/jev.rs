//! Jev is asked only when the decision graph has no edge.
//! Automatic daily actions require an allowed choice, a current snapshot, and sufficient confidence.

use anyhow::Result;

use crate::graph::{self, Situation};
use crate::model::Task;
use crate::store::Store;

#[derive(Debug, Clone, PartialEq)]
pub enum JevOutcome {
    Answer { choice: String, confidence: f64 },
    Unavailable,
}

pub trait Decider {
    fn decide(&mut self, state: &str, choices: &[String]) -> JevOutcome;

    /// Injected local judges need no permission. Only the HTTP implementation
    /// uses the data category to check consent and write the audit trail.
    fn decide_for(&mut self, _input: Input, state: &str, choices: &[String]) -> JevOutcome {
        self.decide(state, choices)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Title,
    BodyTitle,
    Browser,
    Minutes,
    Capture,
}

impl Input {
    /// Imported titles can contain raw text, including for rows created by older
    /// versions. The original source and ref survive acceptance, splits and carries.
    /// A screen capture is never eligible for automatic resending, even after
    /// a previous explicit `capture --send` or when body sharing is enabled.
    fn title(source: &str, reference: Option<&str>) -> Option<Self> {
        let reference = reference.unwrap_or_default();
        if reference.starts_with("screen:") {
            return None;
        }
        if reference.starts_with("browse:") || reference.starts_with("minutes:") {
            return Some(Self::BodyTitle);
        }
        Some(match source {
            "manual" | "github" | "ticket" | "outlook" => Self::Title,
            "mail" if reference.starts_with("graph:mail:") => Self::Title,
            "meeting" if reference.starts_with("graph:cal:") => Self::Title,
            // Teams can use the latest message as a fallback title. Minutes
            // and browser imports can also have body text without a ref.
            _ => Self::BodyTitle,
        })
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::BodyTitle => "body-title",
            Self::Browser => "browser-body",
            Self::Minutes => "minutes-body",
            Self::Capture => "capture-body",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub id: String,
    pub title: String,
    pub choice: String,
    pub confidence: f64,
}

const TASK_CHOICES: &[&str] = &["done", "not_done", "carry", "drop", "ask"];
const CANDIDATE_CHOICES: &[&str] = &["today", "backlog", "shelve", "reject", "ask"];

/// Used when `commit_confidence` is unset and Jev is on.
pub const DEFAULT_FLOOR: f64 = 0.70;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepDecision {
    pub choice: Option<String>,
    pub from_graph: bool,
}

/// Graph first. Jev only when that step has no edge. A confident allowed answer becomes the next edge.
pub fn decide_step(
    store: &Store,
    key: &str,
    state: &str,
    choices: &[&str],
    decider: &mut dyn Decider,
    floor: f64,
) -> Result<StepDecision> {
    if let Some(choice) = graph::follow_step(store, key)? {
        if choices.iter().any(|item| *item == choice) {
            return Ok(StepDecision {
                choice: Some(choice),
                from_graph: true,
            });
        }
    }
    let owned: Vec<String> = choices.iter().map(|item| (*item).to_string()).collect();
    match decider.decide_for(Input::Browser, state, &owned) {
        JevOutcome::Answer { choice, confidence }
            if confidence >= floor.max(DEFAULT_FLOOR)
                && choices.iter().any(|item| *item == choice) =>
        {
            store.write_atomic(|| {
                graph::remember_step(store, key, &choice, Some("jev"))?;
                if let Some(edge) = graph::find_step(store, key)? {
                    crate::learning::log(store, &edge.id, None, "jev", Some(confidence))?;
                }
                Ok(())
            })?;
            Ok(StepDecision {
                choice: Some(choice),
                from_graph: false,
            })
        }
        _ => Ok(StepDecision {
            choice: None,
            from_graph: false,
        }),
    }
}

/// `route` が空のときの既定。
pub const TYPESAFE_ROUTE: &str = "https://api.typesafe.ai/v1/systemone";

pub fn route_of(configured: &str) -> String {
    let configured = configured.trim();
    if configured.is_empty() {
        TYPESAFE_ROUTE.to_string()
    } else {
        configured.to_string()
    }
}

/// Only process environment variables are eligible. Never read another
/// application's credentials from its configuration.
pub fn api_key() -> String {
    for name in ["DAYLOOP_JEV_API_KEY", "TYPESAFE_API_KEY"] {
        if let Ok(value) = std::env::var(name) {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return value;
            }
        }
    }
    String::new()
}

pub fn ready(mode: &str, route: &str) -> bool {
    mode.eq_ignore_ascii_case("on")
        && live_allowed()
        && crate::privacy::ai_allowed(route, false)
        && !api_key().is_empty()
}

fn live_allowed() -> bool {
    if cfg!(test) {
        return std::env::var("DAYLOOP_JEV_LIVE").ok().as_deref() == Some("1");
    }
    true
}

pub fn disposition_choices() -> Vec<String> {
    let mut choices = vec!["done".to_string(), "start".to_string(), "ask".to_string()];
    for action in ["not_done", "carry", "drop"] {
        for code in ["waiting", "blocked", "no_time", "not_needed", "too_big"] {
            choices.push(format!("{action}:{code}"));
        }
    }
    choices
}

/// Apply known edges first. Remaining open tasks are sent to `decider`.
/// Nothing here writes the ledger or the graph. `ask` and outages stay questions.
pub fn propose_unknown(
    store: &Store,
    date: &str,
    decider: &mut dyn Decider,
    min_confidence: f64,
) -> Result<Vec<Proposal>> {
    graph::apply_known_tasks(store, date)?;
    let mut out = Vec::new();
    let protected = crate::commitment::protected_task_ids(store)?;
    for t in store.open_tasks_for_day(date)? {
        if protected.contains(&t.id) {
            continue;
        }
        let sit = Situation::from_task(&t, "close");
        if graph::resolve(store, &sit)?.is_some() {
            continue;
        }
        let Some(input) = Input::title(&t.source, t.source_ref.as_deref()) else {
            continue;
        };
        let choices: Vec<String> = TASK_CHOICES.iter().map(|s| (*s).to_string()).collect();
        let state = graph::state_line(store, &sit)?;
        let proposal = match decider.decide_for(input, &state, &choices) {
            JevOutcome::Answer { choice, confidence }
                if choice != "ask"
                    && confidence >= min_confidence
                    && TASK_CHOICES.contains(&choice.as_str()) =>
            {
                Proposal {
                    id: t.id,
                    title: t.title,
                    choice,
                    confidence,
                }
            }
            _ => Proposal {
                id: t.id,
                title: t.title,
                choice: "ask".into(),
                confidence: 0.0,
            },
        };
        out.push(proposal);
    }
    Ok(out)
}

/// Ask Jev about unknown candidates and tasks, then record answers at or above `floor`.
/// `ask`, a low score, and an outage stay open for a person.
pub fn grow(store: &Store, date: &str, decider: &mut dyn Decider, floor: f64) -> Result<usize> {
    let floor = floor.max(DEFAULT_FLOOR);
    let mut n = grow_candidates(store, date, decider, floor)?;
    n += grow_tasks(store, date, decider, floor)?;
    n += grow_order(store, date, decider, floor)?;
    Ok(n)
}

fn grow_candidates(
    store: &Store,
    date: &str,
    decider: &mut dyn Decider,
    floor: f64,
) -> Result<usize> {
    graph::apply_known_candidates(store, date)?;
    let choices: Vec<String> = CANDIDATE_CHOICES.iter().map(|s| (*s).to_string()).collect();
    let mut n = 0;
    for c in store.open_candidates()? {
        if crate::work::needs_review(store, &c)? {
            continue;
        }
        let sit = Situation::intake(&c.title, &c.source, date);
        if let Some(edge) = graph::resolve(store, &sit)? {
            match edge.to_choice.as_str() {
                "today" | "backlog" | "shelve" | "reject" => {
                    n += graph::apply_candidate_rule(store, &c, date)?;
                    continue;
                }
                "done" | "not_done" | "drop" | "ask" => continue,
                _ => {}
            }
        }
        let Some(input) = Input::title(&c.source, c.source_ref.as_deref()) else {
            continue;
        };
        let state = graph::state_line(store, &sit)?;
        let JevOutcome::Answer { choice, confidence } = decider.decide_for(input, &state, &choices)
        else {
            continue;
        };
        if confidence < floor
            || !matches!(choice.as_str(), "today" | "backlog" | "shelve" | "reject")
        {
            continue;
        }
        n += store.write_atomic(|| {
            if store.get_candidate(&c.id)? != c || graph::resolve(store, &sit)?.is_some()
                || crate::work::needs_review(store, &c)? {
                return Ok(0);
            }
            graph::record(store, &sit, &choice, None)?;
            apply_candidate_choice(store, &c.id, date, &choice)?;
            let edge = graph::resolve(store, &sit)?
                .ok_or_else(|| anyhow::anyhow!("判断を保存できません"))?;
            crate::learning::log(store, &edge.id, Some(&c.id), "jev", Some(confidence))?;
            Ok(1)
        })?;
    }
    Ok(n)
}

fn apply_candidate_choice(store: &Store, id: &str, date: &str, choice: &str) -> Result<()> {
    match choice {
        "today" => {
            store.accept_candidate_silent(id, Some(date))?;
        }
        "backlog" => {
            store.accept_candidate_silent(id, None)?;
        }
        "shelve" => store.shelve_candidate_silent(id)?,
        "reject" => store.reject_candidate_silent(id)?,
        _ => {}
    }
    Ok(())
}

fn grow_tasks(store: &Store, date: &str, decider: &mut dyn Decider, floor: f64) -> Result<usize> {
    graph::apply_known_tasks(store, date)?;
    let choices = disposition_choices();
    let mut n = 0;
    let protected = crate::commitment::protected_task_ids(store)?;
    for t in store.open_tasks_for_day(date)? {
        if protected.contains(&t.id) {
            continue;
        }
        let sit = Situation::from_task(&t, "close");
        let prior = graph::resolve(store, &sit)?;
        if let Some(edge) = &prior {
            if !graph::can_reuse_automatic_task_choice(edge) {
                continue;
            }
            if matches!(
                edge.to_choice.as_str(),
                "start" | "not_done" | "carry" | "drop"
            ) {
                // A new matching edge may have appeared earlier in this loop.
                n += store.write_atomic(|| {
                    if crate::commitment::protected_task_ids(store)?.contains(&t.id) {
                        return Ok(0);
                    }
                    graph::reuse_task(store, &store.get_task(&t.id)?)
                })?;
                continue;
            }
        }
        let Some(input) = Input::title(&t.source, t.source_ref.as_deref()) else {
            continue;
        };
        let state = graph::state_line(store, &sit)?;
        let JevOutcome::Answer { choice, confidence } = decider.decide_for(input, &state, &choices)
        else {
            continue;
        };
        if confidence < floor {
            continue;
        }
        let Some((action, reason)) = split_disposition(&choice) else {
            continue;
        };
        if action == "done" {
            continue;
        }
        n += store.write_atomic(|| {
            if store.get_task(&t.id)? != t
                || graph::resolve(store, &sit)? != prior
                || crate::commitment::protected_task_ids(store)?.contains(&t.id)
            {
                return Ok(0);
            }
            store.revise_with_origin(&t.id, action, reason, Some(confidence))?;
            Ok(1)
        })?;
    }
    Ok(n)
}

fn grow_order(store: &Store, date: &str, decider: &mut dyn Decider, floor: f64) -> Result<usize> {
    let tasks = crate::order::day_tasks(store, date)?;
    let spans = crate::order::spans_from_events(&store.events_for_day(date)?);
    let Some((left, right)) = crate::order::first_open_tie(date, &tasks, &spans) else {
        return Ok(0);
    };
    if graph::saved_first(store, &left.title, &right.title)?.is_some() {
        return Ok(0);
    }
    let Some((choice, confidence)) = order_choice(decider, left, right) else {
        return Ok(0);
    };
    if confidence < floor {
        return Ok(0);
    }
    let second = if choice == left.title {
        &right.title
    } else {
        &left.title
    };
    store.write_atomic(|| {
        let latest = crate::order::day_tasks(store, date)?;
        let spans = crate::order::spans_from_events(&store.events_for_day(date)?);
        if graph::saved_first(store, &left.title, &right.title)?.is_some()
            || crate::order::first_open_tie(date, &latest, &spans) != Some((left, right))
        {
            return Ok(0);
        }
        graph::record_order(store, &choice, second)?;
        let key = graph::order_node_key(&choice, second);
        if let Some(edge) = graph::active_edge(store, "order", &key)? {
            crate::learning::log(store, &edge.id, None, "jev", Some(confidence))?;
        }
        Ok(1)
    })
}

pub fn tie_hint(decider: &mut dyn Decider, left: &Task, right: &Task) -> Option<String> {
    order_choice(decider, left, right).map(|(choice, _)| choice)
}

fn order_choice(decider: &mut dyn Decider, left: &Task, right: &Task) -> Option<(String, f64)> {
    // This request contains both titles in the state AND in the choices.
    let input = match (
        Input::title(&left.source, left.source_ref.as_deref())?,
        Input::title(&right.source, right.source_ref.as_deref())?,
    ) {
        (Input::Title, Input::Title) => Input::Title,
        _ => Input::BodyTitle,
    };
    let choices = vec![left.title.clone(), right.title.clone()];
    let state = format!("order a={} b={}", left.title, right.title);
    match decider.decide_for(input, &state, &choices) {
        JevOutcome::Answer { choice, confidence } if choices.contains(&choice) => {
            Some((choice, confidence))
        }
        _ => None,
    }
}

fn split_disposition(choice: &str) -> Option<(&str, Option<&str>)> {
    if matches!(choice, "done" | "start") {
        return Some((choice, None));
    }
    let (action, code) = choice.split_once(':')?;
    if !matches!(action, "not_done" | "carry" | "drop") {
        return None;
    }
    crate::reason::ReasonCode::parse(code)?;
    Some((action, Some(code)))
}

/// Calls Jev only when mode, route, and `DAYLOOP_JEV_API_KEY` are set.
pub fn grow_if_configured(store: &Store, date: &str) -> Result<usize> {
    let cfg = crate::config::load();
    if !cfg.jev.mode.eq_ignore_ascii_case("on") {
        return Ok(0);
    }
    if !ready(&cfg.jev.mode, &cfg.jev.route) {
        return Ok(0);
    }
    let floor = cfg.jev.commit_confidence.unwrap_or(DEFAULT_FLOOR);
    let mut decider = HttpDecider {
        route: route_of(&cfg.jev.route),
        timeout_ms: cfg.jev.timeout_ms,
    };
    grow(store, date, &mut decider, floor)
}

/// Write unknown answers only when a measured floor exists.
/// `None` applies nothing. `not_done`, `carry`, and `drop` stay questions
/// because the reply has no reason code.
pub fn apply_if_measured(
    store: &Store,
    date: &str,
    decider: &mut dyn Decider,
    floor: Option<f64>,
) -> Result<usize> {
    let Some(floor) = floor else {
        return Ok(0);
    };
    let floor = floor.max(DEFAULT_FLOOR);
    let rows = propose_unknown(store, date, decider, floor)?;
    let mut n = 0;
    for row in rows {
        if row.confidence < floor || !matches!(row.choice.as_str(), "done" | "start") {
            continue;
        }
        store.revise_with_origin(&row.id, &row.choice, None, Some(row.confidence))?;
        n += 1;
    }
    Ok(n)
}

/// POST adapter. Field names follow this crate, not a copied slide example.
/// 401 / 429 / 529 / transport failure become [`JevOutcome::Unavailable`].
pub struct HttpDecider {
    pub route: String,
    pub timeout_ms: u64,
}

impl Decider for HttpDecider {
    fn decide(&mut self, state: &str, choices: &[String]) -> JevOutcome {
        self.decide_for(Input::Title, state, choices)
    }

    fn decide_for(&mut self, input: Input, state: &str, choices: &[String]) -> JevOutcome {
        let route = route_of(&self.route);
        if !live_allowed() || !crate::privacy::ai_allowed(&route, input != Input::Title) {
            return JevOutcome::Unavailable;
        }
        let key = api_key();
        if key.is_empty() {
            return JevOutcome::Unavailable;
        }
        audited_decision(input, crate::privacy::log_ai, || {
            if !crate::privacy::ai_allowed(&route, input != Input::Title) {
                return JevOutcome::Unavailable;
            }
            self.post(&route, &key, state, choices)
        })
    }
}

impl HttpDecider {
    fn post(&self, route: &str, key: &str, state: &str, choices: &[String]) -> JevOutcome {
        let body = request_body(state, choices);
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(std::time::Duration::from_millis(self.timeout_ms))
            .build();
        let response = agent
            .post(route)
            .set("Authorization", &format!("Bearer {key}"))
            .set("User-Agent", "dayloop")
            .send_json(body);
        match response {
            Ok(resp) if (200..300).contains(&resp.status()) => {
                parse_body(&resp.into_string().unwrap_or_default())
            }
            _ => JevOutcome::Unavailable,
        }
    }
}

fn audited_decision(
    input: Input,
    mut log: impl FnMut(&str, &str) -> Result<()>,
    send: impl FnOnce() -> JevOutcome,
) -> JevOutcome {
    if log(input.kind(), "attempt").is_err() {
        return JevOutcome::Unavailable;
    }
    let answer = send();
    let outcome = match answer {
        JevOutcome::Answer { .. } => "success",
        JevOutcome::Unavailable => "failed",
    };
    if log(input.kind(), outcome).is_err() {
        return JevOutcome::Unavailable;
    }
    answer
}

fn request_body(state: &str, choices: &[String]) -> serde_json::Value {
    let mut criteria = serde_json::Map::new();
    for choice in choices {
        criteria.insert(choice.clone(), serde_json::Value::Null);
    }
    serde_json::json!({
        "state": state,
        "model": "jev-latest",
        "questions": {
            "pick": {
                "type": "choice",
                "instructions": "この選択肢から1つ選ぶ",
                "criteria": criteria
            }
        }
    })
}

fn parse_body(text: &str) -> JevOutcome {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return JevOutcome::Unavailable;
    };
    if v.get("unavailable").and_then(|x| x.as_bool()) == Some(true) {
        return JevOutcome::Unavailable;
    }
    let choice = v
        .pointer("/answers/pick/choice")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("choice").and_then(|x| x.as_str()))
        .or_else(|| v.pointer("/answer/choice").and_then(|x| x.as_str()));
    let confidence = v
        .pointer("/answers/pick/confidence")
        .and_then(|x| x.as_f64())
        .or_else(|| v.get("confidence").and_then(|x| x.as_f64()))
        .or_else(|| v.pointer("/answer/confidence").and_then(|x| x.as_f64()))
        .unwrap_or(0.0);
    match choice {
        Some(choice) if !choice.is_empty() && (0.0..=1.0).contains(&confidence) => {
            JevOutcome::Answer {
                choice: choice.to_string(),
                confidence,
            }
        }
        _ => JevOutcome::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_content_keeps_its_permission_after_it_becomes_a_title() {
        assert_eq!(Input::title("manual", None), Some(Input::Title));
        assert_eq!(Input::title("outlook", Some("screen:abc")), None);
        assert_eq!(Input::title("teams", Some("screen:xyz")), None);
        for (source, reference) in [
            ("teams", Some("teams:chat")),
            ("mail", None),
            ("meeting", Some("minutes:note")),
            ("ticket", Some("browse:boards:abc")),
            ("unknown", None),
        ] {
            assert_eq!(Input::title(source, reference), Some(Input::BodyTitle));
        }
    }

    #[test]
    fn failed_preflight_audit_never_sends_and_failed_result_audit_never_applies() {
        let answer = audited_decision(
            Input::Capture,
            |_, _| anyhow::bail!("unwritable"),
            || panic!("must not send"),
        );
        assert_eq!(answer, JevOutcome::Unavailable);
        let mut log = Vec::new();
        let answer = audited_decision(
            Input::BodyTitle,
            |kind, status| {
                log.push(format!("{kind}:{status}"));
                anyhow::ensure!(status == "attempt", "unwritable");
                Ok(())
            },
            || JevOutcome::Answer {
                choice: "private title".into(),
                confidence: 1.0,
            },
        );
        assert_eq!(answer, JevOutcome::Unavailable);
        assert_eq!(log, ["body-title:attempt", "body-title:success"]);
    }

    #[test]
    fn reads_typesafe_choice() {
        let text = r#"{"answers":{"pick":{"type":"choice","choice":"carry","confidence":0.8}}}"#;
        match parse_body(text) {
            JevOutcome::Answer { choice, confidence } => {
                assert_eq!(choice, "carry");
                assert!((confidence - 0.8).abs() < 0.001);
            }
            JevOutcome::Unavailable => panic!("expected a choice"),
        }
    }
}
