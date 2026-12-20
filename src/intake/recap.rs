//! Action lines from an M365 Copilot meeting recap, in English or Japanese.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Other,
    Decision,
    Share,
    Actions,
}

/// Both note formats can occur in one document. A new Markdown heading,
/// including an unknown heading, always ends the preceding section.
pub(super) fn heading(raw: &str) -> Option<Section> {
    let line = raw.trim();
    let label = line
        .trim_start_matches('#')
        .trim()
        .trim_end_matches([':', '：'])
        .trim_end()
        .to_ascii_lowercase();
    Some(match label.as_str() {
        "決定事項" => Section::Decision,
        "共有事項" => Section::Share,
        "action item" | "action items" | "follow-up" | "follow-ups" | "follow up"
        | "follow ups" | "follow-up tasks" | "follow up tasks" | "next step" | "next steps"
        | "アクション" | "アクションアイテム" | "アクション アイテム" | "アクション項目"
        | "フォローアップ" | "フォローアップ タスク" | "フォローアップタスク"
        | "次のステップ" | "宿題" => Section::Actions,
        "discussion" | "summary" | "議題" | "要約" | "概要" => Section::Other,
        _ if line.starts_with('#') => Section::Other,
        _ => return None,
    })
}

pub(super) fn action_body(line: &str) -> Option<&str> {
    let body = line.trim_start_matches(['-', '*', '•']).trim();
    let rest = body.trim_start_matches(|c: char| c.is_ascii_digit());
    let body = if rest.len() < body.len() && rest.starts_with(['.', ')']) {
        rest[1..].trim()
    } else {
        body
    };
    (!body.is_empty()).then_some(body)
}

pub fn actions(text: &str) -> Vec<String> {
    let mut section = Section::Other;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(next) = heading(line) {
            section = next;
        } else if section == Section::Actions {
            if let Some(body) = action_body(line) {
                out.push(body.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_english_and_japanese_action_sections() {
        let text = "Summary\nWe talked.\nAction items\n- send the estimate\n- confirm the date\nDiscussion\nnope\n";
        assert_eq!(
            actions(text),
            vec!["send the estimate".to_string(), "confirm the date".to_string()]
        );
        let ja = "概要\n話した\nアクション アイテム\n- 見積を送る\n宿題\n- 日程を確定する\n";
        assert_eq!(actions(ja), vec!["見積を送る".to_string(), "日程を確定する".to_string()]);
    }
}
