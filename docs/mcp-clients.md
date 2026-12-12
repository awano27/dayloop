# MCP クライアント設定

トランスポートは stdio、改行区切り JSON-RPC。stdout はプロトコル専用なので、コマンドは絶対パスの exe を指定してください。トークンや API キーは不要です。

`<exe>` を `dayloop.exe` の絶対パスに置き換えて使います（例: `C:\Users\<you>\dayloop\dayloop.exe`）。

## VS Code / GitHub Copilot

`.vscode/mcp.json`:

```json
{
  "servers": {
    "dayloop": {
      "type": "stdio",
      "command": "C:\\Users\\<you>\\dayloop\\dayloop.exe",
      "args": ["mcp"]
    }
  }
}
```

「今日のタスクを見せて」と聞くと Copilot が `get_today` を呼びます。計画・確定は `plan_day` → 個別ツール → `confirm_plan`、夕方は `close_day` です。open が残っていると `close_day` は閉じません。

## LM Studio

`mcp.json` の `mcpServers`:

```json
{
  "mcpServers": {
    "dayloop": {
      "command": "C:\\Users\\<you>\\dayloop\\dayloop.exe",
      "args": ["mcp"]
    }
  }
}
```

## Claude Desktop

`claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "dayloop": {
      "command": "C:\\Users\\<you>\\dayloop\\dayloop.exe",
      "args": ["mcp"]
    }
  }
}
```

Windows での場所は `%APPDATA%\Claude\claude_desktop_config.json` です。

## 新しい操作

Dayloop の「設定」→「MCP で使う」には、現在の実行ファイルと保存先を使った JSON 例があります。登録作業はクライアントで行います。Dayloop 内の外部送信許可はクライアントのデータ利用設定には適用されません。

- `parse_entry` は日本語から登録用の下書きを作成します。確認してから `add_task` または `commitment_register` を呼びます。
- `get_today` の `next_task` と `capacity`、`replan` は相手待ちを除いた時間配分です。`adjust_estimate` には確認した `state` と変更前の `previous_min` を渡します。
- `waiting_task` は `continue_waiting` の `expected_links` を保ったまま本人に確認し、承認後に `confirmed: true` を追加します。`followup_draft` は送信せず、`record_reply` は関連する仕事を完了にしません。
- `learned_rules`、`edit_rule`、`review_decision` で学習履歴、今後の判断、正誤を扱います。`retro_week` は `previous` と `actions` も返します。`save_retro_note` は表示時の `previous_note` が現行のメモと一致するときだけ保存します。
- `sync_sources` は有効な取込を実行します。AIを含む許可済み外部連携が動く場合があります。読み取りだけの場合は `get_today` を使ってください。

## 質問形式

`plan_day` / `check_in` / `close_day` / `retro_week` の `questions[]` は、選択肢ごとに呼ぶツールが1つに決まっている。

```json
{
  "kind": "close_task",
  "target_id": "01M1…",
  "title": "経費精算",
  "question": "このタスクをどうしますか",
  "default": 0,
  "options": [
    {"label": "完了", "tool": "finish_task", "args": {"id": "01M1…"}, "needs": []},
    {"label": "未完了", "tool": "set_not_done", "args": {"id": "01M1…"}, "needs": ["reason"]},
    {"label": "持ち越し", "tool": "carry_over", "args": {"id": "01M1…"}, "needs": ["reason"]},
    {"label": "取り下げ", "tool": "drop_task", "args": {"id": "01M1…"}, "needs": ["reason"]}
  ]
}
```

- `args` はそのまま `tools/call` に渡せる引数
- `needs` は本人に追加で聞く引数名（空ならすぐ呼べる）
- `tool` が `null` の選択肢は何もしない（「今日中にやる」「後で決める」など）
- 第1弾の `resolve_with`（パイプ区切りの複数ツール名）は廃止した
