"""Check registration feedback, blocked starts and keyboard safety in local Chromium."""
import argparse
import hashlib
import json
import re
import tempfile
from datetime import date, datetime, time, timedelta
from pathlib import Path

from playwright.sync_api import Error, expect, sync_playwright

from ux_entry_smoke import DESKTOP, PHONE, measure, reader, tasks
from work_smoke import Ledger, click, fill, fits, ready, submit


RESULT = "#registration-result"
START = RESULT + " [data-do=start-registered]"
TITLE = "見積条件を確認する"
WAIT = "仕入先へ納期の照会"


def open_entry(tab, title=TITLE, minutes=20):
    click(tab, "#create")
    fill(tab, title=title, min=minutes)


def verify_intervals(ledger, started=None):
    with reader(ledger) as db:
        intervals = db.execute("SELECT task_id,ended_at FROM work_intervals ORDER BY seq").fetchall()
    assert [tuple(r) for r in intervals] == ([(started, None)] if started else [])


def receipt(tab, title, can_start):
    ready(tab)
    panel = tab.locator(RESULT)
    expect(panel).to_contain_text(title)
    expect(panel).to_contain_text("登録")
    expect(panel).to_be_in_viewport()
    expect(panel).to_be_focused()
    # The same status text appears on both dark and white backgrounds.
    contrast = panel.evaluate(r"""p => {
        const luminance = color => color.match(/\d+/g).slice(0,3).reduce((sum, c, i) => {
            const v = Number(c)/255;
            return sum + [0.2126,0.7152,0.0722][i]*(v<=0.04045 ? v/12.92 : ((v+0.055)/1.055)**2.4);
        }, 0);
        const fore = luminance(getComputedStyle(p.querySelector('.eyebrow')).color);
        const back = luminance(getComputedStyle(p).backgroundColor);
        return (Math.max(fore,back)+0.05)/(Math.min(fore,back)+0.05);
    }""")
    assert contrast >= 4.5, contrast
    expect(panel.get_by_role("button", name="続けて登録")).to_be_visible()
    expect(tab.locator(START)).to_have_count(int(can_start))
    if not can_start:
        expect(panel.get_by_role("button", name=re.compile("開始する"))).to_have_count(0)
    fits(tab, "registration", None)
    return panel


def backlog(tab, ledger):
    open_entry(tab)
    tab.locator("#fields [name=backlog]").check()
    submit(tab)
    panel = receipt(tab, TITLE, False)
    expect(panel).to_contain_text("未計画")
    row, = tasks(ledger)
    assert row["state"] == "backlog" and row["plan_date"] is None
    action = panel.get_by_role("button", name=re.compile("今日に追加|予定に入れる|未計画を見る")).first
    action.click()
    ready(tab)
    if tab.locator("nav [aria-current]").get_attribute("data-id") == "inbox":
        click(tab, f"#body [data-do=schedule][data-id='{row['id']}']")
    after, = tasks(ledger)
    assert after["id"] == row["id"] and after["state"] == "planned"
    verify_intervals(ledger)


def closed(tab, ledger):
    click(tab, "#body [data-do=closure]")
    submit(tab)
    journal = ledger.home / "days" / f"{date.today()}.md"
    saved = journal.read_bytes()
    open_entry(tab)
    expect(tab.locator("#fields [name=backlog]")).to_be_checked()
    expect(tab.locator("#fields [name=backlog]")).to_be_disabled()
    submit(tab)
    panel = receipt(tab, TITLE, False)
    expect(panel).to_contain_text(re.compile("終業|終了|日誌"))
    expect(panel).to_contain_text("未計画")
    panel.get_by_role("button", name=re.compile("未計画|受信箱")).first.click()
    ready(tab)
    expect(tab.locator("nav [aria-current]")).to_have_attribute("data-id", "inbox")
    expect(tab.locator("#body")).to_contain_text(TITLE)
    expect(tab.locator("#body [data-do=schedule]")).to_have_count(0)
    row, = tasks(ledger)
    assert row["state"] == "backlog" and row["plan_date"] is None
    assert saved == journal.read_bytes()
    verify_intervals(ledger)


def check_wait(tab, ledger, title):
    panel = receipt(tab, title, False)
    expect(panel).to_contain_text(re.compile("相手待ち|返答待ち"))
    panel.get_by_role("button", name=re.compile("相手待ち|返答|依頼|約束")).first.click()
    ready(tab)
    if not tab.locator("#editor").is_visible():
        expect(tab.locator("nav [aria-current]")).to_have_attribute("data-id", "wait")
        click(tab, "#body [data-do=promise]")
    expect(tab.locator("#dialog-title")).to_have_text(WAIT)
    expect(tab.locator("#fields")).to_contain_text("調達部")
    verify_intervals(ledger)


def register_wait(tab):
    click(tab, "#create")
    click(tab, "#fields [data-do=new-wait]")
    fill(tab, who="調達部", request=WAIT, evidence="架空の依頼メモ")
    submit(tab)


def waiting(tab, ledger):
    register_wait(tab)
    check_wait(tab, ledger, WAIT)
    assert not tasks(ledger)
    with reader(ledger) as db:
        assert db.execute("SELECT count(*) FROM commitments WHERE status='waiting'").fetchone()[0] == 1


def settled(tab, ledger):
    register_wait(tab)
    receipt(tab, WAIT, False)
    saved, = json.loads(ledger.cli("commitment", "list"))["commitments"]
    args = {"op_id": "resolved-elsewhere", "commitment_id": saved["id"],
            "expected_revision": saved["revision"], "confirmed": True,
            "action": "settle", "evidence": "別画面で架空の決着メモを確認"}
    ledger.cli("commitment", "check", "--json", json.dumps(args, ensure_ascii=False))
    click(tab, "#refresh")
    expect(tab.locator(RESULT)).to_have_count(0)
    expect(tab.locator("#body [data-do=promise]")).to_have_count(0)
    click(tab, "nav [data-id=wait]")
    expect(tab.locator("#body")).to_contain_text(WAIT)
    expect(tab.locator("#body")).to_contain_text("決着")
    expect(tab.locator("#body [data-do=promise]")).to_have_count(0)
    with reader(ledger) as db:
        assert db.execute("SELECT status FROM commitments").fetchone()[0] == "settled"
    assert not tasks(ledger)
    verify_intervals(ledger)


def blocked(tab, ledger):
    """Register a dependency in another local process after save and before refresh."""
    open_entry(tab)
    linked = []

    def link_before_refresh(route):
        req = route.request
        if not linked and req.method == "POST" and req.post_data_json["action"] == "refresh":
            row, = tasks(ledger)
            future = datetime.combine(date.today() + timedelta(days=1), time(10)).astimezone()
            request = {"op_id": "other-window", "source": "manual", "request": WAIT, "counterparty": "調達部",
                       "evidence": "架空の照会", "next_check": future.isoformat(),
                       "blocked_task_ids": [row["id"]], "related_task_ids": [row["id"]]}
            ledger.cli("commitment", "register", "--json", json.dumps(request, ensure_ascii=False))
            linked.append(row["id"])
        route.fallback()

    tab.route("**/api", link_before_refresh)
    submit(tab)
    tab.unroute("**/api", link_before_refresh)
    row, = tasks(ledger)
    assert linked == [row["id"]] and row["state"] == "planned"
    check_wait(tab, ledger, TITLE)


def repeated_enter(tab, ledger):
    open_entry(tab)
    calls = []
    tab.on("request", lambda req: calls.append(req.post_data_json["action"])
           if req.method == "POST" and req.url.endswith("/api") else None)
    tab.locator("#fields [name=title]").focus()
    tab.keyboard.down("Enter")
    expect(tab.locator("#editor")).to_be_hidden()
    receipt(tab, TITLE, True)
    # Keep the physical key down across the focus change and generate native repeats.
    for _ in range(3):
        tab.keyboard.down("Enter")
    tab.keyboard.up("Enter")
    ready(tab)
    row, = tasks(ledger)
    assert calls.count("work_entry") == 1 and "start_task" not in calls
    assert row["state"] == "planned"
    verify_intervals(ledger)
    expect(tab.locator(START)).to_have_attribute("data-id", row["id"])
    expect(tab.locator(START)).to_be_in_viewport(ratio=1)
    tab.locator(START).press("Enter")
    ready(tab)
    assert tasks(ledger)[0]["state"] == "in_progress"
    verify_intervals(ledger, row["id"])


def same_name(tab, ledger):
    open_entry(tab)
    fill(tab, due=str(date.today() + timedelta(days=1)))
    submit(tab)
    first, = tasks(ledger)
    panel = receipt(tab, TITLE, True)
    panel.get_by_role("button", name="続けて登録").click()
    ready(tab)
    if tab.locator("#editor").is_visible():
        for field in ("title", "min", "due", "requested_at"):
            expect(tab.locator(f"#fields [name={field}]")).to_have_value("")
        fill(tab, title=TITLE, min=25)
    else:
        expect(tab.locator("#today-line")).to_be_focused()
        expect(tab.locator("#today-line")).to_have_value("")
        tab.locator("#today-line").fill(TITLE + " 25分")
        click(tab, "[data-do=preview-entry]")
    submit(tab)
    original, second = tasks(ledger)
    assert original == first and second["id"] != first["id"] and second["title"] == first["title"]
    assert second["estimate_min"] == 25 and second["state"] == "planned" and not second["due"]
    receipt(tab, TITLE, True)
    expect(tab.locator(START)).to_have_attribute("data-id", second["id"])
    click(tab, START)
    original, started = tasks(ledger)
    assert original == first and started["state"] == "in_progress" and started["id"] == second["id"]
    verify_intervals(ledger, second["id"])


def stale(tab, ledger):
    ledger.cli("add", TITLE, "--estimate", "10")
    click(tab, "#refresh")
    open_entry(tab)
    submit(tab)
    first, second = tasks(ledger)
    receipt(tab, TITLE, True)
    ledger.cli("done", second["id"])
    click(tab, START)
    a, b = tasks(ledger)
    assert a == first and b["id"] == second["id"] and b["state"] == "done"
    verify_intervals(ledger)
    expect(tab.locator(START)).to_have_count(0)


def off_day(tab, ledger):
    open_entry(tab)
    submit(tab)
    receipt(tab, TITLE, True)
    saved, = tasks(ledger)
    ledger.work("day", date=str(date.today()), start="00:00", end="23:59", busy=[],
                off=True, confirmed=True, expected_revision=1, op_id="off-in-other-window")
    click(tab, START)
    assert tasks(ledger) == [saved]
    verify_intervals(ledger)
    expect(tab.locator(START)).to_have_count(0)
    expect(tab.locator(RESULT)).to_contain_text("休業日")
    click(tab, RESULT + " [data-do=calendar]")
    expect(tab.locator("#dialog-title")).to_contain_text("勤務枠")
    expect(tab.locator("#fields")).to_contain_text("休業日")


def main():
    cases = [backlog, closed, waiting, settled, blocked, repeated_enter, same_name, stale, off_day]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=[case.__name__ for case in cases])
    opts = parser.parse_args()
    exe = opts.exe.resolve(strict=True)
    print("sha256", hashlib.sha256(exe.read_bytes()).hexdigest(), flush=True)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(headless=True)
        try:
            for case in cases:
                if opts.case and case.__name__ not in opts.case:
                    continue
                with tempfile.TemporaryDirectory(prefix="dayloop-ux-start-") as root:
                    ledger = Ledger(root, exe)
                    ledger.work("day", date=str(date.today()), start="00:00", end="23:59", busy=[],
                                off=False, confirmed=True, expected_revision=0, op_id="shift")
                    width, height = DESKTOP if case in (same_name, stale) else PHONE
                    with ledger.screen(browser, width=width) as tab:
                        measure(tab, (width, height))
                        case(tab, ledger)
                    print(case.__name__, "passed", flush=True)
        finally:
            browser.close()


if __name__ == "__main__":
    try:
        main()
    except (Error, AssertionError) as exc:
        safe = re.sub(r"https?://\S+", "[local]", str(exc) or type(exc).__name__)
        raise RuntimeError(safe).with_traceback(exc.__traceback__) from None
