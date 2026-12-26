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

- `parse_entry` は日本語から登録用の下書きを作成します。`due` は仕事の期限日、`requested_at` は依頼者の回答希望（現地 `YYYY-MM-DDTHH:MM`）です。`original` と `timing_note` があれば本人に示し、曖昧な日時を確定してから必要な項目だけを渡します。`add_task` または `commitment_register` を使えます。仕事の登録を再試行する場合は下記 `work_entry` を使います。
- `get_today` の `next_task` はすぐに着手できる候補です。`capacity` と `replan` は提出や当日の期限がある相手待ちに作業枠を仮確保し、その枠より後の仕事を先に案内しません。`adjust_estimate` には確認した `state` と変更前の `previous_min` を渡します。
- `waiting_task` は `continue_waiting` の `expected_links` を保ったまま本人に確認し、承認後に `confirmed: true` を追加します。`followup_draft` は送信せず、`record_reply` は関連する仕事を完了にしません。
- `learned_rules`、`edit_rule`、`review_decision` で学習履歴、今後の判断、正誤を扱います。`retro_week` は `previous` と `actions` も返します。`save_retro_note` は表示時の `previous_note` が現行のメモと一致するときだけ保存します。
- `sync_sources` は有効な取込を実行します。AIを含む許可済み外部連携が動く場合があります。読み取りだけの場合は `get_today` を使ってください。

## Dayloop 2.0・2.1 の共通操作

ローカル画面と MCP の `work_*` は同じ処理を使います。CLI は先頭の `work_` を取り、例として `dayloop work portfolio`、`dayloop work delivery --file delivery.json` で呼び出せます。入力の詳細は `tools/list` にあります。日時はオフセット付き RFC3339、ID は完全な値です。変更には本人確認後の `confirmed:true` と新しい `op_id` を付けます。同一操作の通信再試行時だけ、入力とIDを変えずに再利用します。古い版のときは再読込して本人に確認します。

- `work_portfolio` は案件・提出・関連する仕事の系譜・受信箱の候補を返します。`work_suggest` は入力中の `title` と任意の `source_ref` で根拠を示します。どちらも保存しません。
- `work_delivery` は提出先 `recipient`、成果物 `artifact`、提出期限 `deadline`、`source`、`evidence`、`task_ids`、`commitment_ids` を保存します。新規の `expected_revision` は 0、編集は `id`、表示時の版と `reason` を加え、関連先を全件指定します。`project_id` は既存案件、`project_name` は案件の新設、両方省略で案件なしです。
- `work_link` は提出の `id`、`expected_revision`、`evidence` と、既存の `candidate_id` または新規の `title` を受け取ります。`work_submit` は本人が確認した提出の根拠を記録します。どちらも外部には送信しません。
- `work_entry` は `title` と任意の `date, due, requested_at, estimate_min, backlog` を受け取ります。共通の `confirmed, op_id` が必要です。`add_task`、新しい仕事を作成する `work_link` でも `requested_at` を保持します。`work_portfolio.requested_at` は仕事IDから回答希望を引ける一覧です。画面内の同じ入力は `entry-` で始まる操作IDを共有し、相手待ちと仕事の両方には登録できません。連携からも操作ごとに一意のIDを使ってください。
- `work_brief`、終業確認の `submission_checks` は当日までの未確認提出と確認予定を示します。日誌を確定できるかは従来の `pending_count` で判定します。`work_delivery_check` に `id, expected_revision, next_check`（RFC3339）、`action`（次の対応）、`confirmed, op_id` を渡すと未確認のまま確認予定を記録します。通知対象にはなりません。

- `work_calendar` は `date` の予定と取得状態を返します。`work_day` で `date, expected_revision, start, end, off, busy` を確認します。時刻は HH:MM、`busy` はローカル追加分の全件で、各要素は `start, end, subject` です。取得済み予定は別に保持します。日別の `replan` は `deadlines`、`reservations`、`calendar_status` を返します。
- `work_compare` の `request` に `date`、`title` または `candidate_id`、`start`、`requested_by`、`later`（時刻は HH:MM）、`full_min`、`brief_min` を指定します。提出を選んだ場合は `delivery_id` と、表示した `work_portfolio.deliveries` の `revision` を `expected_delivery_revision` として渡します。比較・登録時のどちらで版が変わっても選び直します。従来のIDだけの入力も利用できます。任意で `due`、試算用の `overrides:[{task_id,minutes,ready_at}]` を使えます。`work_accept` は同じ `request` と `revision`、選んだ `choice`（`full`、`brief`、`later`）で確定します。リスクのある案は内容を示し `acknowledge_risk:true` も必要です。辞退は保存せず、候補は残ります。
- `requested_date` は回答希望日（省略時は `date`）。希望が仮のままなら `provisional:true` で比較し、推奨・適用はしません。`answer_late_min` は回答の超過分、`deadlines[].late_min` は既存の提出の超過分です。`later` で相手の同意を本人が確認したときだけ `work_accept` に `agreed_change:true` を渡します。変更後の回答見込みを有効な希望時刻にし、元の希望は予約の `request` に残します。
- `work_brief` は任意の `date` について、副作用なしで今日の仕事・時間配分・`brief.previous`（過去の未確定日）、`decision`、`checks`、`can_confirm` を返します。`work_check` は `date,task_id,revision` を `brief.checks[task_id]` または `check_in` の質問から引き継ぎます。`plan_day` と `check_in` は設定済み取込などを実行する既存の手順です。
- 中断を伴う場合は `work_compare` の `request.pause` に `task_id,remaining_min` を含め、`work_accept` に同じ `request` と `resume_note:{next_step,memo?,reference?}` を指定します。`work_resumes` の `items` で再開可否を見て、`work_resume` で `id,expected_revision` を照合します。再開後の進行中のメモは `active` に残ります。
- `work_forecast` は `date`（省略時は今日）から翌週末までの日別枠・不足・リスク・前倒し案・版を返します。`shortage_min` や `remaining_min` が null なら未判定です。`work_advance` は `date, revision, suggestion_id, reason` を取り、再計算後に1件だけ適用します。
- `work_dependencies` で前提と分割可否を確認します。`work_dependency` の `task_id, expected_revision, predecessor_ids, continuous, evidence` でその仕事の条件を全件指定します。識別子は完全なものを使います。循環する変更は保存されません。
- `work_report` は `kind` に `standup`、`daily`、`weekly`、`project`、`handoff` のいずれかを指定します。`date` は実績の基準日、`project_id` は対象の完全IDで案件別進捗では必須です。`draft` は編集用本文、`sections[].rows` は元ID・出所・根拠・日時を含む確認用です。書込み・送信はしません。
- `work_timing` で計測の版と計測中の仕事を取得します。`work_clock` は `id, expected_revision, action`（`pause` または `start`）で進行中の仕事を休止・再計測します。計測中に別の仕事を開始すると元の計測が止まります。
- `work_insights` は `date` まで28日分の `samples, stats, signals, suggestion, policy` を返します。`work_time_review` は `id, expected_revision, evidence, action` を指定し、`confirm` では `actual_min` に計測以下の正の分数、`exclude` では分数なしで記録します。
- `work_allowance` は `date, revision`（提案の版）、`expected_revision`（採用状態の版）、`reason, action` を指定します。`adopt` は提案どおり、`edit` は修正後の `minutes`（1〜120）を指定し、`stop` では分数を省きます。採用後も新規登録の見積は本人が選択します。
- `work_decisions` は `query, kind, id, project_id, deadlines_only` で絞り込みます。`id` は `kind` と組で指定します。`delivery` の案件は判断時点で照合し、`commitment` は返答期限と次の確認を分け、`task` は1件だけに持ち越した系列をたどり、`advance` には作業日の変更を返します。`groups[].events` は古い順で、同名などで複数対象なら `ambiguous` が真です。
- `work_correct` は `event_id, expected_revision, reason, evidence, note` により、説明と根拠を訂正します。`note` は訂正理由です。初回は版0で、`original` と `corrections` は保存したまま、現行の期限を変更しません。
- `work_brief` では `brief.jobs` に仕事ごとの依頼状況が含まれます。依頼の本文、抜粋、受付番号、成果物はここには含めません。`ai_job` の終業質問では本人の確認を待つか、依頼ごと持ち越します。
- `commitment_register` は任意の `requirements` を受け取ります。例は `[{"name":"金額","task_ids":["比較の完全ID"]},{"name":"納期","task_ids":["提出の完全ID"]}]` です。`commitment_check` の `action:"requirements"` で編集でき、解除時だけ追加の本人確認 `confirm_release:true` が必要です。`defer` は `next_check` と任意の `reply_due` を変更します。未回答の項目が残る依頼の明示取消には `cancel` を使います。
- `record_reply` および返答への `commitment_apply` は、項目別なら `received_items:["金額"]` のように今回確認した項目だけを指定します。CLI は `dayloop reply <ID> "回答を確認" --item 金額 --confirm` です。未回答の `missing_items` が空になるまで待ちが残ります。

### 登録直後の着手

`start_task` に `id` と `expected_plan_date` を渡すと、その仕事が指定日の予定に残り、指定日が今日で、着手前かつ休業指定がないときだけ着手します。相手待ちなど既存の制約も適用します。従来の `date` は未計画の仕事を予定に入れる場合の指定です。

### 返信したことを本人が記録する

`work_compare` が返す返信案は表示用です。新たな `work_accept` は返信本文を保存せず、仕事と予約を登録し `sent:false` を返します。`work_portfolio.replies` の `id` は予約した仕事のIDです。`recorded_at` が空なら本人の返信記録はありません。実際のメールの送信状況は取得しません。

本人が返信したことを確認してから、`work_reply_record` に `id`、予約の `revision` を `expected_revision` として、`op_id`、`confirmed:true` を渡します。保存するのは本人の記録と日時です。送信は行わず `sent:false` を返します。通常の相手待ちで返答を受領した場合の操作とは別です。

### 持ち越し先を確認する

1. `work_carry_preview` に元の仕事の完全な `id` を渡します。任意で `to` と `reschedule_due` を `YYYY-MM-DD` で指定します。`today`（過去の予定の場合）、`next`、`manual`（日付を指定した場合）から、`date`、`available_min`、`warnings`、`can_move` を本人に示します。`default_target` は候補名です。自動適用はしません。
2. `work_carry` には同じ `id`、選んだ候補の `date` を `to` に入れ、候補の `revision`、`reason`、`confirmed:true`、一意の `op_id` を渡します。期限を見直した場合は試算と同じ `reschedule_due` も必要です。古い版は再試算し、結果だけ届かなかった場合は同じ引数で再試行します。
3. CLI では `dayloop work carry-preview --file preview.json` と `dayloop work carry --file apply.json` が同じ引数を受け付けます。従来の `carry_over` と `dayloop carry` も利用できます。移動先省略時は元の予定日より後、かつ今日以降の最初の勤務日です。休業指定・日誌確定済みの日を飛ばします。

## AI依頼の専用クライアント

通常の `dayloop mcp` は台帳全般を扱えます。依頼文だけを受け取るクライアントには **`dayloop mcp --worker`** を使います。両者で同じ台帳の保存先を指定します。起動時に機能を分け、接続中に権限を切り替える機能はありません。本人の依頼案作成、共有承認、レビュー、完了、差し戻し、取消はどちらのMCPからも行えません。

### 本人が行う操作

「AI依頼」画面またはローカルの CLI (`dayloop work <操作> --file 入力.json`) で扱います。書き込みには操作固有の `op_id` と明示的な `confirmed: true` が必要です。

| CLI の操作 | 入力 | 結果 |
|---|---|---|
| `jobs` | なし | `choices` は依頼可能な仕事、`jobs` は現在の依頼と全履歴。承認済みで未取得の依頼にだけ `ticket` が表示されます。 |
| `job-draft` | `task_id, instruction, expected_revision` と任意の `excerpt`。新規は版0、編集は `id` と表示中の版を指定 | `job.share` に共有本文と抜粋、`job.preview_id` にそのプレビューの識別子が入ります。 |
| `job-decide` | `id, expected_revision, action`。`approve` では `preview_id`、`complete, return, cancel` では `note` が必須 | `approve` で承認と受付番号発行。`received` の後は `review` で本人レビューを開始。`complete` で依頼と元の仕事の完了をまとめて記録し、`return` で差し戻します。`cancel` は未完了の依頼を取り消します。 |

### 専用プロセスの4ツール

`initialize` の後で `notifications/initialized` を送り、`tools/list` または `tools/call` を使います。`result.content[0].text` はJSON文字列です。`result.isError` が真なら処理は成功していません。各操作には一意の `op_id` を付け、通信断の再試行だけ同じIDと引数を使います。

| ツール | 追加の入力 | 成功時の処理 |
|---|---|---|
| `worker_claim` | `ticket` | 未取得の承認済み依頼1件を取得。返すのは `claim_id` と `share`（`instruction`、任意の `excerpt`）だけです。 |
| `worker_start` | `claim_id` | `delegated` から `running` へ移します。終了後の開始再送は拒否します。 |
| `worker_result` | `claim_id, output` | 空白だけを除くUTF-8テキストを32,768バイトまで受領し、`received` にします。本人確認前の仕事は未完了のままです。 |
| `worker_fail` | `claim_id, error` | 取得後または実行中の失敗を記録し、`failed` にします。 |

取得をやり直せるのは同じ操作IDで、その回が委任済みまたは実行中の間だけです。結果の再送を受けても履歴を追加しません。別の要求への操作IDの使い回しや、取消・差し戻し後の古い取得を拒否します。再依頼には新しい依頼案の確認と承認が必要です。外部側で実行する処理の重複防止にはクライアントでも `claim_id` ごとに実行状況を保持してください。

**扱う情報に注意してください。** 受付番号と取得後の識別子は依頼を扱うための情報です。信頼できる相手に限って渡してください。専用ツールの制限はMCPを通る操作に適用されます。同じPCでファイルや任意のコマンドを扱えるクライアントのOS権限は制限しません。取消で既に取得されたデータを回収することはできません。依頼文、抜粋、返却内容、履歴と再試行記録はローカルの台帳に残るため、バックアップも同じ範囲で管理してください。

実行例は [ローカル専用のテストクライアント](../scripts/worker_demo.py) です。`python scripts/worker_demo.py` は毎回独立したサンプル台帳を作成します。実際の受付番号の入力や外部サービスへの接続はありません。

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
- `tool` が `null` の選択肢は何もしない（「後で決める」など）。「今日中にやる」は `work_check` で保存する。
- 第1弾の `resolve_with`（パイプ区切りの複数ツール名）は廃止した
