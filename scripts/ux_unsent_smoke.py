"""Exercise unsent reply handling without using a system clipboard or real ledger."""

import argparse
import hashlib
import json
import re
import tempfile
import traceback
from contextlib import contextmanager
from datetime import date, datetime, time
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ux_entry_smoke import PHONE, reader, tasks
from work_smoke import Ledger, click, fill, fits, page, ready, submit


PRIVATE = "架空の追記だけに含む文言"
SAME_TITLE = "同名の照会"
PANEL = "#reply-result"


def operations(ledger, name):
    with reader(ledger) as db:
        actions = [json.loads(row[0]) for row in db.execute("SELECT payload FROM work_operations")]
    return [args for action, args in actions if action == name]


def body_absent(ledger, tab, texts, payloads):
    # Check both templates and changes. Request bodies are inspected only for
    # leaks. Do not log headers, the dashboard location or clipboard contents.
    assert all(not any(t in body for t in texts) for body in payloads)
    with reader(ledger) as db:
        assert not any(t in line for line in db.iterdump() for t in texts)
    for path in ledger.home.rglob("*"):
        if path.is_file() and path.suffix in (".md", ".json", ".jsonl"):
            contents = path.read_text(encoding="utf-8")
            assert not any(t in contents for t in texts)
    assert tab.evaluate("""texts => [sessionStorage, localStorage].every(store =>
        Object.values(store).every(s => !texts.some(t => s.includes(t))))""", list(texts))


@contextmanager
def sample(ledger, browser):
    with ledger.screen(browser, "demo") as tab:
        ledger.attach_demo()
        tab.set_viewport_size({"width": PHONE[0], "height": PHONE[1]})
        tab.clock.set_fixed_time(datetime.combine(date.today(), time(15)).astimezone())
        tab.evaluate("""() => {
            window.copyAttempts = 0;
            window.copied = [];
            window.allowCopy = false;
            Object.defineProperty(navigator, "clipboard", {value: {
                writeText: async text => {
                    copyAttempts++;
                    if (!allowCopy) throw new Error("テスト用のコピー失敗");
                    copied.push(text);
                }
            }});
            document.execCommand = () => false;
        }""")
        texts, payloads = {PRIVATE}, []

        def inspect(request):
            if request.method == "POST":
                payloads.append(json.dumps(request.post_data_json, ensure_ascii=False))

        tab.on("request", inspect)
        yield tab, texts
        body_absent(ledger, tab, texts, payloads)


def button(task, action, scope=PANEL):
    return f"{scope} [data-do=reply-{action}][data-id='{task['id']}']"


def action_response(tab, action):
    return tab.expect_response(lambda r: r.url.endswith("/api") and r.request.method == "POST"
                               and r.request.post_data_json["action"] == action)


def edit(tab, texts, mark, choice="brief"):
    tab.locator(f"#impact-result [data-choice={choice}] input[type=radio]").check()
    field = tab.locator("#draft-reply")
    generated = field.input_value()
    assert generated and PRIVATE not in generated
    texts.add(generated)
    value = generated + "\n" + PRIVATE + " " + mark
    field.fill(value)
    return value


def save(tab, choice="brief"):
    if tab.locator("#risk-label").is_visible():
        tab.locator("#risk-label input").check()
    with action_response(tab, "work_accept") as accepted:
        submit(tab)
    result = accepted.value.json()
    assert result["sent"] is False and result["booking"]["choice"] == choice
    task = result["task"]
    for action in ("open", "copy", "record"):
        expect(tab.locator(button(task, action))).to_be_visible()
    expect(tab.locator(PANEL)).to_be_in_viewport()
    expect(tab.locator(PANEL)).to_contain_text("未送信")
    expect(tab.locator(PANEL)).to_contain_text(re.compile("このタブ|同じタブ"))
    fits(tab, "after accepting", None)
    return task


def candidate(tab, texts):
    click(tab, "#body [data-do=compare-candidate]")
    draft = edit(tab, texts, "図表は明日の確認でよろしいでしょうか。")
    task = save(tab)
    assert tab.evaluate("copyAttempts") == 0
    return task, draft


def close_dialog(tab):
    for _ in range(3):
        if not tab.locator("#editor").is_visible():
            return
        tab.keyboard.press("Escape")
        ready(tab)
    expect(tab.locator("#editor")).to_be_hidden()


def reopen(tab, task, draft, *, from_task=False):
    if from_task:
        click(tab, f"#body [data-do=edit-task][data-id='{task['id']}']")
        expect(tab.locator("#dialog-title")).to_have_text(task["title"])
    click(tab, button(task, "open", "#editor" if from_task else PANEL))
    expect(tab.locator("#saved-reply")).to_have_value(draft)
    fits(tab, "saved reply", None)


def copied(tab, expected):
    tab.wait_for_function("n => copied.length >= n", arg=len(expected))
    assert tab.evaluate("copied") == expected


def copy_success(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        task, draft = candidate(tab, texts)
        original = tasks(ledger)
        tab.evaluate("allowCopy = true")
        click(tab, button(task, "copy"))
        copied(tab, [draft])
        expect(tab.locator(PANEL)).to_contain_text("未送信")
        assert tasks(ledger) == original and not operations(ledger, "work_reply_record")
        page(tab, "wait")
        page(tab, "today")
        click(tab, "#refresh")
        reopen(tab, task, draft, from_task=True)


def copy_failure(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        task, draft = candidate(tab, texts)
        click(tab, button(task, "copy"))
        expect(tab.locator("#saved-reply")).to_have_value(draft)
        expect(tab.locator("#editor")).to_contain_text(re.compile("失敗|できません|Ctrl\\+C"))
        assert tab.locator("#saved-reply").evaluate(
            "e => e === document.activeElement && !e.selectionStart && e.selectionEnd === e.value.length")
        assert tab.evaluate("copyAttempts === 1 && !copied.length")
        close_dialog(tab)
        page(tab, "inbox")
        page(tab, "today")
        reopen(tab, task, draft)
        close_dialog(tab)
        tab.evaluate("allowCopy = true")
        click(tab, button(task, "copy"))
        copied(tab, [draft])
        assert tab.evaluate("copyAttempts") == 2
        assert not operations(ledger, "work_reply_record")
        expect(tab.locator(PANEL)).to_contain_text("未送信")


def choices(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        click(tab, "#body [data-do=compare-candidate]")
        full = edit(tab, texts, "全件案", "full")
        brief = edit(tab, texts, "要点案 <資料> & 共有")
        edit(tab, texts, "辞退案", "decline")
        for option, text in (("full", full), ("brief", brief)):
            tab.locator(f"#impact-result [data-choice={option}] input").check()
            expect(tab.locator("#draft-reply")).to_have_value(text)
        task = save(tab)
        reopen(tab, task, brief)
        assert len(operations(ledger, "work_accept")) == 1


def same_name(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        entries = []
        for start, mark in (("16:30", "経理部向け"), ("17:00", "調達部向け")):
            click(tab, "#create")
            fill(tab, title=SAME_TITLE, min=10, requested_at=f"{date.today()}T17:45")
            click(tab, "#fields [data-do=compare]")
            if not tab.locator("#impact-inputs").evaluate("d => d.open"):
                click(tab, "#impact-inputs > summary")
            fill(tab, start=start, later="17:40")
            expect(tab.locator("#impact-result [data-choice=full]")).to_contain_text(start)
            draft = edit(tab, texts, mark, "full")
            entries.append((save(tab, "full"), draft))
        first, second = [task for task, _ in entries]
        assert first["title"] == second["title"] == SAME_TITLE and first["id"] != second["id"]
        page(tab, "inbox")
        page(tab, "today")
        for start in ("16:30", "17:00"):
            expect(tab.locator(PANEL)).to_contain_text(start)
        for task, text in entries:
            reopen(tab, task, text, from_task=True)
            close_dialog(tab)
        tab.evaluate("allowCopy = true")
        for task, text in reversed(entries):
            click(tab, button(task, "copy"))
        copied(tab, [text for _, text in reversed(entries)])
        assert len(operations(ledger, "work_accept")) == 2
        assert not operations(ledger, "work_reply_record")
        click(tab, button(first, "record"))
        expect(tab.locator("#editor")).to_contain_text("16:30")
        submit(tab)
        saved, = operations(ledger, "work_reply_record")
        assert saved["id"] == first["id"]
        expect(tab.locator(button(first, "record"))).to_have_count(0)
        expect(tab.locator(button(second, "record"))).to_be_visible()
        reopen(tab, second, entries[1][1])


def completed(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        task, draft = candidate(tab, texts)
        click(tab, f"#body [data-do=edit-task][data-id='{task['id']}']")
        tab.locator("#task-action").select_option("finish_task")
        submit(tab)
        assert next(t for t in tasks(ledger) if t["id"] == task["id"])["state"] == "done"
        page(tab, "report")
        page(tab, "today")
        expect(tab.locator(PANEL)).to_contain_text("未送信")
        reopen(tab, task, draft)
        assert not operations(ledger, "work_reply_record")


def waiting(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        task, original = candidate(tab, texts)
        edit_task = f"#body [data-do=edit-task][data-id='{task['id']}']"
        click(tab, edit_task)
        click(tab, "#editor [data-do=new-wait]")
        fill(tab, who="架空支店", request="見積の回答", evidence="確認用の口頭依頼")
        expect(tab.locator("#fields [name=link]")).to_have_value(task["id"])
        submit(tab)
        click(tab, edit_task)
        waiting_option = tab.locator("#task-action option[value=continue_waiting]")
        expect(waiting_option).to_have_count(1)
        click(tab, button(task, "open", "#editor"))
        draft = tab.locator("#saved-reply")
        expect(draft).to_have_value(original)
        corrected = original + "\n補足の回答をお待ちしております。"
        draft.fill(corrected)
        click(tab, button(task, "record", "#editor"))
        tab.keyboard.press("Escape")
        expect(draft).to_have_value(corrected)
        tab.keyboard.press("Escape")
        expect(tab.locator("#task-action")).to_be_visible()
        expect(waiting_option).to_have_count(1)
        expect(tab.locator("#task-action option[value=finish_task]")).to_have_count(0)
        close_dialog(tab)
        page(tab, "inbox")
        page(tab, "today")
        reopen(tab, task, corrected)
        assert not operations(ledger, "work_reply_record")


def record(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        task, draft = candidate(tab, texts)
        original = tasks(ledger)
        click(tab, button(task, "record"))
        expect(tab.locator("#editor")).to_contain_text(re.compile("送信しません|送信されません"))
        close_dialog(tab)
        assert not operations(ledger, "work_reply_record")
        reopen(tab, task, draft)
        close_dialog(tab)
        click(tab, button(task, "record"))
        with action_response(tab, "work_reply_record") as response:
            submit(tab)
        result = response.value.json()
        assert result["sent"] is False
        assert result["record"]["author"] == "user" and result["record"]["recorded_at"]
        saved, = operations(ledger, "work_reply_record")
        assert saved["id"] == task["id"] and saved["confirmed"] is True
        assert set(saved) == {"id", "expected_revision", "op_id", "confirmed"}
        assert tasks(ledger) == original and tab.evaluate("copyAttempts") == 0
        page(tab, "inbox")
        page(tab, "today")
        click(tab, f"#body [data-do=edit-task][data-id='{task['id']}']")
        expect(tab.locator("#editor")).to_contain_text("本人")
        expect(tab.locator(button(task, "record", "#editor"))).to_have_count(0)
    # A fresh browser should recover only the attestation, never the contents.
    with ledger.screen(browser) as fresh:
        click(fresh, f"#body [data-do=edit-task][data-id='{task['id']}']")
        expect(fresh.locator("#editor")).to_contain_text("本人")
        expect(fresh.locator(button(task, "open", "#editor"))).to_have_count(0)
        expect(fresh.locator("#saved-reply")).to_have_count(0)


def record_retry(ledger, browser, *, lost=False):
    with sample(ledger, browser) as (tab, texts):
        task, draft = candidate(tab, texts)
        attempts = []

        def interrupt(route):
            request = route.request
            if request.method != "POST" or request.post_data_json["action"] != "work_reply_record":
                return route.fallback()
            attempts.append(request.post_data_json["args"])
            if len(attempts) > 1:
                return route.fallback()
            if not lost:
                return route.fulfill(status=503, json={"error": "テスト用の保存失敗"})
            response = route.fetch(max_redirects=0)
            assert response.ok and response.json()["sent"] is False
            route.abort("failed")

        local_api = tab.url + "api"
        tab.route(local_api, interrupt)
        try:
            click(tab, button(task, "record"))
            click(tab, "#submit")
            expect(tab.locator("#warning")).not_to_be_empty()
            assert len(operations(ledger, "work_reply_record")) == int(lost)
            if not lost:
                close_dialog(tab)
                reopen(tab, task, draft)
                close_dialog(tab)
                click(tab, button(task, "record"))
            submit(tab)
            assert len(attempts) == 2
            if lost:
                assert attempts[0] == attempts[1]
            assert len(operations(ledger, "work_reply_record")) == 1
            assert tab.evaluate("copyAttempts") == 0
        finally:
            tab.unroute(local_api, interrupt)


def new_session(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        task, draft = candidate(tab, texts)
        reopen(tab, task, draft)
    with ledger.screen(browser) as fresh:
        assert any(t["id"] == task["id"] for t in tasks(ledger))
        click(fresh, f"#body [data-do=edit-task][data-id='{task['id']}']")
        expect(fresh.locator(button(task, "open", "#editor"))).to_have_count(0)
        expect(fresh.locator("#saved-reply")).to_have_count(0)
        assert not operations(ledger, "work_reply_record")


def decline(ledger, browser):
    with sample(ledger, browser) as (tab, texts):
        original = tasks(ledger)
        click(tab, "#body [data-do=compare-candidate]")
        edit(tab, texts, "辞退案のみ", "decline")
        submit(tab)
        expect(tab.locator(PANEL)).to_be_hidden()
        assert tasks(ledger) == original and tab.evaluate("copyAttempts") == 0
        assert not operations(ledger, "work_accept") and not operations(ledger, "work_reply_record")


CASES = {
    "copy": copy_success, "retry": copy_failure, "choices": choices,
    "same-name": same_name, "done": completed, "record": record, "decline": decline,
    "waiting": waiting,
    "record-failure": record_retry, "new-session": new_session,
    "record-lost": lambda ledger, browser: record_retry(ledger, browser, lost=True),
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
                    with tempfile.TemporaryDirectory(prefix="dayloop-unsent-") as root:
                        CASES[name](Ledger(root, exe), browser)
                    print(name, "passed", flush=True)
                except Exception:
                    failed.append(name)
                    print(name, re.sub(r"https?://\S+", "[local]", traceback.format_exc()), flush=True)
        finally:
            browser.close()
    if failed:
        raise SystemExit("Failed unsent checks: " + ", ".join(failed))


if __name__ == "__main__":
    main()
