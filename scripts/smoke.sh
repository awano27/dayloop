#!/usr/bin/env bash
# Smoke test. Isolated DAYLOOP_HOME.
#   bash scripts/smoke.sh
#   DAYLOOP_BIN=/path/to/dayloop.exe bash scripts/smoke.sh
set -euo pipefail
trap 'if [ "$?" -ne 0 ]; then echo "SMOKE: FAILURES" >&2; fi' EXIT
# Never reuse a previous test's files or a caller's configured ledger.
DAYLOOP_HOME=$(mktemp -d "${TMPDIR:-/tmp}/dayloop-smoke.XXXXXXXX")
echo "Smoke data: $DAYLOOP_HOME"
ROOT="$(dirname "$0")/.."
if [ -n "${DAYLOOP_BIN:-}" ]; then
  BIN="$DAYLOOP_BIN"
elif [ -x "$ROOT/target/release/dayloop" ]; then
  BIN="$ROOT/target/release/dayloop"
else
  BIN="$ROOT/target/release/dayloop.exe"
fi
# Do not inherit accounts, integrations, or a user's profile in the app.
dayloop() {
  env -i "SystemRoot=${SYSTEMROOT:-${SystemRoot:-}}" "WINDIR=${WINDIR:-}" \
    HOME="$DAYLOOP_HOME" USERPROFILE="$DAYLOOP_HOME" \
    LOCALAPPDATA="$DAYLOOP_HOME" APPDATA="$DAYLOOP_HOME" \
    TEMP="$DAYLOOP_HOME" TMP="$DAYLOOP_HOME" DAYLOOP_HOME="$DAYLOOP_HOME" \
    DAYLOOP_INTERACTIVE="${interactive:-0}" "$BIN" "$@"
}

D1=2026-09-01
D2=2026-09-02
D3=2026-09-03
step() { echo; echo "### $*"; }
expect_code() {
  local want=$1 got=0
  shift
  dayloop "$@" || got=$?
  if [ "$got" != "$want" ]; then
    echo "!!! $1: expected exit $want, got $got" >&2
    return 1
  fi
}

# The same title may also appear in the opening recommendation (まず).
# Only a single row beginning with the eight-character ID is a match.
lookup_id() {
  local title=$1
  shift
  dayloop "$@" | awk -v title="$title" '
    length($1) == 8 && $1 ~ /^[A-Z0-9]+$/ && index($0, title) { id=$1; n++ }
    END {
      if (n != 1) {
        print "Expected one ID for " title ", got " n+0 > "/dev/stderr"
        exit 1
      }
      print id
    }'
}

step "1. add tasks on $D1"
dayloop add "仕様書レビュー" --due $D2 --date $D1
dayloop add "PR #12 を直す" --estimate 60 --date $D1
dayloop add "経費精算" --date $D1
dayloop add "いつかやる調査" --backlog
dayloop today --date $D1

step "2. close --yes must fail with exit 2 (3 open)"
expect_code 2 close --date $D1 --yes

step "3. reason required for notdone"
ID1=$(lookup_id '仕様書レビュー' today --date $D1)
ID2=$(lookup_id 'PR #12 を直す' today --date $D1)
ID3=$(lookup_id '経費精算' today --date $D1)
echo "ids: $ID1 $ID2 $ID3"
expect_code 1 notdone "$ID2" --reason ""

step "4. done / notdone(reason) / carry via CLI"
dayloop done "$ID1" --evidence "架空のレビュー記録 #12"
expect_code 1 notdone "$ID2" --reason "   "
dayloop notdone "$ID2" --reason "レビュー待ちで着手できず"
# Keep this chain off D2: plan/check there would replay the learned carry
# for the same title before the explicit carry-limit checks in step 9.
dayloop carry "$ID3" --reason "領収書が届いていない" --to $D3

step "5. close $D1 now succeeds"
expect_code 0 close --date $D1 --yes
dayloop today --date $D1

step "6. candidates: add, dedupe by ref, reject blocks re-add"
dayloop candidates add "田中さんに返信" --source teams --ref teams:msg:1
dayloop candidates add "田中さんに返信(重複)" --source teams --ref teams:msg:1
dayloop candidates add "月次報告を送る" --source outlook --ref mail:99
dayloop candidates list
CID=$(lookup_id '月次報告' candidates list)
dayloop candidates reject "$CID"
dayloop candidates add "月次報告を送る(再)" --source outlook --ref mail:99

step "7. plan $D2 interactively via piped answers"
# prompts: candidate 田中 -> 1 (today), backlog いつかやる -> 1 (today), confirm -> 1
printf '1\n1\n1\n' | interactive=1 dayloop plan --date $D2
dayloop today --date $D2

step "8. check: start one, confirm the remaining task"
IDT=$(lookup_id '田中さんに返信' today --date $D2)
dayloop start "$IDT"
printf '1\n' | interactive=1 dayloop check --date $D2
dayloop today --date $D2

step "9. carry limit: carry 経費精算 up to 3 then 4th is blocked"
IDC=$(lookup_id '経費精算' today --date $D3)
dayloop carry "$IDC" --reason "2回目" --to 2026-09-04
IDC2=$(lookup_id '経費精算' today --date 2026-09-04)
dayloop carry "$IDC2" --reason "3回目" --to 2026-09-07
IDC3=$(lookup_id '経費精算' today --date 2026-09-07)
expect_code 1 carry "$IDC3" --reason "4回目" --to 2026-09-08
dayloop carry "$IDC3" --reason "期限変更" --to 2026-09-08 --reschedule 2026-09-10
dayloop today --date 2026-09-08

step "10. split"
IDS=$(lookup_id '経費精算' today --date 2026-09-08)
dayloop split "$IDS" --reason "大きすぎる" --into "領収書を集める" --into "申請フォーム入力" --to 2026-09-09
dayloop today --date 2026-09-09

step "11. markdown import: tick [x] on 田中 in $D2 md and add a new line"
MD="$DAYLOOP_HOME/days/$D2.md"
cat "$MD"
python -I -B - "$MD" <<'EOF'
import sys
from pathlib import Path
p = Path(sys.argv[1])
s = p.read_text(encoding="utf-8")
task = "- [ ] 着手中 田中さんに返信"
heading = "## 今日のタスク\n"
assert s.count(task) == 1 and s.count(heading) == 1
s = s.replace(task, "- [x] 田中さんに返信")
s = s.replace(heading, heading + "- [ ] Markdownから追加したタスク\n")
p.write_text(s, encoding="utf-8")
EOF
dayloop import --date $D2
dayloop today --date $D2

step "12. close $D2 interactively: remaining open -> answers"
# 月次報告 was rejected; 田中 was completed by import. Two open tasks remain.
printf '1\n2\n理由テスト\n' | interactive=1 dayloop close --date $D2
expect_code 0 close --date $D2 --yes

step "13. retro for week of $D2 (non-interactive)"
dayloop retro --date $D2 --yes

step "14. doctor"
dayloop doctor

step "15. plan $D3 must not be blocked (D2 closed)"
printf '1\n' | interactive=1 dayloop plan --date $D3

echo
echo "=== md for $D2 ==="
cat "$DAYLOOP_HOME/days/$D2.md"
echo
echo "SMOKE: ALL EXPECTATIONS MET"
