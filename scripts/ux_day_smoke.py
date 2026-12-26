"""Exercise the full 15:00 decision and end-of-day loop. No account, real clipboard or notification."""
import argparse
import hashlib
import json
import re
import tempfile
import traceback
from datetime import date, datetime, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, click, fill, fits, page, ready, submit
from ux_close_smoke import counts, setup, sql, visible_controls
from ux_impact_smoke import comparison


def run(ledger, browser, shots, width):
    with ledger.screen(browser, "demo", width=width) as tab:
        ledger.attach_demo()
        setup(tab, datetime.combine(date.today(), datetime.min.time()).replace(hour=15))
        tab.set_viewport_size({"width": width, "height": 720 if width == 1280 else 844})

        def capture(name):
            fits(tab, name, None)
            if shots:
                tab.screenshot(path=str(shots / f"day-{width}-{name}.png"), animations="disabled")

        def complete(task):
            click(tab, f"#body [data-do=edit-task][data-id='{task['id']}']")
            tab.locator("#task-action").select_option("finish_task")
            submit(tab)
            assert tab.evaluate("id=>data.tasks.find(t=>t.id===id).state", task["id"]) == "done"

        assert tab.evaluate("data.planning_at.slice(11,16)") == "15:00"
        before = ledger.work("portfolio")
        proposal = next(t for t in before["tasks"] if t["title"] == "提案書を作成して提出")
        assert proposal["estimate_min"] == 45
        terms = tab.evaluate("data.commitments.find(c=>c.request==='金額と納期').id")
        original, = before["deliveries"]
        assert original["buffer_min"] == 0 and original["continuous"]
        assert tab.evaluate("id => data.blocked_task_ids.includes(id)", proposal["id"])
        capture("01-today")
        line = "今日15時10分までに契約書をレビューする 30分"
        tab.locator("#today-line").fill(line)
        click(tab, "#body [data-do=preview-entry]")
        expect(tab.locator("#entry-original")).to_contain_text(line)
        expect(tab.locator("[name=requested_at]")).to_have_value(f"{date.today()}T15:10")
        expect(tab.locator("[name=min]")).to_have_value("30")
        view = comparison(tab, lambda: click(tab, "#fields [data-do=compare]"))
        assert view["max_safe_min"] == 10 and all(not o["safe"] for o in view["options"])
        expect(tab.locator("#impact-advice")).to_contain_text("最大10分")
        for key, answer, over, end, late in (("full", "15:30", 20, "17:15", 15),
                                              ("brief", "15:15", 5, "16:00", 0)):
            opt = next(o for o in view["options"] if o["choice"] == key)
            due = opt["deadlines"][0]
            assert (opt["end"], opt["answer_late_min"], due["finish"], due["late_min"]) == (
                answer, over, end, late)
        capture("02-no-safe")
        new = comparison(tab, lambda: click(tab, "#try-short"))
        short = next(o for o in new["options"] if o["choice"] == "brief")
        assert short["safe"] and short["end"] == "15:10" and short["deadlines"][0]["finish"] == "16:00"
        expect(tab.locator("#impact-result input:checked")).to_have_count(0)
        capture("03-ten")
        tab.locator("[data-choice=brief] input").check()
        edited = tab.locator("#draft-reply").input_value() + "\n図表は明日の確認でよろしいでしょうか。"
        tab.locator("#draft-reply").fill(edited)
        assert before == ledger.work("portfolio")
        submit(tab)
        expect(tab.locator("#reply-result")).to_contain_text("返信は未送信")
        expect(tab.locator("#today-line")).to_have_value("")
        after = ledger.work("portfolio")
        reply, = after["replies"]
        assert (reply["start"], reply["end"], reply["choice"], reply["recorded_at"]) == (
            "15:00", "15:10", "brief", None)
        saved = next(t for t in after["tasks"] if t["id"] == reply["id"])
        assert saved["estimate_min"] == 10 and saved["state"] == "planned"
        assert after["requested_at"][saved["id"]] == f"{date.today()}T15:10"
        assert len(after["tasks"]) == len(before["tasks"]) + 1
        assert after["deliveries"] == before["deliveries"]
        capture("04-unsent")
        page(tab, "inbox")
        page(tab, "today")
        click(tab, f"#body [data-do=edit-task][data-id='{saved['id']}']")
        click(tab, "#fields [data-do=reply-open]")
        expect(tab.locator("#saved-reply")).to_have_value(edited)
        capture("05-reopened")
        tab.keyboard.press("Escape")
        ready(tab)
        expect(tab.locator("#task-action")).to_be_visible()
        tab.locator("#task-action").select_option("finish_task")
        submit(tab)
        assert tab.evaluate("id=>data.tasks.find(t=>t.id===id).state", saved["id"]) == "done"
        assert tab.evaluate("id=>data.blocked_task_ids.includes(id)", proposal["id"])

        # The demo fixes the planning clock only. Match the event stamp of
        # the same temporary ledger for the independently recorded receipt.
        tab.clock.set_fixed_time(datetime.now().astimezone())
        page(tab, "wait")
        click(tab, f"#body [data-do=promise][data-id='{terms}']")
        click(tab, "#fields [data-do=reply]")
        tab.locator("[name=received_items][value=納期]").check()
        expect(tab.locator("#reply-preview")).to_contain_text("提案書")
        fill(tab, evidence="架空の仕入先から納期情報を受領")
        capture("06-receipt")
        submit(tab)
        page(tab, "today")
        assert not tab.evaluate("id=>data.blocked_task_ids.includes(id)", proposal["id"])
        complete(proposal)
        assert ledger.work("portfolio")["deliveries"][0]["status"] == "open"
        capture("07-complete")

        close = f"#body [data-do=closure][data-id='{date.today()}']"
        click(tab, close)
        # A remaining demo task is intentionally waiting for another company's reply.
        # Check any separately outstanding commitment before saving the day.
        decisions = []
        for _ in range(6):
            title = tab.locator("#dialog-title").inner_text()
            if title == "今日の記録を確定":
                break
            decisions.append(title)
            if title == "見積書を確認する":
                tab.locator("#task-action").select_option("continue_waiting")
                click(tab, "#submit")
            elif title in ("金額と納期", "見積書の回答"):
                if title == "金額と納期":
                    tab.locator("#decision").select_option("settle")
                else:
                    later = date.today() + timedelta(days=1)
                    fill(tab, next=f"{later}T15:00")
                fill(tab, evidence="架空の終業時確認")
                submit(tab)
                click(tab, close)
            else:
                raise AssertionError((title, tab.locator("#fields").inner_text()))
        expect(tab.locator("#dialog-title")).to_have_text("今日の記録を確定")
        expect(tab.locator("#fields")).to_contain_text("提出")
        expect(tab.locator("#fields [data-do=delivery-submit]")).to_have_count(1)
        capture("08-close")
        submit(tab)
        expect(tab.locator("#pending-submit")).to_be_focused()
        expect(tab.locator("#pending-submit")).to_contain_text("未確認")
        assert visible_controls(tab, "#body [data-do=delivery-submit]") == 1
        journal = ledger.home / "days" / f"{date.today()}.md"
        saved_journal = journal.read_bytes()
        closed_sql = "SELECT closed_at FROM days WHERE closed_at IS NOT NULL"
        stamp, = sql(ledger, closed_sql)
        assert saved_journal and stamp[0]
        capture("09-journal")
        click(tab, "#body [data-do=delivery-submit]")
        evidence = "架空のA社受付番号 DL-012 を確認"
        fill(tab, evidence=evidence)
        submit(tab)
        final = ledger.work("portfolio")
        submitted, = final["deliveries"]
        assert submitted["id"] == original["id"] and submitted["status"] == "submitted"
        assert submitted["submission_evidence"] == evidence
        assert final["replies"] == after["replies"]
        assert not tab.evaluate("data.submission_checks.length")
        assert not tab.locator("#body [data-do=delivery-submit]").count()
        assert journal.read_bytes() == saved_journal and [stamp] == sql(ledger, closed_sql)
        capture("10-submitted")
        return dict(width=width, request="15:10", reply_preview=short["end"], proposal_preview="16:00",
                    duration=10, unsent_reopened=True, reply_attestations=0, remaining=decisions,
                    pending_before=1, pending_after=0, journal_unchanged=True, closed_at_unchanged=True,
                    **counts(tab))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--shots", type=Path)
    parser.add_argument("--width", type=int, choices=(1280,390))
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    if args.shots:
        args.shots.mkdir(exist_ok=True, parents=True)
    results = {"exe_sha256": hashlib.sha256(exe.read_bytes()).hexdigest(), "days":[]}
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        try:
            for width in ([args.width] if args.width else [1280,390]):
                with tempfile.TemporaryDirectory(prefix="dayloop-synthetic-day-") as root:
                    result = run(Ledger(root, exe), browser, args.shots, width)
                    results["days"].append(result)
                    print(json.dumps(result,ensure_ascii=False))
        finally:
            browser.close()
    if args.shots:
        (args.shots / "day-metrics.json").write_text(
            json.dumps(results,ensure_ascii=False,indent=2) + "\n",encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        raise SystemExit(re.sub(r"https?://\S+", "[local]", traceback.format_exc())) from None
