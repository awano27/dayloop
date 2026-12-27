"""Check the end-of-day and snooze flows with isolated, fictional Dayloop ledgers."""
import argparse
import hashlib
import json
import re
import sqlite3
import tempfile
from contextlib import closing
from datetime import date, datetime, time, timedelta, timezone
from pathlib import Path

from playwright.sync_api import Error, expect, sync_playwright

from work_smoke import Ledger, click, fill, fits, submit


VIEWPORT = {"width": 390, "height": 844}


def at(day, hour, minute=0):
    return datetime.combine(day, time(hour, minute)).astimezone()


def sql(ledger, query):
    path = ledger.home / "dayloop.db"
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        return db.execute(query).fetchall()


def setup(tab, now):
    tab.set_viewport_size(VIEWPORT)
    tab.clock.set_fixed_time(now)
    tab.emulate_media(reduced_motion="reduce")
    tab.evaluate("""() => {
      Object.defineProperty(navigator, "clipboard", {value: {
        writeText: async () => {throw Error("This test does not use the clipboard")}
      }});
      const state = () => [document.querySelector("nav [aria-current]").dataset.id,
        document.querySelector("#editor").open ? document.querySelector("#dialog-title").textContent : ""];
      const record = window.uxMetrics = {buttons: [], fields: [], screens: [state()]};
      document.addEventListener("click", event => {
        const b = event.target.closest("button");
        if (b) record.buttons.push(b.dataset.do || b.id);
      }, true);
      document.addEventListener("input", event => {
        if (!record.fields.includes(event.target)) record.fields.push(event.target);
      }, true);
      new MutationObserver(() => {
        const next = state(), last = record.screens.at(-1);
        if (next[0] !== last[0] || next[1] !== last[1]) record.screens.push(next);
      }).observe(document.body, {attributes:true,childList:true,subtree:true});
    }""")


def counts(tab):
    # A screen change includes entering/leaving a dialog. Page changes are also
    # counted independently. Fixture setup, screenshots and app shutdown are excluded.
    return tab.evaluate("""() => {
      const {buttons,fields,screens} = window.uxMetrics;
      return {actions:buttons,button_count:buttons.length,input_count:fields.length,
        transitions:screens.length-1,page_changes:screens.slice(1).filter((s,i)=>screens[i][0]!==s[0]).length};
    }""")


def capture(tab, shots, name):
    fits(tab, name, None)
    if shots:
        tab.screenshot(path=str(shots / f"close-{name}.png"), animations="disabled")


def visible_controls(tab, selector):
    return tab.locator(selector).evaluate_all("""buttons => buttons.filter(b => {
      const r = b.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.left >= 0 && r.right <= innerWidth &&
        r.top >= 0 && r.bottom <= innerHeight && !b.disabled &&
        b.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
    }).length""")


def shift(ledger):
    today = date.today()
    # Freeze just the planning clock. Seed each case with normal CLI actions.
    ledger.home.mkdir()
    (ledger.home / ".demo").write_text("Synthetic clock", encoding="utf-8")
    ledger.work("day", date=str(today), start="09:00", end="18:00", off=False, busy=[],
                confirmed=True, expected_revision=0, op_id="schedule")
    return today


def sample_delivery(ledger, day, recipient="A社", task_ids=()):
    return ledger.work("delivery", recipient=recipient, artifact="提案書", deadline=at(day, 17).isoformat(),
                       evidence="架空の定例会で合意", source="manual", task_ids=list(task_ids),
                       commitment_ids=[], expected_revision=0, confirmed=True, op_id=recipient)["delivery"]


def end_of_day(ledger, browser, shots, before):
    today = shift(ledger)
    now = at(today, 15)
    ledger.cli("add", "提案書の最終チェック", "--estimate", "45")
    task, = ledger.work("portfolio")["tasks"]
    deadline = at(today, 17).isoformat()
    delivery = sample_delivery(ledger, today, task_ids=[task["id"]])
    ledger.cli("done", task["id"])
    journal = ledger.home / "days" / f"{today}.md"
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, now)
        progress = tab.locator(".progress strong")
        expect(progress).to_have_text(re.compile(r"1\s*/\s*1"))
        assert tab.evaluate("data.planning_at.slice(11,16)") == "15:00"
        capture(tab, shots, "01-work-done")
        click(tab, "#body [data-do=closure]")
        expect(tab.locator("#editor")).to_be_visible()
        check = tab.locator("#fields").inner_text()
        in_dialog = visible_controls(tab, "#fields [data-do=delivery-submit]")
        capture(tab, shots, "02-close-dialog")
        submit(tab)
        expect(tab.locator("#status")).to_contain_text("日誌")
        expect(progress).to_have_text(re.compile(r"1\s*/\s*1"))
        saved = journal.read_bytes()
        stamp, = sql(ledger, "SELECT closed_at FROM days WHERE closed_at IS NOT NULL")
        assert stamp[0] and saved
        pending, = ledger.work("portfolio")["deliveries"]
        assert pending == delivery | {"lineage_ids": [task["id"]]}
        controls = "#body [data-do=delivery-submit]"
        after_save = visible_controls(tab, controls)
        capture(tab, shots, "03-saved")
        scroll = tab.evaluate("scrollY")
        if scroll:
            tab.evaluate("scrollTo(0,0)")
            capture(tab, shots, "04-top")
        at_top = visible_controls(tab, controls)
        top = tab.locator("#body .column").first.locator("section").first.inner_text()
        result = {"clock": now.isoformat(), "deadline": deadline, "linked_tasks": 1, "completed_tasks": 1,
                  "start": "今日・関連作業が完了した状態", "progress": progress.inner_text(),
                  "close_dialog": check, "dialog_submit_controls": in_dialog, "top_text": top,
                  "immediate_submit_controls": after_save, "top_submit_controls": at_top,
                  "save": counts(tab), "pending_after_save": 1}
        if before:
            assert "提出" not in check and "今日の仕事を終了しました" in top
            assert in_dialog == at_top == 0
        else:
            assert in_dialog > 0 and after_save > 0 and at_top > 0
            expect(tab.locator("#pending-submit")).to_be_focused()
            for body in [check, top]:
                assert all(label in body for label in ("A社", "提案書", "17:00", "未確認", "1件")), body
        click(tab, controls)
        fill(tab, evidence="A社宛の架空の送信控えを確認")
        submit(tab)
        final, = ledger.work("portfolio")["deliveries"]
        assert final["id"] == delivery["id"] and final["status"] == "submitted"
        assert final["submission_evidence"] == "A社宛の架空の送信控えを確認"
        assert not tab.locator(controls).count()
        assert saved == journal.read_bytes()
        assert sql(ledger, "SELECT closed_at FROM days WHERE closed_at IS NOT NULL") == [stamp]
        result.update(through_submission=counts(tab), journal_unchanged=True, pending_after_confirmation=0)
        capture(tab, shots, "05-submitted")
        return result


def follow_up(ledger, browser, shots, before):
    today = shift(ledger)
    delivery = sample_delivery(ledger, today)
    tomorrow = today + timedelta(days=1)
    revisit = at(tomorrow, 9, 15)
    when = revisit.strftime("%Y-%m-%dT%H:%M")
    memo = "A社の受付控えを確認 <架空>"
    journal = ledger.home / "days" / f"{today}.md"
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, at(today, 15))
        click(tab, "#body [data-do=closure]")
        click(tab, "#fields [data-do=delivery-check]")
        expect(tab.locator("#fields [name=next_check]")).to_have_value(f"{today}T15:30")
        fill(tab, next_check=when, action=memo)
        # The confirmation step should reopen automatically with the new plan.
        click(tab, "#submit")
        expect(tab.locator("#fields .submission-panel")).to_contain_text(memo)
        expect(tab.locator("#fields .submission-panel")).to_contain_text("09:15")
        assert not sql(ledger, "SELECT closed_at FROM days WHERE closed_at IS NOT NULL")
        held, = ledger.work("portfolio")["deliveries"]
        assert held["status"] == "open" and held["revision"] == delivery["revision"] + 1
        assert held["follow_up"]["action"] == memo and held["deadline"] == delivery["deadline"]
        assert datetime.fromisoformat(held["follow_up"]["next_check"].replace("Z", "+00:00")) == revisit
        capture(tab, shots, "08-follow-up")
        submit(tab)
        saved = journal.read_bytes()
        expect(tab.locator("#pending-submit")).to_contain_text(memo)
        expect(tab.locator("#pending-submit")).to_be_focused()
        assert visible_controls(tab, "#pending-submit [data-do=delivery-check]") == 1
        capture(tab, shots, "09-saved-follow-up")
        save_counts = counts(tab)
        # Re-read from the app, not the hidden dialog's old DOM.
        click(tab, "#refresh")
        click(tab, "#pending-submit [data-do=delivery-check]")
        expect(tab.locator("#fields [name=next_check]")).to_have_value(when)
        expect(tab.locator("#fields [name=action]")).to_have_value(memo)
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).not_to_be_visible()
        checks = ledger.work("brief", date=str(tomorrow))["submission_checks"]
        assert [d["id"] for d in checks] == [delivery["id"]]
        assert checks[0]["follow_up"] == held["follow_up"]
        click(tab, "#pending-submit [data-do=delivery-submit]")
        fill(tab, evidence="架空の受付完了画面を確認")
        submit(tab)
        expect(tab.locator("#pending-submit")).to_have_count(0)
        settled, = ledger.work("portfolio")["deliveries"]
        assert settled["status"] == "submitted" and not settled.get("follow_up")
        assert not ledger.work("brief", date=str(tomorrow))["submission_checks"]
        assert saved == journal.read_bytes()
        assert sql(ledger, "SELECT action FROM work_changes WHERE kind='delivery' ORDER BY seq") == [
            ("create",), ("follow_up",), ("submit",)]
        assert not (ledger.home / "notify.txt").exists()
        return {"next_check": revisit.isoformat(), "save": save_counts, "tracked_next_day": True,
                "pending_after_confirmation": 0, "journal_unchanged": True}


def multiple(ledger, browser, shots, before):
    today = shift(ledger)
    sample_delivery(ledger, today)
    overdue = sample_delivery(ledger, today - timedelta(days=1), "B社")
    sample_delivery(ledger, today + timedelta(days=1), "C社")
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, at(today, 15))
        click(tab, "#body [data-do=closure]")
        panel = tab.locator("#fields .submission-panel")
        expect(panel.locator("h2")).to_contain_text("2件")
        expect(panel.locator(".submit-line").first).to_contain_text("期限経過")
        expect(panel.locator(".submit-line").first).to_contain_text("B社")
        assert visible_controls(tab, "#fields [data-do=delivery-submit]") == 1
        capture(tab, shots, "10-overdue")
        click(tab, "#fields .submission-panel summary")
        expect(panel).to_contain_text("A社")
        expect(panel).not_to_contain_text("C社")
        expect(panel).not_to_contain_text("未提出")
        click(tab, "#fields [data-do=delivery-submit]")
        expect(tab.locator("#fields")).to_contain_text("B社")
        tab.keyboard.press("Escape")
        expect(panel.locator("h2")).to_contain_text("2件")
        assert not sql(ledger, "SELECT closed_at FROM days WHERE closed_at IS NOT NULL")
        click(tab, "#fields [data-do=delivery-submit]")
        fill(tab, evidence="B社の控えを確認")
        click(tab, "#submit")
        expect(panel.locator("h2")).to_contain_text("1件")
        expect(panel).to_contain_text("A社")
        expect(panel).not_to_contain_text("B社")
        submit(tab)
        expect(tab.locator("#pending-submit")).to_contain_text("1件")
        expect(tab.locator("#pending-submit")).to_contain_text("A社")
        saved = ledger.work("portfolio")["deliveries"]
        assert [d["id"] for d in saved if d["status"] == "submitted"] == [overdue["id"]]
        return {"initial_open": 3, "today_or_overdue": 2, "first": "B社", "pending_after_save": 1}


def closure_snapshot(ledger, browser, shots, before):
    """Use the version shown in the close dialog, then reject an edit to that version."""
    today = shift(ledger)
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, at(today, 15))
        # A second instance has registered a submission since Today was opened.
        d = sample_delivery(ledger, today)
        click(tab, "#body [data-do=closure]")
        expect(tab.locator("#fields .submission-panel")).to_contain_text("A社")
        click(tab, "#fields [data-do=delivery-check]")
        fill(tab, action="画面で確認")
        ledger.work("delivery-check", id=d["id"], expected_revision=d["revision"], op_id="elsewhere",
                    confirmed=True, next_check=at(today, 16, 30).isoformat(), action="別画面で確認")
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("変更")
        expect(tab.locator("#fields [name=action]")).to_have_value("画面で確認")
        assert not sql(ledger, "SELECT closed_at FROM days WHERE closed_at IS NOT NULL")
        assert sql(ledger, "SELECT revision FROM work_records WHERE kind='delivery'") == [(2,)]
        capture(tab, shots, "12-follow-up-stale")
        tab.keyboard.press("Escape")
        expect(tab.locator("#warning")).to_contain_text("保存されていません")
        tab.keyboard.press("Escape")
        expect(tab.locator("#fields .submission-panel")).to_contain_text("別画面で確認")
        click(tab, "#fields [data-do=delivery-check]")
        expect(tab.locator("#fields [name=action]")).to_have_value("別画面で確認")
        expect(tab.locator("#fields [name=next_check]")).to_have_value(f"{today}T16:30")
        fill(tab, action="内容を再確認した対応")
        click(tab, "#submit")
        expect(tab.locator("#fields .submission-panel")).to_contain_text("内容を再確認した対応")
        submit(tab)
        final, = ledger.work("portfolio")["deliveries"]
        assert final["revision"] == 3 and final["status"] == "open"
        return {"stale_write_rejected": True, "successful_follow_ups": 2, "pending_after_save": 1}


def no_checks(ledger, browser, shots, kind):
    today = shift(ledger)
    if kind == "future":
        sample_delivery(ledger, today + timedelta(days=1))
    elif kind == "submitted":
        d = sample_delivery(ledger, today)
        ledger.work("submit", id=d["id"], expected_revision=d["revision"], evidence="架空の受付控えを確認",
                    confirmed=True, op_id="done")
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, at(today, 15))
        click(tab, "#body [data-do=closure]")
        expect(tab.locator("#fields .submission-panel")).to_have_count(0)
        submit(tab)
        expect(tab.locator("#pending-submit")).to_have_count(0)
        assert sql(ledger, "SELECT count(*) FROM days WHERE closed_at IS NOT NULL") == [(1,)]
        capture(tab, shots, "11-" + kind)
        result = counts(tab)
        assert result["button_count"] == 2 and result["input_count"] == 0
        return result


def future(ledger, browser, shots, before):
    return no_checks(ledger, browser, shots, "future")


def submitted(ledger, browser, shots, before):
    return no_checks(ledger, browser, shots, "submitted")


def no_delivery(ledger, browser, shots, before):
    return no_checks(ledger, browser, shots, "none")


def reminder_row(ledger):
    row, = sql(ledger, """SELECT c.data,c.revision,d.snooze_until,d.delivered_at
        FROM commitments c LEFT JOIN reminder_delivery d
        ON c.id=d.commitment_id AND c.next_check=d.next_check""")
    item = json.loads(row[0])
    return {"reply_due": item["reply_due"], "next_check": item["next_check"],
            "revision": row[1], "snooze_until": row[2], "delivered_at": row[3]}


def snooze(ledger, browser, shots, before):
    today = date.today()
    now = at(today, 15)
    request = {"op_id": "wait", "counterparty": "調達部", "request": "納期の確認",
               "source": "manual", "evidence": "架空の依頼メモ", "reply_due": at(today, 17).isoformat(),
               "next_check": at(today - timedelta(days=1), 16, 30).isoformat()}
    ledger.cli("commitment", "register", "--json", json.dumps(request, ensure_ascii=False))
    original = reminder_row(ledger)
    assert original["snooze_until"] is None and original["delivered_at"] is None
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, now)
        assert tab.evaluate("[due().length, data.waiting_count]") == [1, 0]
        click(tab, "#body [data-do=promise]")
        expect(tab.locator("#fields [data-do=later]")).to_be_visible()
        op_text = tab.locator("#fields").inner_text()
        capture(tab, shots, "06-reminder")
        # The old executable uses Utc::now for this write even with a simulated
        # browser clock. Bound its actual time with two reads, without sleeping.
        start = datetime.now(timezone.utc)
        click(tab, "#fields [data-do=later]")
        end = datetime.now(timezone.utc)
        current = reminder_row(ledger)
        until = datetime.fromisoformat(current["snooze_until"].replace("Z", "+00:00"))
        assert start <= until - timedelta(minutes=30) <= end
        assert original | {"snooze_until": current["snooze_until"]} == current
        assert not (ledger.home / "notify.txt").exists()
        assert sql(ledger, "SELECT count(*) FROM reminder_delivery WHERE commitment_id<>''") == [(1,)]
        text = tab.locator("#editor" if tab.locator("#editor").is_visible() else "#status").inner_text()
        capture(tab, shots, "07-reserved")
        if before:
            assert "30分後に再通知します" in text and "稼働" not in op_text
        else:
            assert "30分後に再通知します" not in text
            assert "稼働未確認" in op_text and "通知処理" in text and "確認できません" in text
            assert "remind --watch" in op_text or "Reminders.cmd" in op_text
        return {"browser_clock": now.isoformat(), "server_write_utc_bounds": [start.isoformat(), end.isoformat()],
                "start": "今日・確認時刻を過ぎた依頼1件、止まっている作業0件、画面のみ起動",
                "operation_text": op_text, "result": text, "reserve": counts(tab),
                "before": original, "after": current, "notifications": 0}


def main():
    cases = [end_of_day, follow_up, multiple, future, submitted, no_delivery, closure_snapshot, snooze]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--before", action="store_true", help="assert the old behavior on a baseline binary")
    parser.add_argument("--shots", type=Path)
    parser.add_argument("--case", choices=[test.__name__ for test in cases] + ["closing"])
    opts = parser.parse_args()
    if opts.before and opts.case not in (None, "closing", "end_of_day", "snooze"):
        parser.error("--before supports only end_of_day and snooze")
    exe = opts.exe.resolve(strict=True)
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    metrics = {"before": opts.before, "viewport": VIEWPORT, "sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(headless=True)
        try:
            for test in cases:
                if opts.before and test not in (end_of_day, snooze):
                    continue
                if opts.case and opts.case != test.__name__ and not (opts.case == "closing" and test != snooze):
                    continue
                with tempfile.TemporaryDirectory(prefix="dayloop-ux-close-") as directory:
                    metrics[test.__name__] = test(Ledger(directory, exe), browser, opts.shots, opts.before)
                    print(test.__name__, "passed", flush=True)
        finally:
            browser.close()
    if opts.shots:
        (opts.shots / "close-metrics.json").write_text(json.dumps(metrics, ensure_ascii=False, indent=2),
                                                        encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except (Error, AssertionError) as exc:
        # Playwright diagnostics can include the private launch URL.
        safe = re.sub(r"https?://\S+", "[local]", str(exc) or type(exc).__name__)
        raise RuntimeError(safe).with_traceback(exc.__traceback__) from None
