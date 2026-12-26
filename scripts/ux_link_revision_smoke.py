"""Keep manual corrections and refuse stale delivery links across entry and impact."""
import argparse
import re
import tempfile
import traceback
from datetime import date, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ux_close_smoke import shift
from ux_draft_smoke import CANCEL, RESUME, field, interrupt_first_write, proposal
from ux_entry_smoke import PHONE, measure, reader, tasks
from ux_impact_smoke import comparison
from work_smoke import Ledger, click, fill, submit


TODAY = date.today()
TITLE = "契約書を精読する"
PROJECT = "新案件乙"
MANUAL = dict(title=TITLE, min=20, due=str(TODAY + timedelta(days=1)),
              requested_at=f"{TODAY}T15:20")
COMPARE = "#fields [data-do=compare]"


def verify_manual(tab):
    for name, value in MANUAL.items():
        expect(field(tab, name)).to_have_value(str(value))


def check_db(ledger, delivery, count):
    portfolio = ledger.work("portfolio")
    rows = tasks(ledger)
    assert len(rows) == len(portfolio["tasks"]) == count
    stored, = portfolio["deliveries"]
    assert stored["id"] == delivery["id"] and stored["project_name"] == PROJECT
    assert stored["revision"] == delivery["revision"] + 1 + count
    assert stored["task_ids"] == [t["id"] for t in rows]
    with reader(ledger) as db:
        assert db.execute("SELECT count(*) FROM work_records WHERE kind='booking'").fetchone()[0] == count
    if count:
        task, = rows
        assert task["title"] == TITLE and task["state"] == "planned"
        assert task["due"] == MANUAL["due"] and task["estimate_min"] == MANUAL["min"]
        assert portfolio["requested_at"][task["id"]] == MANUAL["requested_at"]


def reassign(ledger, browser, delivery):
    # Same ID, recipient, artifact and deadline. A project-only change can easily
    # go unnoticed if the first tab accepts whatever revision happens to be live.
    with ledger.screen(browser) as other:
        measure(other)
        click(other, f'#body [data-do=delivery][data-id="{delivery["id"]}"]')
        field(other, "project_id").select_option("new")
        fill(other, project_name=PROJECT, reason="架空の担当案件変更")
        submit(other)
    check_db(ledger, delivery, 0)


def choose(tab):
    comparison(tab, lambda: click(tab, COMPARE))
    click(tab, "#impact-result [data-choice=full]")
    if field(tab, "risk").is_visible():
        field(tab, "risk").check()
    expect(tab.locator("#submit")).to_be_enabled()


def conflict(ledger, browser, case):
    shift(ledger)
    delivery = proposal(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        click(tab, "#create")
        fill(tab, **MANUAL)
        link = field(tab, "delivery_id")
        link.select_option(delivery["id"])
        if case == "held":
            click(tab, CANCEL)
        if case == "selected":
            choose(tab)
        reassign(ledger, browser, delivery)
        if case == "held":
            click(tab, "#refresh")
            click(tab, RESUME)
            verify_manual(tab)
        if case == "selected":
            click(tab, "#submit")
            expect(tab.locator("#warning, #impact-advice").filter(
                has_text=re.compile("変更|変わり|再試算"))).not_to_have_count(0)
            expect(tab.locator("#submit")).to_be_disabled()
            check_db(ledger, delivery, 0)
            click(tab, "#back-entry")
        else:
            click(tab, COMPARE)
        expect(link).to_be_visible()
        expect(link).not_to_have_value(delivery["id"])
        expect(link).to_contain_text(PROJECT)
        expect(tab.locator("#editor")).to_contain_text(re.compile("選び直|選択し直|再選択"))
        verify_manual(tab)
        # A cleared selector must not silently mean "register without a link".
        if tab.locator("#submit").is_enabled():
            click(tab, "#submit")
        expect(link).to_be_visible()
        check_db(ledger, delivery, 0)
        link.select_option(delivery["id"])
        expect(link.locator("option:checked")).to_contain_text(PROJECT)
        choose(tab)
        expect(tab.locator("#impact-inputs")).to_contain_text(PROJECT)
        check_db(ledger, delivery, 0)
        submit(tab)
        check_db(ledger, delivery, 1)


def unchanged(ledger, browser):
    shift(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        original = "今日15時40分までに契約書をレビューする 30分"
        tab.locator("#today-line").fill(original)
        click(tab, "[data-do=preview-entry]")
        fill(tab, **MANUAL)
        click(tab, "#fields [data-do=quick]")
        expect(field(tab, "text")).to_have_value(original)
        click(tab, "#submit")
        verify_manual(tab)
        result = comparison(tab, lambda: click(tab, COMPARE))
        expect(field(tab, "requested_by")).to_have_value("15:20")
        expect(field(tab, "full_min")).to_have_value("20")
        assert result["max_safe_min"] == 20 and result["recommended"] == "full"
        assert not tasks(ledger)
        click(tab, "#back-entry")
        verify_manual(tab)
        submit(tab)
        task, = tasks(ledger)
        assert task["title"] == TITLE and task["estimate_min"] == 20
        assert task["due"] == MANUAL["due"]
        assert ledger.work("portfolio")["requested_at"][task["id"]] == MANUAL["requested_at"]


def saved_ids(ledger, waiting):
    with reader(ledger) as db:
        ids = [[row[0] for row in db.execute(query)] for query in (
            "SELECT id FROM tasks", "SELECT id FROM commitments",
            "SELECT op_id FROM work_operations WHERE json_extract(payload,'$[0]')='work_entry'",
            "SELECT op_id FROM commitment_operations",
        )]
    expected = [0, 1, 0, 1] if waiting else [1, 0, 1, 0]
    counts = [len(group) for group in ids]
    assert counts == expected, (counts, expected)
    return ids


def lost_response(ledger, browser, waiting):
    """The two forms share one logical entry, even after a real write lost its response."""
    shift(ledger)
    wait = dict(who="担当者甲", request="調達条件を照会",
                next=f"{TODAY + timedelta(days=2)}T10:00", evidence="架空の会議")
    switch = "#fields [data-do=new-wait]"

    def verify_wait(tab):
        for name, value in wait.items():
            expect(field(tab, name)).to_have_value(value)

    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        click(tab, "#create")
        fill(tab, **MANUAL)
        click(tab, switch)
        fill(tab, **wait)
        if not waiting:
            click(tab, CANCEL)
            verify_manual(tab)
        action = "commitment_register" if waiting else "work_entry"
        with interrupt_first_write(tab, action, lost=True):
            original = saved_ids(ledger, waiting)
            click(tab, CANCEL if waiting else switch)
            if waiting:
                verify_manual(tab)
            else:
                verify_wait(tab)
            click(tab, "#submit")
            assert saved_ids(ledger, waiting) == original
            expect(tab.locator("#editor")).to_be_visible()
            expect(tab.locator("#warning")).not_to_be_empty()
            click(tab, switch if waiting else CANCEL)
            if waiting:
                verify_wait(tab)
            else:
                verify_manual(tab)
            # interrupt_first_write retries once and verifies the exact original arguments.
        assert saved_ids(ledger, waiting) == original
        expect(tab.locator("#registration-result")).to_contain_text(wait["request"] if waiting else TITLE)
        expect(tab.locator(RESUME)).to_have_count(0)


def main():
    cases = ("manual", "held", "selected", "unchanged", "wait-lost", "task-lost")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=cases)
    opts = parser.parse_args()
    exe = opts.exe.resolve(strict=True)
    failed = []
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        try:
            for case in opts.case or cases:
                try:
                    with tempfile.TemporaryDirectory(prefix="dayloop-link-test-") as root:
                        ledger = Ledger(root, exe)
                        if case == "unchanged":
                            unchanged(ledger, browser)
                        elif case in ("wait-lost", "task-lost"):
                            lost_response(ledger, browser, case == "wait-lost")
                        else:
                            conflict(ledger, browser, case)
                    print(case, "passed", flush=True)
                except Exception:
                    failed.append(case)
                    print(case, re.sub(r"https?://\S+", "[local]", traceback.format_exc()), flush=True)
        finally:
            browser.close()
    if failed:
        raise SystemExit("Failed cases: " + ", ".join(failed))


if __name__ == "__main__":
    main()
