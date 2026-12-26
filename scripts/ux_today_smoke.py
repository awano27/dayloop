"""Exercise daily one-step actions, undo, browser history and unsaved text. Local synthetic data only."""
import argparse
import tempfile
from datetime import date, datetime
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, click, fill, fits, page, ready, submit

TASKS = ["週次報告を作成する", "契約書の修正案をレビューする", "採用面接の評価を書く", "経費を精算する"]


def add_tasks(ledger):
    for title in TASKS:
        ledger.cli("add", title, "--estimate", "20")


def begin(tab):
    if tab.locator("#editor").is_visible():
        submit(tab)


def row(tab, title):
    return tab.locator(".item.task").filter(has_text=title)


def state(tab, title):
    return tab.evaluate("title=>data.tasks.find(t=>t.title===title).state", title)


def one_step_and_undo(ledger, browser, shots):
    add_tasks(ledger)
    with ledger.screen(browser) as tab:
        begin(tab)
        tab.set_viewport_size({"width": 1280, "height": 800})
        for title in TASKS[:3]:
            box = row(tab, title).bounding_box()
            assert box["y"] + box["height"] <= 800, (title, box)
        fits(tab, "today-tasks", shots)

        title = TASKS[1]
        row(tab, title).get_by_role("button", name=f"「{title}」を完了にする").click()
        ready(tab)
        expect(tab.locator("#editor")).to_be_hidden()
        assert state(tab, title) == "done"
        expect(tab.locator("#status")).to_contain_text(title)
        fits(tab, "today-undo", shots)
        click(tab, "#status [data-do=reopen]")
        assert state(tab, title) == "planned"
        expect(row(tab, title).locator("[data-do=done]")).to_be_visible()

        title = TASKS[2]
        row(tab, title).locator("[data-do=start]").click()
        ready(tab)
        assert state(tab, title) == "in_progress"
        row(tab, title).locator("[data-do=done]").click()
        ready(tab)
        tab.reload(wait_until="networkidle")
        expect(tab.locator("#status")).to_be_hidden()
        row(tab, title).locator("[data-do=reopen]").click()
        ready(tab)
        assert state(tab, title) == "in_progress"
        assert tab.evaluate("data.timing.running.title") == title


def repeated_click_and_keyboard(ledger, browser, shots):
    add_tasks(ledger)
    with ledger.screen(browser) as tab:
        begin(tab)
        tab.locator(".focus [data-do=done]").dblclick(delay=20)
        ready(tab)
        tab.wait_for_timeout(700)
        assert [state(tab, t) for t in TASKS].count("done") == 1
        click(tab, "#status [data-do=reopen]")
        # The next row slides under the pointer after a completion.
        row(tab, TASKS[0]).locator("[data-do=done]").dblclick(delay=20)
        ready(tab)
        tab.wait_for_timeout(700)
        assert [state(tab, t) for t in TASKS] == ["done"] + ["planned"] * 3
        box = row(tab, TASKS[1]).locator("[data-do=done]").bounding_box()
        for _ in range(2):
            tab.mouse.click(box["x"] + 12, box["y"] + 12, click_count=1)
            tab.wait_for_timeout(120)
        assert [state(tab, t) for t in TASKS].count("done") == 2

        row(tab, TASKS[3]).locator("[data-do=done]").focus()
        for _ in range(4):
            tab.keyboard.down("Enter")
            tab.wait_for_timeout(120)
        tab.keyboard.up("Enter")
        ready(tab)
        expect(row(tab, TASKS[3]).locator("[data-do=reopen]")).to_be_focused()
        tab.keyboard.press("Enter")
        ready(tab)
        assert state(tab, TASKS[3]) == "planned"
        expect(row(tab, TASKS[3]).locator("[data-do=done]")).to_be_focused()

        row(tab, TASKS[3]).locator("[data-do=start]").focus()
        for _ in range(2):
            tab.keyboard.press("Enter")
            ready(tab)
        assert state(tab, TASKS[3]) == "in_progress"
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        tab.locator(".focus [data-do=done]").focus()
        tab.keyboard.press("Enter")
        ready(tab)
        expect(tab.locator(".item.task [data-do=reopen]:focus")).to_have_count(1)
        tab.keyboard.press("Enter")
        ready(tab)
        row(tab, TASKS[2]).locator("[data-do=start]").dblclick(delay=20)
        tab.wait_for_timeout(300)
        assert tab.evaluate("data.timing.running?.title") == TASKS[2]


def blocked_tasks_have_no_shortcut(ledger, browser, shots):
    add_tasks(ledger)
    with ledger.screen(browser) as tab:
        begin(tab)
        row(tab, TASKS[0]).locator("[data-do=edit-task]").click()
        ready(tab)
        click(tab, "#fields [data-do=new-wait]")
        fill(tab, who="田中さん", request="数値の確認", evidence="口頭で依頼")
        submit(tab)
        blocked = row(tab, TASKS[0])
        expect(blocked).to_contain_text("相手待ち　田中さん / 数値の確認")
        expect(blocked.locator("[data-do=done],[data-do=start]")).to_have_count(0)
        fits(tab, "today-blocked", shots)
        blocked.locator("[data-do=reply]").click()
        ready(tab)
        fill(tab, evidence="電話で回答を確認")
        submit(tab)
        expect(blocked.locator("[data-do=done]")).to_be_visible()
        expect(blocked).not_to_contain_text("相手待ち")


def one_place_for_a_submission(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        ledger.attach_demo()
        panel = tab.locator("#body section").filter(has_text="A社 更新提案")
        expect(panel).to_have_count(1)
        for text in ("提出期限", "提出見込み 16:00", "最終受領 15:15", "未回答", "回答待ち"):
            expect(panel).to_contain_text(text)
        panel.locator("summary").click()
        expect(panel.locator("[data-do=promise]")).to_be_visible()


def menu_groups(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        listed = tab.locator("nav button").evaluate_all("list=>list.map(b=>b.dataset.id)")
        assert sorted(listed) == sorted(tab.evaluate("Object.keys(pages)")), listed
        for width, height in ((1280, 800), (1280, 720), (1000, 700), (800, 700), (390, 844)):
            tab.set_viewport_size({"width": width, "height": height})
            for button in tab.locator("nav button").all():
                box = button.bounding_box()
                assert box["x"] >= 0 and box["x"] + box["width"] <= width, (width, box)
                assert box["y"] + box["height"] <= height, (width, height, box)
            if width > 920:
                quit_box = tab.locator("aside [data-do=quit]").bounding_box()
                assert quit_box["y"] + quit_box["height"] <= height, (width, height, quit_box)


def history_and_reload(ledger, browser, shots):
    add_tasks(ledger)
    with ledger.screen(browser) as tab:
        begin(tab)
        current = tab.locator("nav [aria-current]")
        page(tab, "wait")
        page(tab, "forecast")
        tab.reload(wait_until="networkidle")
        expect(current).to_have_attribute("data-id", "forecast")
        for move, expected in ((tab.go_back, "wait"), (tab.go_back, "today"), (tab.go_forward, "wait")):
            move()
            expect(current).to_have_attribute("data-id", expected)
            ready(tab)
        assert "#" not in tab.url
        click(tab, "[data-do=new-wait]")
        tab.evaluate("history.back()")
        expect(tab.locator("#editor")).to_be_hidden()
        expect(current).to_have_attribute("data-id", "wait")


def unsaved_text(ledger, browser, shots):
    ledger.cli("wait", "構成図", "--who", "佐藤さん", "--check", "明日15時")
    with ledger.screen(browser) as tab:
        begin(tab)
        page(tab, "wait")
        click(tab, "#body [data-do=promise]")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        click(tab, "#body [data-do=promise]")
        fill(tab, evidence="電話で確認した内容")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_visible()
        expect(tab.locator("#warning")).to_contain_text("保存されていません")
        expect(tab.locator("[name=evidence]")).to_have_value("電話で確認した内容")
        fits(tab, "unsaved-text", shots)
        click(tab, "#editor footer [data-do=cancel]")
        expect(tab.locator("#editor")).to_be_hidden()

        sent = ledger.work("delivery", op_id="d", confirmed=True, expected_revision=0, recipient="A社",
                           artifact="提案書", deadline=datetime.combine(date.today(), datetime.min.time())
                           .replace(hour=23, minute=59).astimezone().isoformat(), source="manual",
                           evidence="合意", buffer_min=0, continuous=False, task_ids=[], commitment_ids=[])
        assert sent["delivery"]["id"]
        page(tab, "today")
        click(tab, "[data-do=closure]")
        click(tab, "#fields [data-do=delivery-submit]")
        fill(tab, evidence="受付番号を確認")
        tab.keyboard.press("Escape")
        expect(tab.locator("#warning")).to_contain_text("保存されていません")
        expect(tab.locator("[name=evidence]")).to_have_value("受付番号を確認")
        tab.keyboard.press("Escape")
        expect(tab.locator("#dialog-title")).to_contain_text("記録を確定")


def narrow(ledger, browser, shots):
    add_tasks(ledger)
    note = ledger.root / "定例.md"
    note.write_text("TODO: 仕様を決める\n", encoding="utf-8")
    ledger.cli("intake", "note", str(note))
    ledger.cli("intake", "note", str(note))
    with ledger.screen(browser, width=390) as tab:
        begin(tab)
        expect(tab.locator("nav [data-id=inbox] b")).to_be_visible()
        for button in tab.locator(".item.task button").all():
            box = button.bounding_box()
            assert box["x"] >= 0 and box["x"] + box["width"] <= 390, box
        row(tab, TASKS[3]).locator("[data-do=done]").click()
        ready(tab)
        assert state(tab, TASKS[3]) == "done"
        toast = tab.locator("#status").bounding_box()
        assert toast["width"] > 300 and toast["x"] >= 0 and toast["x"] + toast["width"] <= 390, toast
        fits(tab, "today-narrow", shots)


CASES = [one_step_and_undo, repeated_click_and_keyboard, blocked_tasks_have_no_shortcut,
         one_place_for_a_submission, menu_groups, history_and_reload, unsaved_text, narrow]

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=[case.__name__ for case in CASES])
    parser.add_argument("--shots", type=Path)
    args = parser.parse_args()
    if args.shots:
        args.shots.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch()
        for case in CASES:
            if args.case and case.__name__ not in args.case:
                continue
            with tempfile.TemporaryDirectory(prefix="dayloop-today-") as root:
                case(Ledger(root, str(args.exe.resolve())), browser, args.shots)
            print("ok", case.__name__)
        browser.close()
