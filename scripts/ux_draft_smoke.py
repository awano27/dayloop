"""Dayloop UX 5. Keep nested forms and retry a single write after a lost response."""
import argparse
import hashlib
import re
import tempfile
import traceback
from contextlib import contextmanager
from datetime import date, datetime, time, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ux_entry_smoke import measure, reader, tasks, values
from work_smoke import Ledger, click, fill, page, ready, submit


TODAY = date.today()
DUE = TODAY + timedelta(days=2)
TITLE = "A社の見積条件を確認"
REQUESTED = f"{TODAY}T15:45"
CANCEL = "#editor footer [data-do=cancel]"
RESUME = "#held-entries [data-do=resume-entry]"


def field(tab, name):
    return tab.locator(f"#fields [name={name}]")


def proposal(ledger):
    return ledger.work("delivery", recipient="A社", artifact="提案書", source="manual",
                       deadline=datetime.combine(DUE, time(17)).astimezone().isoformat(),
                       evidence="架空の打ち合わせ", task_ids=[], commitment_ids=[],
                       expected_revision=0, op_id="sample", confirmed=True)["delivery"]


def check_db(ledger, n=0, delivery=None):
    rows = tasks(ledger)
    assert len(rows) == n
    with reader(ledger) as db:
        assert db.execute("SELECT count(*) FROM commitments").fetchone()[0] == 0
        assert db.execute("SELECT count(*) FROM work_records WHERE kind='booking'").fetchone()[0] == 0
        count = db.execute(
            """SELECT count(*) FROM work_operations
               WHERE json_extract(payload,'$[0]') IN ('work_link','work_entry','work_accept')"""
        ).fetchone()[0]
        assert count == n
    portfolio = ledger.work("portfolio")
    if delivery:
        stored, = portfolio["deliveries"]
        assert stored["id"] == delivery["id"] and stored["task_ids"] == [r["id"] for r in rows]
        assert stored["revision"] == delivery["revision"] + n
    if rows:
        row, = rows
        assert row["title"] == TITLE and row["due"] == str(DUE) and row["estimate_min"] == 25
        assert row["state"] == "backlog" and row["plan_date"] is None
        assert portfolio["requested_at"][row["id"]] == REQUESTED


def select_title(tab):
    box = field(tab, "title")
    box.press("Home")
    for _ in range(2):
        box.press("ArrowRight")
    for _ in range(4):
        box.press("Shift+ArrowRight")
    assert selection(tab) == [True, 2, 6]


def selection(tab):
    return field(tab, "title").evaluate("e=>[e===document.activeElement,e.selectionStart,e.selectionEnd]")


def manual(tab, delivery):
    click(tab, "#create")
    fill(tab, title=TITLE, min=25, due=DUE, requested_at=REQUESTED)
    if delivery:
        field(tab, "delivery_id").select_option(delivery["id"])
    field(tab, "backlog").check()
    select_title(tab)


def verify(tab, delivery, *, focus=True, title=TITLE, minutes=25, requested=REQUESTED):
    assert values(tab) == {"title": title, "min": str(minutes), "due": str(DUE)}
    if delivery:
        expect(field(tab, "delivery_id")).to_have_value(delivery["id"])
    expect(field(tab, "requested_at")).to_have_value(requested)
    expect(field(tab, "backlog")).to_be_checked()
    if focus:
        assert selection(tab) == [True, 2, 6], selection(tab)


def switching(ledger, browser):
    d = proposal(ledger)
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, d)
        click(tab, "#fields [data-do=quick]")
        fill(tab, text="見積書を確認 0分")
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("見積")
        expect(field(tab, "text")).to_have_value("見積書を確認 0分")
        click(tab, CANCEL)
        verify(tab, d)
        click(tab, "#fields [data-do=quick]")
        expect(field(tab, "text")).to_have_value("見積書を確認 0分")
        fill(tab, text="見積条件を再確認")
        click(tab, "#submit")
        verify(tab, d, title="見積条件を再確認", focus=False)
        fill(tab, title="修正した見積条件")
        click(tab, CANCEL)
        expect(field(tab, "text")).to_have_value("見積条件を再確認")
        click(tab, "#submit")
        verify(tab, d, title="修正した見積条件", focus=False)
        click(tab, CANCEL)
        click(tab, CANCEL)
        verify(tab, d)

        click(tab, "#fields [data-do=new-wait]")
        waiting = dict(who="担当者A", request="納期を連絡", next=f"{DUE}T09:20", evidence="架空の会議")
        fill(tab, **waiting)
        click(tab, "#add-requirement")
        fill(tab, requirement_name="金額")
        tab.keyboard.press("Escape")
        ready(tab)
        verify(tab, d)
        click(tab, "#fields [data-do=new-wait]")
        for name, value in dict(waiting, requirement_name="金額").items():
            expect(field(tab, name)).to_have_value(value)
        click(tab, CANCEL)
        verify(tab, d)
        check_db(ledger, delivery=d)
        submit(tab)
        check_db(ledger, 1, d)
        expect(tab.locator(RESUME)).to_have_count(0)


def separate(ledger, browser):
    d = proposal(ledger)
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, d)
        click(tab, CANCEL)
        page(tab, "inbox")
        page(tab, "today")
        expect(tab.locator(RESUME)).to_contain_text(TITLE)
        click(tab, "#create")
        assert all(value == "" for value in values(tab).values())
        expect(field(tab, "delivery_id")).to_have_value("")
        expect(field(tab, "requested_at")).to_have_value("")
        expect(field(tab, "backlog")).not_to_be_checked()
        fill(tab, title="別の仕事")
        click(tab, "#fields [data-do=discard-entry]")
        expect(tab.locator("#editor")).to_be_hidden()
        expect(tab.locator(RESUME)).to_have_count(1)
        click(tab, RESUME)
        verify(tab, d)
        click(tab, CANCEL)
        click(tab, "#held-entries [data-do=discard-entry]")
        expect(tab.locator(RESUME)).to_have_count(0)
        check_db(ledger, delivery=d)


def inherited(ledger, browser):
    """An untouched inherited link must not undo a later correction in the parent."""
    d = proposal(ledger)
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, d)
        click(tab, "#fields [data-do=quick]")
        fill(tab, text="確認方法を整理")
        click(tab, "#submit")
        verify(tab, d, title="確認方法を整理", focus=False)
        fill(tab, title="訂正した仕事名")
        click(tab, CANCEL)
        click(tab, CANCEL)
        field(tab, "delivery_id").select_option("")
        field(tab, "backlog").uncheck()
        fill(tab, min=23, due=TODAY, requested_at=f"{TODAY}T15:55")
        click(tab, "#fields [data-do=quick]")
        click(tab, "#submit")
        assert values(tab) == {"title": "訂正した仕事名", "min": "23", "due": str(TODAY)}, values(tab)
        expect(field(tab, "requested_at")).to_have_value(f"{TODAY}T15:55")
        expect(field(tab, "delivery_id")).to_have_value("")
        expect(field(tab, "backlog")).not_to_be_checked()
        fill(tab, min=21)
        click(tab, CANCEL)
        click(tab, CANCEL)
        fill(tab, min=16)
        click(tab, "#fields [data-do=quick]")
        click(tab, "#submit")
        expect(field(tab, "min")).to_have_value("21")
        check_db(ledger, delivery=d)
        click(tab, "#fields [data-do=discard-entry]")


def escape(ledger, browser):
    d = proposal(ledger)
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, d)
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        click(tab, RESUME)
        verify(tab, d)
        check_db(ledger, delivery=d)
        click(tab, "#fields [data-do=discard-entry]")


@contextmanager
def interrupt_first_write(tab, action, lost):
    local_api = tab.url + "api"
    attempts = []

    def interrupt(route):
        request = route.request
        if request.method != "POST" or request.post_data_json["action"] != action:
            return route.fallback()
        attempts.append(request.post_data_json["args"])
        if len(attempts) > 1:
            return route.fallback()
        if not lost:
            return route.fulfill(status=503, json={"error": "テスト用の保存失敗"})
        # Real loopback write, then suppress only the response to the browser.
        response = route.fetch(max_redirects=0)
        key = "commitment" if action == "commitment_register" else "task"
        assert response.ok and key in response.json()
        route.abort("failed")

    tab.route(local_api, interrupt)
    try:
        click(tab, "#submit")
        expect(tab.locator("#warning")).not_to_be_empty()
        yield
        submit(tab)
        assert len(attempts) == 2 and attempts[0] == attempts[1]
    finally:
        tab.unroute(local_api, interrupt)


def retry(ledger, browser, linked=False, lost=False):
    d = proposal(ledger) if linked else None
    action = "work_link" if linked else "work_entry"
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, d)
        check_db(ledger, delivery=d)
        with interrupt_first_write(tab, action, lost):
            verify(tab, d, focus=False)
            check_db(ledger, int(lost), d)
            click(tab, CANCEL)
            click(tab, RESUME)
            verify(tab, d)
        check_db(ledger, 1, d)
        expect(tab.locator(RESUME)).to_have_count(0)


def stale(ledger, browser):
    d = proposal(ledger)
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, d)
        click(tab, CANCEL)
        changed = ledger.work("delivery", id=d["id"], expected_revision=d["revision"],
                              recipient="別の提出先", artifact=d["artifact"], source="manual",
                              deadline=d["deadline"], evidence="架空の訂正", reason="提出先を訂正",
                              task_ids=[], commitment_ids=[], op_id="changed", confirmed=True)["delivery"]
        click(tab, "#refresh")
        click(tab, RESUME)
        verify(tab, d)
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("変更")
        check_db(ledger, delivery=changed)
        verify(tab, d, focus=False)
        field(tab, "delivery_id").select_option("")
        submit(tab)
        check_db(ledger, 1)
        assert ledger.work("portfolio")["deliveries"][0]["task_ids"] == []


def wait_lost(ledger, browser):
    with ledger.screen(browser) as tab:
        measure(tab)
        manual(tab, None)
        click(tab, "#fields [data-do=new-wait]")
        fill(tab, who="担当者A", request="調達条件", next=f"{DUE}T10:00", evidence="架空の依頼")
        with interrupt_first_write(tab, "commitment_register", lost=True):
            click(tab, CANCEL)
            verify(tab, None)
            click(tab, "#fields [data-do=new-wait]")
            expect(field(tab, "request")).to_have_value("調達条件")
        with reader(ledger) as db:
            assert db.execute("SELECT count(*) FROM commitments").fetchone()[0] == 1
            assert db.execute("SELECT count(*) FROM commitment_operations").fetchone()[0] == 1
        assert not tasks(ledger)
        expect(tab.locator(RESUME)).to_have_count(0)


def impact(ledger, browser):
    d = proposal(ledger)
    with ledger.screen(browser) as tab:
        def open_conditions():
            click(tab, "#fields [data-do=compare]")
            expect(tab.locator("#impact-result [data-choice]")).to_have_count(4)
            if not field(tab, "requested_by").is_visible():
                click(tab, "details:has(#impact-inputs)>summary, #impact-inputs>summary")

        measure(tab)
        manual(tab, d)
        open_conditions()
        expect(field(tab, "requested_by")).to_have_value("15:45")
        fill(tab, title="試算中の別の名前", full_min=20, brief_min=12, requested_by="15:35")
        expect(tab.locator("#impact-result [data-choice]")).to_have_count(4)
        click(tab, CANCEL)
        verify(tab, d)
        open_conditions()
        # A cancelled scenario stays local to the comparison, until the user
        # revises the corresponding fields in the parent.
        expect(field(tab, "requested_by")).to_have_value("15:35")
        expect(field(tab, "full_min")).to_have_value("20")
        expect(field(tab, "brief_min")).to_have_value("12")
        click(tab, CANCEL)
        fill(tab, min=24, requested_at=f"{TODAY}T15:46")
        open_conditions()
        expect(field(tab, "requested_by")).to_have_value("15:46")
        expect(field(tab, "full_min")).to_have_value("24")
        expect(field(tab, "brief_min")).to_have_value("12")
        fill(tab, title="明示的な変更", full_min=22, requested_by="15:50")
        expect(tab.locator("#impact-result [data-choice]")).to_have_count(4)
        click(tab, "#check-calendar")
        click(tab, CANCEL)
        expect(field(tab, "requested_by")).to_have_value("15:50")
        click(tab, "#back-entry")
        verify(tab, d, focus=False, title="明示的な変更", minutes=22, requested=f"{TODAY}T15:50")
        check_db(ledger, delivery=d)
        click(tab, "#fields [data-do=discard-entry]")


CASES = {
    "switch": switching, "separate": separate, "escape": escape, "failure": retry,
    "lost": lambda ledger, browser: retry(ledger, browser, lost=True),
    "linked-lost": lambda ledger, browser: retry(ledger, browser, linked=True, lost=True),
    "impact": impact, "inherited": inherited, "stale": stale, "wait-lost": wait_lost,
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=CASES)
    opts = parser.parse_args()
    exe = opts.exe.resolve(strict=True)
    print("sha256", hashlib.sha256(exe.read_bytes()).hexdigest())
    failed = []
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        try:
            for name in opts.case or CASES:
                try:
                    with tempfile.TemporaryDirectory(prefix="dayloop-draft-") as root:
                        CASES[name](Ledger(root, exe), browser)
                    print(name, "passed", flush=True)
                except Exception:
                    failed.append(name)
                    print(name, re.sub(r"https?://\S+", "[local]", traceback.format_exc()), flush=True)
        finally:
            browser.close()
    if failed:
        raise SystemExit("Failed drafts: " + ", ".join(failed))


if __name__ == "__main__":
    main()
