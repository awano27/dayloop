"""Exercise the command palette and keyboard shortcuts. Local synthetic data only."""
import argparse
import tempfile
from contextlib import contextmanager
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, chromium, click, fill, fits, late_close, page, ready, submit

TASKS = ["週次報告を作成する", "契約書の修正案をレビューする", "採用面接の評価を書く"]


@contextmanager
def screen(ledger, browser, width=1280):
    """The usual screen, reloaded so that console errors at load time are seen too."""
    with ledger.screen(browser, width=width) as tab:
        problems = []
        tab.on("console", lambda m: problems.append(m.text) if m.type in ("error", "warning") else None)
        tab.add_init_script("""window.violations=[];
          document.addEventListener('securitypolicyviolation',v=>violations.push(v.violatedDirective));""")
        if tab.locator("#editor").is_visible():
            submit(tab)
        tab.reload(wait_until="networkidle")
        yield tab
        assert not problems and not tab.evaluate("violations"), (problems, tab.evaluate("violations"))


def add_tasks(ledger):
    for title in TASKS:
        ledger.cli("add", title, "--estimate", "20")


def palette(tab, text=""):
    ready(tab)
    tab.keyboard.press("Control+k")
    expect(tab.locator("#palette")).to_be_visible()
    expect(tab.locator("#palette-input")).to_be_focused()
    tab.keyboard.insert_text(text)


def options(tab):
    return tab.locator("#palette [role=option] > span:first-child").all_inner_texts()


def on_page(tab, key):
    expect(tab.locator("nav [aria-current]")).to_have_attribute("data-id", key)
    ready(tab)


def state(tab, title):
    return tab.evaluate("title=>data.tasks.find(t=>t.title===title).state", title)


def palette_navigates(ledger, browser, shots):
    with screen(ledger, browser) as tab:
        click(tab, "#palette-open")
        expect(tab.locator("#palette-input")).to_be_focused()
        assert options(tab)[:10] == tab.locator("nav button").evaluate_all(
            "list=>list.map(b=>pages[b.dataset.id])")
        fits(tab, "palette", shots)
        tab.keyboard.press("Escape")
        expect(tab.locator("#palette-open")).to_be_focused()

        palette(tab, "相手待ち")
        tab.keyboard.press("Enter")
        on_page(tab, "wait")
        expect(tab.locator("#palette")).to_be_hidden()

        palette(tab, "ａｉ依頼")
        expect(tab.locator("#palette [aria-selected=true]")).to_contain_text("AI依頼")
        tab.keyboard.press("Control+a")
        tab.keyboard.insert_text("該当しない言葉")
        expect(tab.locator("#palette-note")).to_contain_text("一致する操作はありません")
        tab.keyboard.press("Enter")
        expect(tab.locator("#palette")).to_be_visible()
        tab.keyboard.press("Escape")
        on_page(tab, "wait")


def arrows_wrap(ledger, browser, shots):
    with screen(ledger, browser) as tab:
        palette(tab)
        names = options(tab)
        chosen = tab.locator("#palette [aria-selected=true]")
        for key, name in (("ArrowUp", names[-1]), ("ArrowDown", names[0]), ("ArrowDown", names[1])):
            tab.keyboard.press(key)
            expect(chosen).to_have_count(1)
            expect(chosen).to_contain_text(name)
            expect(chosen).to_be_in_viewport()
            expect(tab.locator("#palette-input")).to_have_attribute(
                "aria-activedescendant", chosen.get_attribute("id"))
        tab.keyboard.press("Enter")
        on_page(tab, "inbox")


def task_commands_work_anywhere(ledger, browser, shots):
    add_tasks(ledger)
    with screen(ledger, browser) as tab:
        page(tab, "report")
        palette(tab, f"「{TASKS[1]}」を完了")
        tab.keyboard.press("Enter")
        on_page(tab, "today")
        expect(tab.locator("#status")).to_contain_text(f"「{TASKS[1]}」を完了しました")
        assert state(tab, TASKS[1]) == "done"
        assert TASKS[1] in ledger.cli("today").split("[完了]")[1]
        palette(tab, TASKS[1])
        expect(tab.locator("#palette [role=option]")).to_have_count(0)
        tab.keyboard.press("Escape")
        click(tab, "#status [data-do=reopen]")
        assert state(tab, TASKS[1]) == "planned"

        palette(tab, TASKS[0])
        assert options(tab) == [f"「{TASKS[0]}」{x}" for x in ("を開始", "を完了", "の操作")]
        tab.locator("#palette [role=option]").first.click()
        ready(tab)
        assert state(tab, TASKS[0]) == "in_progress"
        palette(tab, TASKS[0])
        assert options(tab) == [f"「{TASKS[0]}」{x}" for x in ("を完了", "の操作")]
        tab.keyboard.press("ArrowDown")
        tab.keyboard.press("Enter")
        expect(tab.locator("#dialog-title")).to_have_text(TASKS[0])


def work_outside_today_is_found(ledger, browser, shots):
    ledger.cli("add", "来月の企画を考える", "--backlog")
    ledger.cli("wait", "単価の回答", "--who", "調達部", "--check", "明日15時")
    note = ledger.root / "定例.md"
    note.write_text("TODO: 仕様を決める\n", encoding="utf-8")
    ledger.cli("intake", "note", str(note))
    with screen(ledger, browser) as tab:
        for text, title, key in (("企画", "来月の企画を考える", "inbox"), ("仕様を", "仕様を決める", "inbox")):
            page(tab, "today")
            palette(tab, text)
            assert options(tab) == [f"「{title}」を表示"], options(tab)
            tab.keyboard.press("Enter")
            on_page(tab, key)
            shown = tab.locator(".item:focus")
            expect(shown).to_contain_text(title)
            expect(shown).to_be_in_viewport()
        fits(tab, "palette-found", shots)
        # By the person asked as well as by the request.
        for text in ("単価", "調達部"):
            palette(tab, text)
            assert options(tab) == ["「単価の回答」の確認"], options(tab)
            tab.keyboard.press("Enter")
            expect(tab.locator("#dialog-title")).to_have_text("単価の回答")
            ready(tab)
            tab.keyboard.press("Escape")
            expect(tab.locator("#editor")).to_be_hidden()


def work_of_another_day_is_found(ledger, browser, shots):
    add_tasks(ledger)
    with screen(ledger, browser) as tab:
        click(tab, ".item.task [data-do=edit-task]")
        title = tab.locator("#dialog-title").inner_text()
        tab.locator("#fields select").first.select_option("carry_over")
        for field in tab.locator("#fields [name=reason]").all():
            field.fill("明日に回す")
        submit(tab)
        palette(tab, title)
        assert options(tab) == [f"「{title}」を表示"], options(tab)
        tab.keyboard.press("Enter")
        on_page(tab, "forecast")
        expect(tab.locator("#forecast-dependencies .item:focus")).to_contain_text(title)


def double_click_runs_one_command(ledger, browser, shots):
    add_tasks(ledger)
    with screen(ledger, browser) as tab:
        done = tab.locator(".item.task [data-do=done]").first.bounding_box()
        spot = done["x"] + 12, done["y"] + 12
        palette(tab, "今日の入力欄で登録")
        # Put the option right above a circle that would finish a task.
        tab.locator("#palette").evaluate("""(d,[x,y])=>{ d.style.margin='0';
          const o=d.querySelector('[role=option]').getBoundingClientRect(),b=d.getBoundingClientRect();
          d.style.left=x-(o.left-b.left)-12+'px'; d.style.top=y-(o.top-b.top)-12+'px'; }""", spot)
        tab.mouse.dblclick(*spot, delay=30)
        ready(tab)
        tab.wait_for_timeout(300)
        ready(tab)
        expect(tab.locator("#today-line")).to_be_focused()
        assert [state(tab, t) for t in TASKS] == ["planned"] * 3
        tab.wait_for_timeout(400)
        tab.mouse.click(*spot)
        ready(tab)
        assert [state(tab, t) for t in TASKS].count("done") == 1


def only_what_the_page_offers(ledger, browser, shots):
    ledger.cli("add", TASKS[0], "--estimate", "20")
    with screen(ledger, browser) as tab:
        palette(tab, "計画を確定")
        tab.keyboard.press("Enter")
        expect(tab.locator("#dialog-title")).to_have_text("計画の確認")
        submit(tab)
        palette(tab, "計画を確定")
        assert options(tab) == []
        tab.keyboard.press("Escape")

        tab.locator(".item.task [data-do=edit-task]").click()
        ready(tab)
        click(tab, "#fields [data-do=new-wait]")
        fill(tab, who="田中さん", request="数値の確認", evidence="口頭で依頼")
        submit(tab)
        palette(tab, TASKS[0])
        assert options(tab) == [f"「{TASKS[0]}」の操作"]
        tab.keyboard.press("Escape")


def closed_day(ledger, browser, shots):
    with screen(ledger, browser) as tab:
        palette(tab, "終業前の確認")
        tab.keyboard.press("Enter")
        expect(tab.locator("#dialog-title")).to_have_text("今日の記録を確定")
        submit(tab)
        palette(tab)
        names = options(tab)
        assert "新規登録" in names
        assert not {"計画を確定", "仮計画を見る", "終業前の確認"} & set(names), names
        tab.keyboard.press("Escape")


def escape_restores_focus(ledger, browser, shots):
    add_tasks(ledger)
    with screen(ledger, browser) as tab:
        line = tab.locator("#today-line")
        line.fill("途中の入力")
        line.evaluate("f=>f.setSelectionRange(2,2)")
        palette(tab, "見通し")
        tab.keyboard.press("Escape")
        expect(line).to_be_focused()
        tab.keyboard.type("X")
        expect(line).to_have_value("途中Xの入力")

        # The screen can refresh itself behind the palette and replace the button.
        start = tab.locator(".item.task [data-do=start]").nth(1)
        start.focus()
        palette(tab)
        tab.evaluate("refresh()")
        tab.keyboard.press("Escape")
        expect(start).to_be_focused()

        # The event of one closing can arrive after the palette is open again. The opener is the new one's.
        with late_close(tab):
            palette(tab)
            tab.keyboard.press("Escape")
            palette(tab)
            tab.evaluate("refresh()")
        tab.keyboard.press("Escape")
        expect(start).to_be_focused()


def composing_enter_runs_nothing(ledger, browser, shots):
    with screen(ledger, browser) as tab:
        palette(tab)
        ime = tab.context.new_cdp_session(tab)
        ime.send("Input.imeSetComposition", {"text": "見", "selectionStart": 1, "selectionEnd": 1})
        assert options(tab)
        tab.locator("#palette-input").dispatch_event(
            "keydown", {"key": "Enter", "isComposing": True, "bubbles": True, "cancelable": True})
        expect(tab.locator("#palette")).to_be_visible()
        ime.send("Input.insertText", {"text": "見通し"})
        expect(tab.locator("#palette [role=option]")).to_have_count(1)
        tab.keyboard.press("Enter")
        on_page(tab, "forecast")


def single_keys(ledger, browser, shots):
    with screen(ledger, browser) as tab:
        line = tab.locator("#today-line")
        for letter, key in (("i", "inbox"), ("w", "wait"), ("f", "forecast"), ("t", "today"), ("i", "inbox")):
            tab.keyboard.press("g")
            tab.keyboard.press(letter)
            on_page(tab, key)
        tab.keyboard.press("w")
        tab.keyboard.press("g")
        tab.wait_for_timeout(1200)
        tab.keyboard.press("w")
        tab.wait_for_timeout(200)
        on_page(tab, "inbox")

        tab.keyboard.press("n")
        on_page(tab, "today")
        expect(line).to_be_focused()
        expect(line).to_have_value("")
        tab.keyboard.type("ng?i")
        expect(line).to_have_value("ng?i")
        on_page(tab, "today")
        expect(tab.locator("#editor")).to_be_hidden()
        line.fill("")
        line.evaluate("f=>f.blur()")

        tab.keyboard.press("?")
        expect(tab.locator("#dialog-title")).to_have_text("キーボード操作")
        for text in ("検索・操作を開く", "受信箱へ移動", "今日の入力欄で登録"):
            expect(tab.locator("#fields")).to_contain_text(text)
        fits(tab, "keys-help", shots)


def nothing_while_a_dialog_is_open(ledger, browser, shots):
    with screen(ledger, browser) as tab:
        click(tab, "#create")
        title = tab.locator("#fields [name=title]")
        title.fill("書きかけ")
        # From a control that is not a text field, so only the open dialog stops the keys.
        tab.locator("#editor [data-do=cancel]").first.focus()
        for key in ("g", "i", "n", "?", "Control+k"):
            tab.keyboard.press(key)
        expect(tab.locator("#palette")).to_be_hidden()
        expect(tab.locator("#dialog-title")).to_have_text("仕事を登録")
        expect(title).to_have_value("書きかけ")
        on_page(tab, "today")
        click(tab, "#fields [data-do=discard-entry]")


def narrow(ledger, browser, shots):
    add_tasks(ledger)
    with screen(ledger, browser, width=390) as tab:
        expect(tab.locator("#palette-open")).to_be_hidden()
        palette(tab)
        box = tab.locator("#palette").bounding_box()
        assert box["x"] >= 0 and box["x"] + box["width"] <= 390 and box["y"] + box["height"] <= 880, box
        assert tab.locator("#palette-list").evaluate("d=>d.scrollWidth<=d.clientWidth")
        fits(tab, "palette-narrow", shots)
        tab.keyboard.insert_text("を")
        fits(tab, "palette-narrow-tasks", shots)
        tab.set_viewport_size({"width": 1280, "height": 800})
        fits(tab, "palette-tasks", shots)
        tab.keyboard.press("Escape")


CASES = [palette_navigates, arrows_wrap, task_commands_work_anywhere, work_outside_today_is_found,
         work_of_another_day_is_found, double_click_runs_one_command,
         only_what_the_page_offers, closed_day, escape_restores_focus, composing_enter_runs_nothing,
         single_keys, nothing_while_a_dialog_is_open, narrow]

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=[case.__name__ for case in CASES])
    parser.add_argument("--shots", type=Path)
    args = parser.parse_args()
    if args.shots:
        args.shots.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as playwright:
        browser = chromium(playwright)
        for case in CASES:
            if args.case and case.__name__ not in args.case:
                continue
            with tempfile.TemporaryDirectory(prefix="dayloop-keys-") as root:
                case(Ledger(root, str(args.exe.resolve())), browser, args.shots)
            print("ok", case.__name__)
        browser.close()
