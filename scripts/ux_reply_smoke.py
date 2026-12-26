"""Measure Dayloop's unsent reply and edited stand-up in local, disposable ledgers.

Use --before with the original binary. Menu transitions and dialog opens/closes
are separate from control activations. One uninterrupted field edit counts once.
"""
import argparse
import hashlib
import json
import re
import sqlite3
import tempfile
import traceback
from contextlib import closing
from datetime import date, datetime, time
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from work_smoke import Ledger, click, page, ready, submit


EXTRA = "図表は明日の確認でよろしいでしょうか。"
NOTE = "営業部にも共有予定です。"
TASK = "提案書の最終チェック"
VIEWPORT = {"width": 1280, "height": 720}


def begin(tab):
    tab.set_viewport_size(VIEWPORT)
    fixed = datetime.combine(date.today(), time(15)).astimezone()
    tab.clock.set_fixed_time(fixed)
    # Do not record text, IDs or locations. The ledger fixture already restricts
    # network traffic to the ephemeral dashboard's own loopback origin.
    return tab.evaluate("""() => {
      const counts = window.uxCounts = {
        buttons:0, choices:0, text_insertions:0, menu_changes:0,
        dialogs_opened:0, dialogs_closed:0, clipboard_writes:0
      };
      Object.defineProperty(navigator, 'clipboard', {value:{
        writeText:async value => {
          counts.clipboard_writes++;
          if (!window.uxCanCopy) throw Error('test clipboard unavailable');
          window.uxCopy = value;
        }
      }});
      document.addEventListener('click', event => {
        if (event.target.closest('button')) counts.buttons++;
      }, true);
      document.addEventListener('change', event => {
        if (event.target.matches('select,input[type=radio],input[type=checkbox]')) counts.choices++;
      }, true);
      let editing;
      document.addEventListener('input', event => {
        if (editing !== event.target && event.target.matches('textarea,input[type=text]')) {
          editing = event.target;
          counts.text_insertions++;
        }
      }, true);
      document.addEventListener('focusout', () => { editing = null; }, true);
      const nav = document.getElementById('nav');
      const current = () => nav.querySelector('[aria-current]')?.dataset.id;
      let previous = current();
      new MutationObserver(() => {
        if (current() !== previous) counts.menu_changes++;
        previous = current();
      }).observe(nav, {attributes:true, childList:true, subtree:true});
      const dialog = document.getElementById('editor');
      new MutationObserver(records => {
        for (const record of records) {
          if (record.oldValue === null) counts.dialogs_opened++;
          else counts.dialogs_closed++;
        }
      }).observe(dialog, {attributeFilter:['open'], attributeOldValue:true});
      return {date:data.date, browser:localInput(new Date()), app:data.planning_at, demo:data.demo};
    }""")


def counts(tab):
    measured = tab.evaluate("window.uxCounts")
    measured["operations"] = measured["buttons"] + measured["choices"]
    measured["screen_changes"] = sum(measured[key] for key in
                                     ("menu_changes", "dialogs_opened", "dialogs_closed"))
    return measured


def append(tab, field, fragment):
    original = field.input_value()
    field.press("Control+End")
    tab.keyboard.insert_text("\n" + fragment)
    edited = original + "\n" + fragment
    expect(field).to_have_value(edited)
    return edited


def shot(tab, shots, name):
    assert tab.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if tab.locator("#editor").is_visible():
        assert tab.locator("#editor").evaluate("d => d.scrollWidth <= d.clientWidth")
    if shots:
        if name.startswith("10-"):
            # Let the completed-task toast clear. Keep the edited last line and
            # the planned/done sections in view without modifying the draft.
            expect(tab.locator("#status")).not_to_be_visible()
            tab.locator("#report-draft").evaluate("d => {d.scrollTop = d.scrollHeight}")
        tab.screenshot(path=str(shots / f"reply-{name}.png"), full_page=name.startswith("10-"))


def database(ledger):
    return sqlite3.connect((ledger.home / "dayloop.db").as_uri() + "?mode=ro", uri=True)


def reply(ledger, browser, shots, before):
    with ledger.screen(browser, "demo") as tab:
        ledger.attach_demo()
        clock = begin(tab)
        assert clock["demo"] and clock["app"].endswith("T15:00:00")
        click(tab, "#body [data-do=compare-candidate]")
        tab.locator("#impact-result [data-choice=brief] input").check()
        edited = append(tab, tab.locator("#draft-reply"), EXTRA)
        shot(tab, shots, "09-edited")
        with tab.expect_response(lambda r: r.url.endswith("/api") and
                                 r.request.post_data_json["action"] == "work_accept") as accepted:
            submit(tab)
        result = accepted.value.json()
        assert not result["sent"] and result["booking"]["choice"] == "brief"
        assert EXTRA not in json.dumps(accepted.value.request.post_data_json, ensure_ascii=False)
        task = result["task"]
        assert task["state"] == "planned" and task["estimate_min"] == 15
        with closing(database(ledger)) as db:
            assert db.execute("SELECT count(*) FROM tasks WHERE id=?", (task["id"],)).fetchone() == (1,)
            assert db.execute("SELECT count(*) FROM work_records WHERE kind='booking'").fetchone() == (1,)
            assert not any(EXTRA in line for line in db.iterdump())
        status = tab.locator("#status").inner_text()
        assert "返信" in status
        shot(tab, shots, "09-accepted")
        page(tab, "inbox")
        page(tab, "today")
        click(tab, f"#body [data-do=edit-task][data-id='{task['id']}']")
        expect(tab.locator("#dialog-title")).to_have_text(task["title"])
        shot(tab, shots, "09-task")
        reopen = tab.locator("#editor").get_by_role("button", name="返信案を開く")
        measured = counts(tab)
        assert measured["text_insertions"] == 1 and measured["clipboard_writes"] == 0, measured
        assert measured["menu_changes"] == 2 and measured["choices"] == 1
        if before:
            expect(reopen).to_have_count(0)
            assert EXTRA not in tab.locator("#editor").inner_text()
            assert EXTRA not in tab.locator("#editor textarea").evaluate_all("els => els.map(e => e.value).join('')")
        else:
            reopen.click()
            ready(tab)
            expect(tab.locator("#editor textarea").first).to_have_value(edited)
            shot(tab, shots, "09-reopened")
        return {"clock": clock, "through_task_dialog": measured, "end": counts(tab),
                "edited_reply_reopened": not before, "bookings": 1, "sent": result["sent"]}


def report(ledger, browser, shots, before):
    today = date.today().isoformat()
    ledger.cli("add", TASK, "--estimate", "15")
    task, = ledger.work("portfolio")["tasks"]
    ledger.work("day", date=today, start="15:00", end="18:00", off=False, busy=[],
                op_id="fixture-calendar", confirmed=True, expected_revision=0)
    deadline = datetime.combine(date.today(), time(17)).astimezone().isoformat()
    ledger.work("delivery", recipient="A社", artifact="提案書", source="manual", deadline=deadline,
                evidence="架空の定例会", task_ids=[task["id"]], commitment_ids=[],
                op_id="fixture-proposal", expected_revision=0, confirmed=True)
    with ledger.screen(browser) as tab:
        clock = begin(tab)
        assert not clock["demo"] and clock["date"] == today
        page(tab, "report")
        draft = tab.locator("#report-draft")
        expect(draft).to_have_value(re.compile("朝会"))
        assert TASK + "（予定" in draft.input_value()
        edited = append(tab, draft, NOTE)
        shot(tab, shots, "10-edited")
        page(tab, "today")
        click(tab, f"#body [data-do=edit-task][data-id='{task['id']}']")
        tab.locator("#task-action").select_option("finish_task")
        submit(tab)
        page(tab, "report")
        expect(draft).to_have_value(edited)
        current = ledger.work("report", kind="standup", date=today)
        done = TASK + "（完了）"
        assert done in current["draft"] and "提案書 の提出を確認" in current["draft"]
        assert not current["sent"]
        shot(tab, shots, "10-return")
        returned = counts(tab)
        assert returned["menu_changes"] == 3 and returned["text_insertions"] == 1
        assert returned["clipboard_writes"] == 0
        if before:
            assert done not in draft.input_value() and TASK + "（予定" in draft.input_value()
            expect(tab.get_by_role("button", name="この変更を反映")).to_have_count(0)
            click(tab, "[data-do=report-build]")
            expect(tab.locator("#editor")).to_contain_text("置き換わります")
            expect(draft).to_have_value(edited)
            submit(tab)
            expect(draft).to_have_value(current["draft"])
            assert NOTE not in draft.input_value()
            shot(tab, shots, "10-replaced")
            applied = counts(tab)
            append(tab, draft, NOTE)
        else:
            tab.get_by_role("button", name="この変更を反映").first.click()
            ready(tab)
            applied = counts(tab)
        value = draft.input_value()
        assert value.count(NOTE) == 1 and value.count(done) == 1 and TASK + "（予定" not in value
        shot(tab, shots, "10-final")
        with closing(database(ledger)) as db:
            assert db.execute("SELECT state FROM tasks WHERE id=?", (task["id"],)).fetchone() == ("done",)
            assert not any(NOTE in line for line in db.iterdump())
        assert ledger.work("portfolio")["deliveries"][0]["status"] == "open"
        return {"clock": clock, "through_return": returned, "through_update": applied, "end": counts(tab),
                "note_preserved_on_update": not before, "tasks_completed": 1, "submission_confirmed": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", action="store_true")
    parser.add_argument("--case", choices=("09","10"))
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--shots", type=Path)
    opts = parser.parse_args()
    exe = opts.exe.resolve(strict=True)
    metrics = {"before": opts.before, "viewport": VIEWPORT,
               "binary_sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        try:
            for number, case in (("09",reply), ("10",report)):
                if opts.case and opts.case != number:
                    continue
                with tempfile.TemporaryDirectory(prefix="dayloop-reply-") as root:
                    metrics[case.__name__] = case(Ledger(root, exe), browser, opts.shots, opts.before)
        finally:
            browser.close()
    result = json.dumps(metrics, ensure_ascii=False, indent=2)
    if opts.shots:
        (opts.shots / "reply-metrics.json").write_text(result + "\n", encoding="utf-8")
    print(result)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        # A startup failure in page.goto() can include the fragment key.
        raise SystemExit(re.sub(r"https?://\S+", "[local]", traceback.format_exc())) from None
