# Dayloop 操作ガイド

提出や相手待ち、追加依頼の試算と復帰、来週までの見通し、報告、実績による見積の調整、判断履歴、AIへの依頼は [Dayloop 2.0 の操作と台帳の移行](dayloop-2.md) を参照してください。

## 初回起動と保存先

配布版は `dayloop.exe` を開きます。`Demo.cmd` または `dayloop demo` は一時フォルダでサンプルを試すための入口です。通常のデータは `%LOCALAPPDATA%\dayloop` に置きます。`DAYLOOP_HOME` があればそのフォルダを使います。実行ファイルと同じフォルダで PowerShell から操作する場合、以下の `dayloop` を `.\dayloop.exe` と読み替えてください。

```powershell
dayloop dashboard
dayloop where
dayloop privacy
dayloop doctor
```

ブラウザを自動で開かない場合は `dashboard --no-open` を指定し、出力された一時URLをこのPCで開きます。URLを他の人やログに共有しないでください。設定画面の「画面を終了」で接続を停止できます。ブラウザを閉じるだけの場合、無操作から30分で接続が終了します。

`config init` は既存ファイルを上書きせず、勤務時刻や通知方法用の `config.toml` を作ります。外部接続の許可は `permissions.toml` に分離しています。古い設定や認証情報があっても既定はローカルのみです。

仕事と約束は完全なIDまたは末尾8文字で指定できるコマンドがあります。変更提案の対象IDやルールのIDは完全な値を使います。終了コードは 0 が完了、1 がエラー、2 が回答待ちです。

## 文章から登録する

「＋ 新規登録」→「文章から入力」で下書きを表示し、内容を修正して登録します。日本語の日付と時刻をこのPCで規則に従って読み取ります。曜日だけで既に過ぎた時刻は翌週の同じ曜日として扱います。時刻がない相手待ちは修正が必要です。「明日15時までに返事がなければ確認」は返答期限と確認時刻を同じ日時に設定します。別々の時刻は登録画面で指定します。仕事の見積は文末にスペースを入れて `30分` や `2時間` と書きます。

```powershell
dayloop quick "明日までに週次報告を送る 30分" --preview
dayloop quick "田中さんに設計書のレビューを依頼した。水曜日の15時までに返事がなければ確認する。" --preview
dayloop wait "見積書" --who "田中さん" --check "明日15時"
dayloop commitment list
```

`quick` は `--preview` で表示だけ、`--confirm` で登録します。`--yes` は下書きの承認を代行しません。`wait` の `--task` には返答まで進められない仕事のIDを、`--reply-due` には返答期限を指定できます。確認予定は `--check` です。

## 相手待ち、返答、通知

- 返答を待つ仕事は着手・完了・再割当を保留します。「相手待ちを継続」はその日の日誌に記録し、元の仕事にひも付いた未計画の仕事を1件作ります。持ち越し回数は維持されます。分割済みの仕事に付けた待ちはその枝にだけ適用します。
- 「相手待ち」→「確認」から返答の記録・決着・次回の確認日時を指定できます。返答を記録しても関連する仕事は残ります。確認済みの未計画の仕事は「再開できる仕事」から今日に戻せます。
- メールや Teams の取込では一致した送信者、登録後の日時、スレッドや件名の手掛かりから返答を提案します。複数の約束に一致したら本人が対象を選びます。`followup <約束ID>` は送信前の文章を表示し、`reply <約束ID> "返答内容" --confirm` は受け取った返答を記録します。送信・返信は行いません。
- `Reminders.cmd` / `remind --watch` は通知だけを毎分確認します。`serve` は定時処理も含みます。いずれも画面を開いているだけでは起動しません。確認時刻を過ぎた未通知の約束はまとめて通知し、同じ約束・確認時刻の通知済み記録を共有します。休止や再通知で約束の期限や回答状態は変わりません。
- `[notify] method` は `toast`、`file`、`none` を選べます。トースト失敗時には `notify.txt` に記録し、ファイル保存にも失敗した場合は次回再試行します。通知には相手や依頼の一部が入るので表示環境に注意してください。

```powershell
dayloop remind                       # 今すぐ1回確認
dayloop remind --snooze 60          # 全体を60分休止
dayloop remind --snooze 0           # 全体の休止を解除
dayloop remind --watch              # 起動中は毎分確認
```

確認時刻を過ぎた個別の約束には `remind --snooze 30 --id <約束ID>` を使えます。定時の計画・終了などの通知は個別の約束通知と別に管理します。

## 1日の手順

```powershell
dayloop plan      # 朝
dayloop next      # 次の1件
dayloop check     # 昼
dayloop close     # 夕
dayloop retro     # 週末
dayloop today     # いまの台帳を見る
```

朝は、前日の未確定、候補、未計画、今日の予定の順に聞く。最後に「この内容で確定しますか」と出る。前日が残っているあいだは、今日の確定はできない。

昼は、未着手で待ち条件のない仕事について確認します。「今日中にやる」とした仕事は前提が変わるまで再質問しません。終業の確認対象には残ります。過去分を処理せず状況を確認する場合は「今日」の「仮計画を見る」または `dayloop work brief` を使います。

夕は残った仕事に完了、未完了、持ち越し、取り下げ、相手待ち継続のいずれかを記録する。1件でも未回答だと日は閉じない。閉じると `days\YYYY-MM-DD.md` が書き出される。

非対話で回すときは `--yes` を付ける。未回答は残ったまま終了コード 2 になる。定時実行は `dayloop serve` が、平日の 08:30 / 13:00 / 18:00 と金曜 18:30 に同じことをする。

```powershell
dayloop serve
dayloop startup status
```

## タスクを手で動かす

```powershell
dayloop add "仕様書レビュー" --due 2026-09-25 --estimate 30
dayloop add "いつかやる調査" --backlog
dayloop start 4CFD6BRC
dayloop done 4CFD6BRC --evidence "https://github.com/awano27/dayloop/pull/12"
dayloop notdone 4CFD6BRC --reason "レビュー待ち"
dayloop carry 4CFD6BRC --reason "領収書未着"
dayloop carry 4CFD6BRC --reason "期限見直し" --reschedule 2026-09-30
dayloop split 4CFD6BRC --reason "大きすぎる" --into "領収書を集める" --into "申請入力"
dayloop drop 4CFD6BRC --reason "不要になった"
dayloop revise 4CFD6BRC drop --reason "不要"
```

`revise` の choice は `done`、`not_done`、`carry`、`drop`、`start`、`today`、`backlog`、`shelve`、`reject`。これが判断グラフの枝になる。同じ件名は次の日から質問にしない。

理由は `待ち`、`ブロック`、`時間不足`、`不要`、`大きすぎる`、またはそのコード `waiting`、`blocked`、`no_time`、`not_needed`、`too_big`。

## 並び

今日の未完了は次の順になる。

1. 期限超過、今日、期限なし、未来
2. 持ち越し回数が多いもの
3. 空きに収まるもの、見積が不明なもの、空きに収まらないもの
4. 見積が短いもの

```powershell
dayloop next --date 2026-09-23
dayloop prefer "乙" "甲"
```

`prefer` は同順位の2件について、先にやる方を覚える。期限の違う2件は入れ替わらない。

### 時間配分の調整

`[schedule] work_start`（既定 09:00）と `close`（既定 18:00）の間で、現在時刻、取り込んだ予定、確認した勤務枠と手入力の会議から空き時間を計算します。重なった会議は一度だけ差し引きます。終日・複数日の予定はその日に重なる時間帯を使います。未取込の予定や休憩は「勤務枠と予定を確認」で入力できます。未確認の枠は参考値です。

`dayloop replan` は仕事を入れられる枠、待ちに備えた仮確保、調整が必要な仕事を表示します。着手中の仕事も現在の見積を使います。「時間配分を見直す」→「見積を変更」、または `dayloop estimate <仕事ID> 25` で残り25分に変更できます。提出に関連する相手待ちや当日期限の待ちには回答後の作業枠を仮確保します。見積のない仕事は未判定です。提案を表示するだけでは予定は変わりません。

## 連携の許可

画面の「設定」または `privacy` で利用する取込元を選びます。`privacy --allow outlook,github` は変更後の一覧を表示します。内容を確認して `--confirm` を付けたときだけ**許可一覧全体を置き換えます**。既存のAI送信許可を残す場合は同時に指定してください。`privacy --local --confirm` で解除します。閲覧するだけの `privacy --history` は直近のAI送信ログを表示します。

「受信箱」→「取込元を確認」→「取り込む」で、このPCの `inbox` と許可済みの取込元を確認できます。ブラウザ経由の取込は個別に実行します。外部サービスごとに必要な認証を用意します。許可と認証がそろった場合だけ、該当する取込・観測を試みます。`outlook` はクラシック Outlook、`graph` は Microsoft Graph のメール・予定、`teams` はチャット、`devops` は Azure DevOps API です。ブラウザ取込は `web-mail`、`web-gmail`、`web-teams`、`web-boards` で別に管理します。ローカルファイルの取込には外部サービスの許可は不要です。

## 外から入れる

```powershell
dayloop intake outlook
dayloop intake outlook --since 3d --dry-run
dayloop intake fixture fixtures\outlook
dayloop intake note .\minutes.txt
dayloop intake tickets .\tickets.json
dayloop intake teams .\teams.json
dayloop candidates list
dayloop candidates add "田中さんに返信" --source teams --ref teams:msg:123
```

議事録は、次の行だけが候補になる。

```text
決定事項
- 見積を直す
決定: 会場を押さえる
TODO: 請求書を送る
アクション: 本番を確認する
```

`共有:` と `情報:`、見出し `共有事項` の箇条書きは候補にしない。それ以外の行は無視する。

チケット JSON:

```json
[{"source_ref":"ticket:ABC-1","title":"請求書を送る","state":"open"}]
```

Teams JSON:

```json
[{"source_ref":"teams:msg:1","title":"本番の確認をお願いします"}]
```

`state` は `open` か `closed`。取り込み時点では完了にせず、候補にする。完了は下の証跡が読む。

Outlook はクラシック Outlook の COM を使う。本文とメールアドレスは既定で読まない。新しい Outlook だけが入っている PC では、1行のメッセージを出して終了コード 0 で戻る。

返答候補も含めて Teams の JSON を取り込むには、各行に `message_id`、`sender`、`occurred_at`（UTCオフセット付き）、`preview` を追加します。メッセージごとに固有のIDが必要です。

今開いている Outlook か Teams の文章は、別のコマンドで1回だけ読む。クリックも送信もしない。本文は手元に残り、Jev に渡すには、AI送信先と本文の許可に加えて毎回 `--send` が必要です。

```powershell
dayloop capture
dayloop capture --send
dayloop capture accept <id>
dayloop capture revise <id> --title "仕様書をレビューする"
dayloop capture hold <id>
```

画面取得の許可は学習履歴から自動再利用しません。`steps` で取込手順の記録を確認できます。

`accept` は候補にするだけで、今日の予定には入れない。予定にするときは `dayloop candidates accept` を続ける。取得できなかったときは「取得失敗」と出る。読み取りプログラムは `DAYLOOP_WINCLI`、`%LOCALAPPDATA%\dayloop\bin\wincli.exe`、または同じ場所の `Sbroenne.WindowsMcp.exe` である。dayloop は `ui_read` と `ui_snapshot` だけを許可して起動する。クリックや入力は渡さない。

## 証跡で完了にする

`config.toml` に観測ファイルを書く。

```toml
[observe]
fixture = "C:/Users/you/dayloop/observations.json"
```

```json
[
  {"source_ref":"ticket:ABC-1","state":"closed"},
  {"source_ref":"github:pr:awano27/dayloop#12","state":"merged"}
]
```

`closed` と `merged` の参照を持つ未完了タスクだけを、朝昼夕の前に質問なしで完了にする。`open` や、参照の無いタスクはそのまま聞く。この完了は判断グラフの枝にしない。同じ件名が翌日に出ても、自動では完了にしない。

会議準備は `outlook:cal:<予定ID>:prep` という参照を持つ。台帳にある予定の終了時刻を過ぎていれば、同じように完了にする。フィクスチャは要らない。

## Jev と学習履歴

AIを使う場合は、設定の送信先と対象データを確認します。`[jev] mode = "on"` が有効でも、送信先の明示許可と API キーがそろうまで通信しません。`route` が空なら `https://api.typesafe.ai/v1/systemone` を使います。環境変数 `DAYLOOP_JEV_API_KEY`、次に `TYPESAFE_API_KEY` を参照します。キーはファイルに書かないでください。

- `privacy --ai https://api.typesafe.ai/v1/systemone` は許可内容のプレビューです。送信対象には件名・期日区分・持ち越し・選択肢などが含まれます。本文を含み得る取込タイトル、ブラウザ・議事録の本文には追加の `--body` が必要です。議事録の追加分類には `[minutes] generator = "llm"` を指定します。送信先を変更した場合は再確認が必要です。
- `ai-audit.jsonl` は送信の試行と結果、日時、送信先のオリジン、種類を記録します。本文・キーはこの送信ログに残しません。ログ保存ができない場合は送信または自動適用を見送ります。
- 既定の下限は 0.70 です。`commit_confidence` がこれより大きければその値を使います。日次処理では Jev だけを根拠に仕事を完了にしません。`jev-eval` は同梱の検証用データを表示します。実際に送る `--live` の条件は [Jev 評価](jev-eval.md) を参照してください。
- 件名の空白をそろえて一致した場合に過去の判断を再利用します。状況や送信者だけの一致は、対象ルールを本人が明示して有効化した場合に限ります。「毎回確認」は通常の手動処理をしても維持します。
- `rules` は有効・無効な判断と直近100件の履歴を表示します。`rules edit <edge_id> ask --support <表示回数> --reason "本人が確認" --confirm` は次回から自動適用を停止します。`rules review <履歴ID> incorrect --confirm` で誤りを記録します。正しいときは `correct` です。評価だけで判断ルールや過去のタスクは変更されません。

## 週次の振り返り

`retro --date YYYY-MM-DD` または「振り返り」で月曜から日曜までを前週と比較します。計測値がない割合・平均は「—」です。現在進行中の週は途中経過です。

| 指標 | 集計方法 |
|---|---|
| 完了率 | 予定全体は完了数を日別の予定件数で割る。確定分の分母は完了・未完了・持ち越し・取り下げ |
| 繰り返した持ち越し | 週内で持ち越しを2回以上記録した仕事。同名の別件は分け、金曜から翌月曜への移動は金曜の週に数える |
| 期限超過 | 各予定の期限日を過ぎてから確定した件数と、週末または現在まで未確定で期限日を過ぎた件数 |
| 確認時刻の到来 | その週に確認が必要になった約束と日時の組。到来前に変更した確認は含まない |
| 集計時点の未確認 | 週末または現在に確認時刻を過ぎた未決着の約束。前週からの継続分も含む |
| 返答時間 | 登録からその週に初めて受け取った確定済み返答まで。後から確定した返答も受信週に含め、時刻が逆転したものは除く |
| 自動判断の修正率 | その週の自動適用のうち、同じルールの次の記録が本人による別の判断だった割合。後日の修正も反映する |
| 評価済みの誤り率 | その週の自動適用を本人が評価した件数のうち、誤りと記録した割合。未評価は除く |

週次メモは日曜の日付に保存し、同じ週を再表示すると読めます。以前の台帳からの移行では、過去の自動適用や評価がすべて記録されているとは限りません。

## Markdown

相手待ち、先行作業待ち、未完了のAI依頼がある仕事と終了済みの日は保護されます。ほかの仕事は `days\YYYY-MM-DD.md` の `- [ ]` を `- [x]` にして `dayloop import` すると完了になります。`## 今日のタスク` の下に `- [ ] 新しい行` を足すと仕事になります。

## MCP

```powershell
dayloop mcp
```

stdio の JSON-RPC。クライアント設定は [mcp-clients.md](mcp-clients.md)。`plan_day`、`check_in`、`close_day` は、質問を返す前に証跡と既知の枝を適用する。`get_today` は読むだけで、台帳を変えない。

通常の接続では台帳の読取りと変更ができます。AI依頼の受領側には `dayloop mcp --worker` を使います。受付番号は共有内容を確認してから「AI依頼」で発行し、専用クライアントへ渡してください。戻った成果物をレビューし、完了するか差し戻すかを本人が決めます。

## 2026-10-03: 相手待ちと依頼変更

日別タスクとは独立した約束台帳を追加しました。未決着の約束と確認予定は日次終了後も残ります。CLI/MCPの共通入力、変更提案の本人確認、検証手順は [約束台帳ガイド](plans/commitment-tracking/GUIDE.md)、会話用の入力は [プロンプト](plans/commitment-tracking/acceptance-prompt.md) を参照してください。
