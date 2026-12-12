//! Explicit grants are kept separately from pre-existing, default-on setup.
//! Presence of credentials is never interpreted as a grant.
use crate::{config, jev, paths};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io::Write};

pub const SOURCES: &[&str] = &[
    "outlook",
    "graph",
    "github",
    "jira",
    "teams",
    "devops",
    "web-mail",
    "web-gmail",
    "web-teams",
    "web-boards",
];

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    pub sources: BTreeSet<String>,
    pub ai_endpoint: Option<String>,
    pub body: bool,
}

fn path() -> std::path::PathBuf {
    paths::data_dir().join("permissions.toml")
}

fn endpoint(url: &str) -> Result<url::Url> {
    let u = url::Url::parse(url).map_err(|_| anyhow::anyhow!("AI 送信先の形式が不正です"))?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || u.host_str().is_none()
    {
        bail!("AI 送信先は認証情報・クエリ・フラグメントのない HTTPS URL を指定してください");
    }
    Ok(u)
}

pub fn configured_endpoint() -> Option<String> {
    let config = config::checked().ok()?;
    if !config.jev.mode.eq_ignore_ascii_case("on") {
        return None;
    }
    let route = jev::route_of(&config.jev.route);
    endpoint(&route).ok()?;
    Some(route)
}

impl Permissions {
    pub fn validate(&self) -> Result<()> {
        if self.sources.iter().any(|s| !SOURCES.contains(&s.as_str())) {
            bail!("連携先は {} から選んでください", SOURCES.join(", "));
        }
        if let Some(route) = &self.ai_endpoint {
            endpoint(route)?;
            if configured_endpoint().as_ref() != Some(route) {
                bail!("AI の設定が無効、または確認した送信先と異なります");
            }
        } else if self.body {
            bail!("本文の許可には AI 送信先の確認が必要です");
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        let sources = self.sources.iter().cloned().collect::<Vec<_>>().join(", ");
        let ai = self.ai_endpoint.as_deref().unwrap_or("なし");
        format!(
            "連携先 {} / AI 送信先 {ai} / 本文送信 {}",
            if sources.is_empty() {
                "なし"
            } else {
                &sources
            },
            if self.body {
                "許可（画面の本文は毎回 --send が必要）"
            } else {
                "無効"
            }
        )
    }

    pub fn save(&self) -> Result<()> {
        self.validate()?;
        fs::create_dir_all(paths::data_dir())?;
        let tmp = paths::data_dir().join(format!("permissions-{}.tmp", ulid::Ulid::new()));
        fs::write(&tmp, toml::to_string(self)?)?;
        fs::rename(tmp, path())?;
        Ok(())
    }
}

pub fn current() -> Permissions {
    if crate::demo::active() || config::checked().is_err() {
        return Permissions::default();
    }
    fs::read_to_string(path())
        .ok()
        .and_then(|text| toml::from_str::<Permissions>(&text).ok())
        .filter(|p| p.validate().is_ok())
        .unwrap_or_default()
}

pub fn allows(source: &str) -> bool {
    current().sources.contains(source)
}

pub fn ai_allowed(route: &str, body: bool) -> bool {
    let p = current();
    (!body || p.body) && p.ai_endpoint.as_deref() == Some(jev::route_of(route).as_str())
}

pub fn initialized() -> bool {
    path().is_file()
}

pub fn log_ai(kind: &str, outcome: &str) -> Result<()> {
    let route = configured_endpoint().ok_or_else(|| anyhow::anyhow!("AI 無効"))?;
    if !ai_allowed(&route, false) {
        bail!("AI 送信の許可がありません");
    }
    let host = endpoint(&route)?.origin().ascii_serialization();
    let event = serde_json::json!({"at":crate::util::now(),"destination":host,"kind":kind,"outcome":outcome});
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths::data_dir().join("ai-audit.jsonl"))?;
    f.write_all(format!("{event}\n").as_bytes())?;
    Ok(())
}

pub fn history() -> Result<Vec<serde_json::Value>> {
    let p = paths::data_dir().join("ai-audit.jsonl");
    if !p.exists() {
        return Ok(vec![]);
    }
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(&p)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf)
        .lines()
        .rev()
        .take(100)
        .filter_map(|s| serde_json::from_str(s).ok())
        .collect())
}

pub const DISCLOSURE: &str = "連携先には読み取りに必要な認証と照会を行います。AI を許可すると、タスク・候補の件名（取込由来の抜粋を含む場合があります）、期限、空き、持ち越し、選択肢などを送ります。本文を許可すると、議事録・ブラウザ取込や --send 指定時の画面本文も対象になります。送信日時・宛先・種類・結果をローカルに記録します。";
