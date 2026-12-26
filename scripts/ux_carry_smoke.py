"""Check return-from-break safeguards in Chromium, one local ledger per case."""

import argparse
import hashlib
import re
import tempfile
import traceback
from datetime import date, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ux_entry_smoke import PHONE, measure, reader, tasks
from work_smoke import Ledger, click, fill, fits, ready, submit


TODAY = date.today()
OLD = TODAY - timedelta(days=5)
TOMORROW = TODAY + timedelta(days=1)
NEXT = TODAY + timedelta(days=2)
DEADLINE = TODAY + timedelta(days=3)
TITLE = "見積条件を確認する"
REASON = "休暇後に再開"


def shift(ledger, day, *, off=False, start="00:00", end="23:59", revision=0, busy=None):
    ledger.work("day", date=str(day), start=start, end=end, off=off, busy=busy or [],
                expected_revision=revision, op_id=f"shift-{day}-{revision}", confirmed=True)


def prepare(ledger, *, off=False, due=DEADLINE, carries=0):
    ledger.cli("add", TITLE, "--date", str(OLD - timedelta(days=carries)),
               "--estimate", "25", "--due", str(due))
    for index in reversed(range(carries)):
        dest = OLD - timedelta(days=index)
        shift(ledger, dest)
        ledger.cli("carry", tasks(ledger)[-1]["id"], "--reason", "資料待ち", "--to", str(dest))
    current = tasks(ledger)[-1]
    assert current["plan_date"] == str(OLD) and current["carried_count"] == carries
    shift(ledger, TODAY, off=off)
    shift(ledger, TOMORROW, off=True)
    shift(ledger, NEXT, start="09:00", end="11:00")
    return current


def previous(tab):
    if not tab.locator("#previous-days").evaluate("d => d.open"):
        click(tab, "#previous-days summary")
    click(tab, f"#previous-days [data-do=closure][data-id='{OLD}']")
    expect(tab.locator("#dialog-title")).to_have_text(TITLE)


def target(tab, value):
    return tab.locator(f"#carry-preview [name=target][value={value}]")


def shows_date(tab, day):
    expect(tab.locator("#carry-preview")).to_contain_text(
        re.compile(f"{day}|{day.month}月{day.day}日"))


def open_carry(tab):
    previous(tab)
    tab.locator("#task-action").select_option("carry_over")
    expect(target(tab, "next")).to_be_visible()
    shows_date(tab, TODAY)
    shows_date(tab, NEXT)
    expect(target(tab, "next" if target(tab, "today").is_disabled() else "today")).to_be_checked()
    fits(tab, "carry options", None)


def check_saved(ledger, tab, day, due=DEADLINE):
    before = tasks(ledger)
    expect(tab.locator("#submit")).to_be_enabled()
    click(tab, "#submit")
    expect(tab.locator("#dialog-title")).to_have_text("この日の記録を確定")
    rows = tasks(ledger)
    assert len(rows) == len(before) + 1 and rows[:-2] == before[:-1]
    source, child = rows[-2:]
    assert source == dict(before[-1], state="carried", state_reason=REASON)
    assert child == dict(source, id=child["id"], state="planned", state_reason=None,
                         carried_from=source["id"], carried_count=1,
                         plan_date=str(day), due=str(due))


def reject(ledger, tab, before):
    ready(tab)
    if tab.locator("#submit").is_enabled():
        click(tab, "#submit")
    expect(tab.locator("#task-action")).to_have_value("carry_over")
    assert tasks(ledger) == before


def unavailable(ledger, browser, *, closed=False):
    prepare(ledger, off=not closed)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        if closed:
            click(tab, f"#body [data-do=closure][data-id='{TODAY}']")
            expect(tab.locator("#dialog-title")).to_have_text("今日の記録を確定")
            submit(tab)
            journal = ledger.home / "days" / f"{TODAY}.md"
            contents = journal.read_bytes()
        before = tasks(ledger)
        open_carry(tab)
        expect(target(tab, "today")).to_be_disabled()
        expect(tab.locator("#carry-preview")).to_contain_text(
            re.compile("確定|終了" if closed else "休業|休み"))
        target(tab, "next").check()
        fill(tab, reason=REASON)
        assert tasks(ledger) == before
        check_saved(ledger, tab, NEXT)
        if closed:
            assert journal.read_bytes() == contents
            with reader(ledger) as db:
                assert db.execute("SELECT closed_at FROM days WHERE date=?",
                                  (str(TODAY),)).fetchone()[0]


def risks(ledger, browser):
    prepare(ledger, due=TODAY)
    shift(ledger, NEXT, start="09:00", end="11:00", revision=1,
          busy=[{"start": "09:10", "end": "11:00", "subject": "部内会議"}])
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        before = tasks(ledger)
        open_carry(tab)
        target(tab, "next").check()
        preview = tab.locator("#carry-preview")
        expect(preview).to_contain_text("10分")
        expect(preview).to_contain_text("15分不足")
        expect(preview).to_contain_text(f"仕事の期限 {TODAY} を超過")
        fits(tab, "carry risks", None)
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        assert tasks(ledger) == before


def reason(ledger, browser):
    prepare(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        before = tasks(ledger)
        open_carry(tab)
        target(tab, "today").check()
        reject(ledger, tab, before)
        fill(tab, reason="   ")
        reject(ledger, tab, before)
        fill(tab, reason=REASON)
        check_saved(ledger, tab, TODAY)


def limit(ledger, browser):
    prepare(ledger, carries=3)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        before = tasks(ledger)
        open_carry(tab)
        target(tab, "today").check()
        fill(tab, reason=REASON)
        expect(tab.locator("#fields [name=due]")).to_be_visible()
        reject(ledger, tab, before)
        fill(tab, due=DEADLINE)
        expect(tab.locator("#carry-preview")).to_contain_text("当初と異なる")
        reject(ledger, tab, before)
        fill(tab, due=NEXT)
        expect(tab.locator("#fields [name=reason]")).to_have_value(REASON)
        check_saved(ledger, tab, TODAY, due=NEXT)


def invalid_dates(ledger, browser):
    prepare(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        before = tasks(ledger)
        open_carry(tab)
        target(tab, "manual").check()
        fill(tab, reason=REASON)
        for invalid in ("", TODAY - timedelta(days=1), TOMORROW):
            fill(tab, to=invalid)
            if invalid:
                expect(tab.locator("#carry-manual")).to_contain_text(
                    "休業日" if invalid == TOMORROW else "今日以降")
            else:
                expect(tab.locator("#carry-state")).to_contain_text("日付を入力")
            expect(tab.locator("#submit")).to_be_disabled()
            reject(ledger, tab, before)
        target(tab, "today").check()
        expect(tab.locator("#fields [name=reason]")).to_have_value(REASON)
        check_saved(ledger, tab, TODAY)


def stale(ledger, browser, *, wait=False):
    current = prepare(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        before = tasks(ledger)
        open_carry(tab)
        selected = "today" if wait else "next"
        target(tab, selected).check()
        fill(tab, reason=REASON)
        expect(tab.locator("#submit")).to_be_enabled()
        if wait:
            ledger.cli("wait", "金額の回答", "--who", "先方", "--check", "明日10時",
                       "--task", current["id"])
        else:
            shift(ledger, NEXT, start="09:00", end="09:10", revision=1)
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text(re.compile("変わ|変更|待ち|再確認|更新"))
        expect(tab.locator("#fields [name=reason]")).to_have_value(REASON)
        assert tasks(ledger) == before
        expect(target(tab, selected)).to_be_checked()
        if wait:
            expect(tab.locator("#carry-options")).to_contain_text("相手待ちを引き継ぎ")
        else:
            expect(tab.locator("#carry-options")).to_contain_text("15分不足")
        check_saved(ledger, tab, TODAY if wait else NEXT)
        if wait:
            submit(tab)
            click(tab, f"#body [data-do=edit-task][data-id='{tasks(ledger)[-1]['id']}']")
            expect(tab.locator("#task-action option[value=carry_over]")).to_contain_text("相手待ち")


def fragmented(ledger, browser):
    prepare(ledger)
    shift(ledger, NEXT, start="09:00", end="10:00", revision=1,
          busy=[{"start": "09:10", "end": "09:45", "subject": "打合せ"}])
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        open_carry(tab)
        target(tab, "next").check()
        choice = tab.locator("#carry-options label:has([name=target][value=next])")
        expect(choice).to_contain_text("空き 25分")
        expect(choice).to_contain_text("作業枠に収まりません")
        expect(choice).not_to_contain_text("分不足")


def lost(ledger, browser):
    old = prepare(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        open_carry(tab)
        fill(tab, reason=REASON)
        attempts = []

        def interrupt(route):
            request = route.request
            if request.method != "POST" or request.post_data_json["action"] != "work_carry":
                return route.fallback()
            attempts.append(request.post_data_json["args"])
            if len(attempts) > 1:
                return route.fallback()
            response = route.fetch(max_redirects=0)
            assert response.ok and "task" in response.json()
            route.abort("failed")

        local_api = tab.url + "api"
        tab.route(local_api, interrupt)
        try:
            click(tab, "#submit")
            expect(tab.locator("#warning")).not_to_be_empty()
            expect(tab.locator("#fields [name=reason]")).to_have_value(REASON)
            saved = tasks(ledger)
            assert len(saved) == 2 and saved[1]["carried_from"] == old["id"]
            assert saved[1]["carried_count"] == 1 and saved[1]["plan_date"] == str(TODAY)
            click(tab, "#submit")
            expect(tab.locator("#dialog-title")).to_have_text("この日の記録を確定")
            assert len(attempts) == 2 and attempts[0] == attempts[1]
            assert tasks(ledger) == saved
        finally:
            tab.unroute(local_api, interrupt)


def already_done(ledger, browser):
    old = prepare(ledger)
    with ledger.screen(browser) as tab:
        measure(tab, PHONE)
        open_carry(tab)
        fill(tab, reason=REASON)
        tab.locator("#task-action").select_option("finish_task")
        expect(tab.locator("#carry-preview")).to_be_hidden()
        click(tab, "#submit")
        expect(tab.locator("#dialog-title")).to_have_text("この日の記録を確定")
        submit(tab)
        assert tasks(ledger) == [dict(old, state="done")]
        with reader(ledger) as db:
            assert db.execute("SELECT closed_at FROM days WHERE date=?", (str(OLD),)).fetchone()[0]


CASES = {
    "off": unavailable,
    "closed": lambda ledger, browser: unavailable(ledger, browser, closed=True),
    "risks": risks, "reason": reason, "limit": limit, "invalid": invalid_dates,
    "stale": stale,
    "waiting": lambda ledger, browser: stale(ledger, browser, wait=True),
    "done": already_done, "fragmented": fragmented, "lost": lost,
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
                    with tempfile.TemporaryDirectory(prefix="dayloop-carry-") as root:
                        CASES[name](Ledger(root, exe), browser)
                    print(name, "passed", flush=True)
                except Exception:
                    failed.append(name)
                    print(name, re.sub(r"https?://\S+", "[local]", traceback.format_exc()), flush=True)
        finally:
            browser.close()
    if failed:
        raise SystemExit("Failed carry checks: " + ", ".join(failed))


if __name__ == "__main__":
    main()
