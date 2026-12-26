"""Edited report regression cases against a local dashboard and throwaway ledgers."""
import argparse
import hashlib
import json
import re
import tempfile
from contextlib import contextmanager
from datetime import date, datetime, time, timedelta
from pathlib import Path
from uuid import uuid4

from playwright.sync_api import Error, expect, sync_playwright

from ux_entry_smoke import reader
from work_smoke import Ledger, click, fits, page, ready, submit


TEXT = "#report-draft"
CHANGES = "#report-changes"
APPLY = "[data-do=report-apply]"
KEEP = "[data-do=report-keep]"
NOTE = "営業部にも共有予定です。<架空の補足>　"
PERSONAL = "私の追記（先方の文言を確認中）"
PRIVATE = "架空の台帳専用の根拠"
TASK = "提案書の最終チェック"
OTHER = "見積条件の確認"


def task(ledger, title=TASK, day=None):
    return ledger.work("entry", title=title, estimate_min=15, date=str(day or date.today()),
                       confirmed=True, op_id=str(uuid4()))["task"]


def project(ledger, item, recipient):
    deadline = datetime.combine(date.today(), time(17)).astimezone().isoformat()
    return ledger.work("delivery", recipient=recipient, artifact="提案書", project_name="契約更新",
                       source="manual", deadline=deadline, evidence=PRIVATE, task_ids=[item["id"]],
                       commitment_ids=[], expected_revision=0, op_id="project-" + recipient,
                       confirmed=True)["delivery"]


def finish(ledger, item):
    ledger.cli("done", item["id"], "--evidence", PRIVATE)


@contextmanager
def report(ledger, browser, width=390, **query):
    """Record only whether an edit escaped. Never copy text onto the host."""
    with ledger.screen(browser, width=width) as tab:
        tab.set_viewport_size({"width": width, "height": 844 if width == 390 else 720})
        tab.clock.set_fixed_time(datetime.combine(date.today(), time(15)).astimezone())
        tab.evaluate("""() => {
            window.testCopies = [];
            Object.defineProperty(navigator, 'clipboard', {value:{
                writeText: async value => {
                    if (!window.allowCopy) throw Error('test clipboard disabled');
                    window.testCopies.push(value);
                }
            }});
        }""")
        leaks = []

        def inspect(request):
            if request.method == "POST" and request.url.endswith("/api"):
                args = json.dumps(request.post_data_json, ensure_ascii=False)
                if any(s in args for s in (NOTE, PERSONAL)):
                    leaks.append("draft edit in request")

        tab.on("request", inspect)
        page(tab, "report")
        if query:
            tab.locator("#report-kind").select_option(query["kind"])
            if "date" in query:
                tab.locator("#report-date").fill(query["date"])
            if "project_id" in query:
                tab.locator("#report-project").select_option(query["project_id"])
            click(tab, "[data-do=report-build]")
        draft = tab.locator(TEXT)
        expect(draft).to_be_visible()
        expected = ledger.work("report", **(query or {"kind": "standup"}))
        assert not expected["sent"] and PRIVATE not in expected["draft"]
        expect(draft).to_have_value(expected["draft"])
        yield tab, draft
        fits(tab, "report", None)
        assert not leaks
        assert not tab.evaluate("""tokens => tokens.some(s =>
          [localStorage,sessionStorage].some(store => JSON.stringify(store).includes(s)))""", [NOTE, PERSONAL])
        with reader(ledger) as db:
            assert not any(NOTE in row or PERSONAL in row for row in db.iterdump())


def update(tab, draft):
    prior = draft.input_value()
    page(tab, "today")
    page(tab, "report")
    expect(draft).to_have_value(prior)
    fits(tab, "report changes", None)
    return tab.locator(CHANGES)


def section(text, label):
    header = "【" + label + "】"
    assert text.count(header) == 1
    return text.split(header, 1)[1].split("\n【", 1)[0]


def proposal(tab, title, decision=APPLY):
    # Each button must be tied to the correct change even when two arrive together.
    buttons = tab.locator(CHANGES + " " + decision)
    index = buttons.evaluate_all("""(buttons,title) => buttons.findIndex(button => {
        for (let row=button.parentElement; row; row=row.parentElement) {
            if (buttons.filter(b=>row.contains(b)).length !== 1) break;
            if (row.innerText.includes(title)) return true;
            if (row.id==='report-changes') break;
        }
        return false;
    })""", title)
    assert index >= 0, (title, tab.locator(CHANGES).inner_text())
    buttons.nth(index).click()
    ready(tab)


def resolved(tab):
    for button in (APPLY, KEEP):
        expect(tab.locator(CHANGES + " " + button + ":visible:enabled")).to_have_count(0)
    expect(tab.locator("[data-do=report-copy]")).to_have_text("本文をコピー")


def check_layout(tab):
    change = tab.locator(CHANGES)
    copy = tab.locator("[data-do=report-copy]")
    expect(copy).to_have_text("未反映のまま本文をコピー")
    for control in (APPLY, KEEP):
        expect(change.locator(control).first).to_be_in_viewport(ratio=1)
    panel, draft = change.bounding_box(), tab.locator(TEXT).bounding_box()
    assert panel and draft and panel["y"] >= 0
    if tab.viewport_size["width"] == 390:
        assert panel["y"] + panel["height"] <= copy.bounding_box()["y"] < draft["y"]
    else:
        assert draft["x"] + draft["width"] <= panel["x"]
        assert draft["y"] < panel["y"] + panel["height"]
    assert panel["y"] + panel["height"] < tab.locator("#report-evidence").bounding_box()["y"]


def confirm_and_return(tab, draft):
    # The shared dialog's close handler itself can move focus after submit.
    tab.locator("#editor").evaluate("""dialog => {
        window.reportClosed = false;
        dialog.addEventListener('close', () => { window.reportClosed = true; }, {once:true});
    }""")
    submit(tab)
    tab.wait_for_function("window.reportClosed")
    expect(draft).to_be_focused()


def conflict_case(ledger, browser, deleted):
    item = task(ledger)
    with report(ledger, browser) as (tab, draft):
        initial = draft.input_value()
        line, = (line for line in initial.splitlines() if TASK + "（予定" in line)
        chosen = initial.replace(line, "" if deleted else line + "　" + PERSONAL) + "\n" + NOTE
        draft.fill(chosen)
        finish(ledger, item)
        changes = update(tab, draft)
        expect(changes).to_contain_text("競合")
        expect(changes).to_contain_text(TASK)
        expect(changes).to_contain_text("予定")
        expect(changes).to_contain_text("完了")
        expect(changes.locator(APPLY)).to_be_visible()
        expect(changes.locator(KEEP)).to_be_visible()
        check_layout(tab)
        if not deleted:
            renamed = chosen.replace("【予定】", "【来週に向けて】")
            draft.fill(renamed)
            expect(changes).to_contain_text("見出し")
            expect(changes.locator(APPLY)).to_have_count(0)
            expect(changes.locator(KEEP)).to_be_visible()
            expect(draft).to_have_value(renamed)
            draft.fill(chosen)
            expect(changes.locator(APPLY)).to_be_visible()
        proposal(tab, TASK, KEEP)
        expect(draft).to_have_value(chosen)
        resolved(tab)
        update(tab, draft)
        resolved(tab)
        click(tab, "[data-do=report-build]")
        expect(tab.locator("#editor")).to_contain_text("置き換")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        expect(draft).to_have_value(chosen)
        click(tab, "[data-do=report-build]")
        confirm_and_return(tab, draft)
        expect(draft).to_have_value(ledger.work("report", kind="standup")["draft"])
        assert NOTE not in draft.input_value() and TASK + "（完了）" in draft.input_value()


def edited(ledger, browser):
    conflict_case(ledger, browser, False)


def deleted(ledger, browser):
    conflict_case(ledger, browser, True)


def conflict_apply(ledger, browser):
    item = task(ledger)
    with report(ledger, browser) as (tab, draft):
        initial = draft.input_value()
        line, = (line for line in initial.splitlines() if TASK + "（予定" in line)
        changed = initial.replace(line, line + "　" + PERSONAL) + "\n" + NOTE
        draft.fill(changed)
        finish(ledger, item)
        changes = update(tab, draft)
        expect(changes).to_contain_text("競合")
        expect(draft).to_have_value(changed)
        proposal(tab, TASK)
        expect(tab.locator("#editor")).to_contain_text(PERSONAL)
        confirm_and_return(tab, draft)
        value = draft.input_value()
        assert value.count(NOTE) == 1 and TASK not in section(value, "予定")
        assert section(value, "完了実績").count(TASK + "（完了）") == 1
        update(tab, draft)
        resolved(tab)


def choose_replacement(ledger, browser, deleted):
    item = task(ledger)
    with report(ledger, browser) as (tab, draft):
        initial = draft.input_value()
        line, = (line for line in initial.splitlines() if TASK + "（予定" in line)
        rewritten = "顧客向け原稿に最終校正を入れる予定"
        extra = "・" + PERSONAL
        replacement = extra if deleted else extra + "\n" + rewritten
        edited = initial.replace(line, replacement) + "\n" + NOTE
        draft.fill(edited)
        finish(ledger, item)
        changes = update(tab, draft)
        expect(changes).to_contain_text("競合")
        proposal(tab, TASK)
        select = tab.locator("#resolve-line-0")
        expect(select).to_be_visible()
        expect(select).to_have_value("")
        expect(select.locator('option[value="-1"]')).to_contain_text("削除")
        expect(select.locator("option").filter(has_text=extra)).to_have_count(1)
        fits(tab, "pick report line", None)
        click(tab, "#submit")
        expect(tab.locator("#editor")).to_be_visible()
        expect(draft).to_have_value(edited)
        if deleted:
            select.select_option("-1")
        else:
            index = edited.splitlines().index(rewritten)
            expect(select.locator(f'option[value="{index}"]')).to_contain_text(rewritten)
            select.select_option(str(index))
        confirm_and_return(tab, draft)
        value = draft.input_value()
        assert extra in section(value, "予定") and value.count(extra) == 1
        assert "該当する記録なし" not in section(value, "予定")
        assert value.endswith(NOTE) and value.count(NOTE) == 1
        assert rewritten not in value and TASK not in section(value, "予定")
        assert section(value, "完了実績").count(TASK + "（完了）") == 1
        assert TASK in draft.evaluate("d => d.value.slice(d.selectionStart, d.selectionEnd)")
        update(tab, draft)
        resolved(tab)


def rewritten(ledger, browser):
    choose_replacement(ledger, browser, False)


def deleted_with_note(ledger, browser):
    choose_replacement(ledger, browser, True)


def revalidate(ledger, browser):
    item = task(ledger)
    with report(ledger, browser) as (tab, draft):
        edited = draft.input_value() + "\n" + NOTE
        draft.fill(edited)
        ledger.cli("start", item["id"])
        changes = update(tab, draft)
        expect(changes).to_contain_text("進行中")
        finish(ledger, item)
        proposal(tab, TASK)
        expect(draft).to_have_value(edited)
        expect(changes).to_contain_text("完了")
        expect(changes).not_to_contain_text("進行中")
        expect(tab.locator("#report-status")).to_contain_text("もう一度")
        proposal(tab, TASK)
        value = draft.input_value()
        assert section(value, "完了実績").count(TASK + "（完了）") == 1
        assert value.endswith(NOTE) and TASK not in section(value, "予定")
        resolved(tab)


def same_name(ledger, browser):
    items = [task(ledger), task(ledger)]
    # Rows are ordered by stored timestamps and IDs, including ties.
    payload = ledger.work("report", kind="standup")
    planned_rows = next(s["rows"] for s in payload["sections"] if s["key"] == "planned")
    first, second = [row["id"] for row in planned_rows]
    assert {first, second} == {item["id"] for item in items}
    with report(ledger, browser, 1280) as (tab, draft):
        original = draft.input_value()
        rows = [row for row in original.splitlines() if TASK + "（予定" in row]
        assert len(rows) == 2 and rows[0] == rows[1]
        # The note between two identical lines marks which one must stay.
        draft.fill(original.replace(rows[0], rows[0] + "\n" + NOTE, 1))
        finish(ledger, planned_rows[1])
        changes = update(tab, draft)
        expect(changes).to_contain_text(TASK)
        check_layout(tab)
        proposal(tab, TASK)
        value = draft.input_value()
        planned = section(value, "予定")
        assert rows[0] + "\n" + NOTE in planned and planned.count(rows[0]) == 1
        assert section(value, "完了実績").count(TASK + "（完了）") == 1
        assert value.count(NOTE) == 1
        update(tab, draft)
        resolved(tab)
        with reader(ledger) as db:
            states = dict(db.execute("SELECT id,state FROM tasks"))
        assert states == {first: "planned", second: "done"}


def multiple(ledger, browser):
    a, b = task(ledger), task(ledger, OTHER)
    with report(ledger, browser) as (tab, draft):
        initial = draft.input_value()
        draft.fill(initial + "\n" + NOTE)
        for item in (a, b):
            finish(ledger, item)
        changes = update(tab, draft)
        expect(changes.locator(APPLY)).to_have_count(2)
        expect(changes).to_contain_text(re.compile(r"完了\s*2件"))
        check_layout(tab)
        proposal(tab, OTHER)
        value = draft.input_value()
        assert TASK + "（予定" in section(value, "予定")
        assert OTHER + "（完了）" in section(value, "完了実績")
        assert OTHER not in section(value, "予定") and value.endswith(NOTE)
        expect(changes.locator(APPLY)).to_have_count(1)
        expect(changes.locator(APPLY)).to_be_focused()
        proposal(tab, TASK)
        value = draft.input_value()
        for title in (TASK, OTHER):
            assert section(value, "完了実績").count(title + "（完了）") == 1
            assert title not in section(value, "予定")
        assert "該当する記録なし" not in section(value, "完了実績")
        assert value.endswith(NOTE) and value.count(NOTE) == 1
        expect(draft).to_be_focused()
        update(tab, draft)
        resolved(tab)
        click(tab, "#refresh")
        expect(draft).to_have_value(value)
        resolved(tab)
        click(tab, "[data-do=report-copy]")
        expect(tab.locator("#report-status")).to_contain_text("コピーできませんでした")
        expect(draft).to_have_value(value)
        assert tab.evaluate("window.testCopies") == []
        tab.evaluate("window.allowCopy=true")
        click(tab, "[data-do=report-copy]")
        assert tab.evaluate("window.testCopies") == [value] and PRIVATE not in value
        expect(tab.locator("#report-status")).to_contain_text("送信はしていません")


def project_scope(ledger, browser):
    a, b = task(ledger), task(ledger)
    left = project(ledger, a, "A社")
    right = project(ledger, b, "B社")
    assert left["project_id"] != right["project_id"]
    with report(ledger, browser, kind="project", project_id=left["project_id"]) as (tab, draft):
        edited = draft.input_value() + "\n" + NOTE
        assert "A社" in edited and "B社" not in edited
        draft.fill(edited)
        finish(ledger, b)
        update(tab, draft)
        resolved(tab)
        expect(draft).to_have_value(edited)
        finish(ledger, a)
        changes = update(tab, draft)
        expect(changes).to_contain_text(TASK)
        expect(changes).not_to_contain_text("B社")
        tab.locator("#report-project").select_option(right["project_id"])
        resolved(tab)
        expect(tab.locator("[data-do=report-copy]")).to_be_disabled()
        click(tab, "[data-do=report-restore]")
        expect(draft).to_have_value(edited)
        proposal(tab, TASK)
        # A related submission can be offered as a distinct, explicit change.
        if changes.locator(APPLY).count():
            proposal(tab, "A社")
        value = draft.input_value()
        done = section(value, "完了実績")
        assert TASK + "（完了）" in done and "提出" not in done
        assert "A社向けの提案書 の提出を確認" in section(value, "未確認事項")
        assert "B社" not in value and "提出予定" not in section(value, "予定")
        assert value.count(NOTE) == 1 and PRIVATE not in value
        update(tab, draft)
        resolved(tab)
        assert all(d["status"] == "open" for d in ledger.work("portfolio")["deliveries"])


def outside_period(ledger, browser):
    old_day = date.today() - timedelta(days=4)
    task(ledger, "先週の打ち合わせ準備", old_day)
    outside = task(ledger, OTHER)
    with report(ledger, browser, kind="daily", date=str(old_day)) as (tab, draft):
        prior = draft.input_value() + "\n" + NOTE
        assert "先週の打ち合わせ準備" in prior and OTHER not in prior
        draft.fill(prior)
        finish(ledger, outside)
        update(tab, draft)
        resolved(tab)
        expect(draft).to_have_value(prior)
        assert OTHER not in tab.locator("#report-evidence").text_content()


def main():
    cases = (edited, deleted, conflict_apply, rewritten, deleted_with_note, revalidate,
             same_name, multiple, project_scope, outside_period)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=[case.__name__ for case in cases])
    options = parser.parse_args()
    exe = options.exe.resolve(strict=True)
    print("sha256", hashlib.sha256(exe.read_bytes()).hexdigest(), flush=True)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(headless=True)
        try:
            for case in cases:
                if options.case and case.__name__ not in options.case:
                    continue
                with tempfile.TemporaryDirectory(prefix="dayloop-ux-report-") as root:
                    ledger = Ledger(root, exe)
                    ledger.home.mkdir()
                    (ledger.home / ".demo").write_text("Synthetic planning clock", encoding="utf-8")
                    ledger.work("day", date=str(date.today()), start="09:00", end="18:00", off=False,
                                busy=[], op_id="shift", confirmed=True, expected_revision=0)
                    case(ledger, browser)
                    print(case.__name__, "passed", flush=True)
        finally:
            browser.close()


if __name__ == "__main__":
    try:
        main()
    except (Error, AssertionError) as exc:
        message = re.sub(r"https?://\S+", "[local]", str(exc) or type(exc).__name__)
        raise RuntimeError(message).with_traceback(exc.__traceback__) from None
