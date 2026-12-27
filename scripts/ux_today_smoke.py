"""Exercise daily one-step actions, undo, browser history and unsaved text. Local synthetic data only."""
import argparse
import tempfile
from datetime import date, datetime, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, click, closing, fill, fits, page, ready, submit

TASKS = ["週次報告を作成する", "契約書の修正案をレビューする", "採用面接の評価を書く", "経費を精算する"]


def add_tasks(ledger):
    for title in TASKS:
        ledger.cli("add", title, "--estimate", "20")


def begin(tab):
    if tab.locator("#editor").is_visible():
        submit(tab)


def row(tab, title):
    return tab.locator(".item.task").filter(has_text=title)


def show_done(tab):
    if not tab.locator("#done-tasks").evaluate("d=>d.open"):
        tab.locator("#done-tasks > summary").click()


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
        row(tab, title).locator("[data-do=reopen]").click()
        ready(tab)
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
        expect(row(tab, title)).to_be_hidden()
        expect(tab.locator("#done-tasks > summary")).to_contain_text("1件")
        show_done(tab)
        click(tab, "#refresh")
        expect(row(tab, title)).to_be_visible()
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
        row(tab, TASKS[0]).locator("[data-do=done]").dblclick(delay=20)
        ready(tab)
        tab.wait_for_timeout(700)
        assert [state(tab, t) for t in TASKS] == ["done"] + ["planned"] * 3

        row(tab, TASKS[3]).locator("[data-do=done]").focus()
        for _ in range(4):
            tab.keyboard.down("Enter")
            tab.wait_for_timeout(120)
        tab.keyboard.up("Enter")
        ready(tab)
        assert [state(tab, t) for t in TASKS].count("done") == 2
        expect(row(tab, TASKS[2]).locator("[data-do=edit-task]")).to_be_focused()
        row(tab, TASKS[3]).locator("[data-do=reopen]").focus()
        tab.keyboard.press("Enter")
        ready(tab)
        assert state(tab, TASKS[3]) == "planned"
        expect(row(tab, TASKS[3]).locator("[data-do=done]")).to_be_focused()

        row(tab, TASKS[3]).locator("[data-do=start]").focus()
        for _ in range(2):
            tab.keyboard.press("Enter")
            ready(tab)
        assert state(tab, TASKS[3]) == "in_progress"
        with closing(tab):
            tab.keyboard.press("Escape")
        tab.locator(".focus [data-do=done]").focus()
        tab.keyboard.press("Enter")
        ready(tab)
        expect(tab.locator(".item.task [data-do=edit-task]:focus")).to_have_count(1)
        click(tab, "#status [data-do=reopen]")
        row(tab, TASKS[2]).locator("[data-do=start]").dblclick(delay=20)
        tab.wait_for_timeout(300)
        ready(tab)
        assert tab.evaluate("data.timing.running?.title") == TASKS[2]


def rows_stay_while_ticking(ledger, browser, shots):
    long = "来期の予算案について各部門の要望を取りまとめて役員会議に向けた説明資料を作成する"
    titles = [TASKS[0], long, *TASKS[1:]]
    for title in titles:
        ledger.cli("add", title, "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        for width in (1280, 900, 390):
            tab.set_viewport_size({"width": width, "height": 800})
            row(tab, titles[0]).evaluate("r=>r.scrollIntoView({block:'center'})")
            spots = {}
            for title in titles:
                box = row(tab, title).locator("[data-do=done]").bounding_box()
                spots[title] = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
            for count, title in enumerate(titles, 1):
                tab.mouse.click(*spots[title])
                ready(tab)
                assert [t for t in titles if state(tab, t) == "done"] == titles[:count], (width, title)
                tab.mouse.click(*spots[title])
                ready(tab)
            expect(tab.locator("#done-tasks")).to_have_count(0)
            fits(tab, f"ticked-{width}", shots)
            page(tab, "wait")
            page(tab, "today")
            expect(tab.locator("#done-tasks > summary")).to_contain_text(f"{len(titles)}件")
            for title in titles:
                show_done(tab)
                row(tab, title).locator("[data-do=reopen]").click()
                ready(tab)
            click(tab, "#refresh")


def one_line_registration(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        line, count = tab.locator("#today-line"), lambda: tab.evaluate("data.tasks.length")
        text = "明日までに見積書を確認する 20分"
        for number in (1, 2):
            line.fill(text)
            line.focus()
            for _ in range(4):
                tab.keyboard.down("Enter")
                tab.wait_for_timeout(100)
            tab.keyboard.up("Enter")
            ready(tab)
            expect(tab.locator("#editor")).to_be_hidden()
            assert count() == number
            expect(line).to_have_value("")
            expect(line).to_be_focused()
        saved = tab.evaluate("data.tasks[0]")
        assert (saved["title"], saved["estimate_min"], saved["state"], saved["due"]) == (
            "見積書を確認する", 20, "planned", str(date.today() + timedelta(days=1)))
        expect(tab.locator("#status")).to_contain_text("20分　明日期限")
        fits(tab, "line-registered", shots)
        click(tab, "#status [data-do=undo-entry]")
        assert count() == 1
        expect(line).to_have_value(text)

        for unsure in ("明日午前中に契約書を確認する 20分", "田中さんに図面を依頼した。明日15時に確認", "あ" * 251):
            line.fill(unsure)
            tab.wait_for_timeout(700)
            click(tab, "[data-do=register-line]")
            expect(tab.locator("#editor")).to_be_visible()
            click(tab, "#fields [data-do=discard-entry]")
            expect(tab.locator("#editor")).to_be_hidden()
        assert count() == 1


def lose_replies(tab, action, times):
    """The server handles the request, then the browser never hears back."""
    lost = []

    def lose(route):
        if route.request.method == "POST" and route.request.post_data_json["action"] == action and len(lost) < times:
            lost.append(route.fetch().status)
            return route.abort()
        route.fallback()

    tab.route("**/api", lose)
    return lost


def registration_survives_lost_replies(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        line, count = tab.locator("#today-line"), lambda: tab.evaluate("data.tasks.length")
        status = tab.locator("#status")
        lost = lose_replies(tab, "work_entry", 1)
        line.fill("一度だけ途切れる登録 10分")
        click(tab, "[data-do=register-line]")
        expect(status).to_contain_text("登録しました")
        assert lost == [200] and count() == 1

        lost = lose_replies(tab, "work_entry", 2)
        line.fill("日報を書く 10分")
        click(tab, "[data-do=register-line]")
        expect(status).to_contain_text("保存結果を確認できません")
        expect(line).to_have_value("日報を書く 10分")
        assert lost == [200, 200]
        # Changing the draft cannot rewrite what is already saved.
        click(tab, "[data-do=preview-entry]")
        tab.locator("#fields [name=min]").fill("30")
        click(tab, "#submit")
        expect(tab.locator("#warning, #status").filter(has_text="登録済みです").first).to_be_visible()
        click(tab, "#fields [data-do=discard-entry]")
        click(tab, "#refresh")
        assert count() == 2
        line.fill("")
        # The same words typed again are a new task, not the old receipt.
        line.fill("日報を書く 10分")
        line.press("Enter")
        ready(tab)
        assert count() == 3

        lost = lose_replies(tab, "undo_entry", 1)
        click(tab, "#status [data-do=undo-entry]")
        expect(status).to_have_text("登録を取り消しました")
        assert lost == [200] and count() == 2
        expect(line).to_have_value("日報を書く 10分")


def undo_refuses_used_tasks(ledger, browser, shots):
    refuse = "id=>api('undo_entry',{op_id:id}).then(()=>'',error=>error.message)"
    with ledger.screen(browser) as tab:
        begin(tab)
        line = tab.locator("#today-line")
        receipts = {}
        for title in ("開始する仕事", "先行する仕事", "後の仕事"):
            line.fill(title + " 10分")
            line.press("Enter")
            ready(tab)
            receipts[title] = tab.locator("#status [data-do=undo-entry]").get_attribute("data-id")
        row(tab, "開始する仕事").locator("[data-do=start]").click()
        ready(tab)
        # Neither task row changes here: only the dependency record names them.
        tab.evaluate("""()=>{
          const id=title=>data.tasks.find(t=>t.title===title).id;
          return api('work_dependency',{task_id:id('後の仕事'),predecessor_ids:[id('先行する仕事')],continuous:false,
            expected_revision:0,evidence:'順番を確認',confirmed:true,op_id:'dependency-test'});
        }""")
        for title, receipt in receipts.items():
            assert "取り消せません" in tab.evaluate(refuse, receipt), title
        assert "取り消せる登録がありません" in tab.evaluate(refuse, "dependency-test")
        click(tab, "#refresh")
        assert tab.evaluate("data.tasks.length") == 3


def typing_continues_while_saving(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        line = tab.locator("#today-line")
        for delay in (15, 60, 120):
            line.fill(f"先の仕事{delay} 10分")
            line.press("Enter")
            tab.keyboard.type("abcdefghij", delay=delay)
            ready(tab)
            expect(line).to_have_value("abcdefghij")
            expect(line).to_be_focused()
        assert tab.evaluate("data.tasks.length") == 3

        # A refresh that lands during a Japanese conversion must wait for it.
        line.fill("")
        line.focus()
        ime = tab.context.new_cdp_session(tab)
        ime.send("Input.imeSetComposition", {"text": "しりょう", "selectionStart": 4, "selectionEnd": 4})
        tab.evaluate("()=>{window.field=document.getElementById('today-line');window.done=false;refresh().then(()=>{window.done=true;});}")
        tab.wait_for_timeout(500)
        assert tab.evaluate("!window.done&&window.field.isConnected")
        ime.send("Input.insertText", {"text": "資料"})
        tab.wait_for_function("() => window.done")
        expect(line).to_have_value("資料")
        expect(line).to_be_focused()


def second_click_hits_nothing(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        tab.set_viewport_size({"width": 1280, "height": 800})
        line = tab.locator("#today-line")

        def twice(target):
            box = target.bounding_box()
            spot = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
            tab.mouse.click(*spot)
            tab.wait_for_timeout(200)
            tab.mouse.click(*spot)
            ready(tab)
            tab.wait_for_timeout(200)
            expect(tab.locator("#editor")).to_be_hidden()
            return spot

        line.fill("最初の仕事 10分")
        twice(tab.locator("[data-do=register-line]"))
        assert tab.evaluate("data.tasks.length") == 1
        tab.set_viewport_size({"width": 390, "height": 800})
        for number in range(6):
            line.fill(f"既存の仕事{number} 10分")
            line.press("Enter")
            ready(tab)
        undo = tab.locator("#status [data-do=undo-entry]")
        # Put a start button exactly under the undo button.
        tab.evaluate("""()=>{
          const at=document.querySelector('#status [data-do=undo-entry]').getBoundingClientRect();
          const start=document.querySelectorAll('.item.task [data-do=start]')[2].getBoundingClientRect();
          scrollBy({top:start.top+start.height/2-at.top-at.height/2,behavior:'instant'});
        }""")
        x, y = twice(undo)
        assert tab.evaluate("data.tasks.length") == 6
        assert tab.evaluate("data.tasks.every(t=>t.state==='planned')")


def running_task_has_one_clock(ledger, browser, shots):
    add_tasks(ledger)
    with ledger.screen(browser) as tab:
        begin(tab)
        row(tab, TASKS[0]).locator("[data-do=start]").click()
        ready(tab)
        expect(tab.locator(".focus h2")).to_have_text(TASKS[0])
        expect(tab.locator("#body [data-do=timing-pause]")).to_have_count(1)
        running = row(tab, TASKS[0])
        expect(running).to_contain_text("進行中")
        expect(running.locator("[data-do=timing-pause]")).to_have_count(0)
        click(tab, ".focus [data-do=timing-pause]")
        expect(tab.locator("#body [data-do=timing-start]")).to_have_count(1)
        # A second started task is not in the card, so its row keeps the control.
        row(tab, TASKS[2]).locator("[data-do=start]").click()
        ready(tab)
        for title in (TASKS[0], TASKS[2]):
            in_card = tab.locator(".focus h2").inner_text() == title
            expect(row(tab, title).locator("[data-do^=timing-]")).to_have_count(0 if in_card else 1)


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
        side = tab.locator("#wait-panel")
        expect(side).to_contain_text("1件は「今日のタスク」の行に表示")
        expect(side).not_to_contain_text("田中さん")
        blocked.locator("[data-do=promise]").click()
        ready(tab)
        expect(tab.locator("#editor")).to_contain_text("数値の確認")
        tab.keyboard.press("Escape")
        ledger.cli("wait", "構成図", "--who", "佐藤さん", "--check", "明日15時")
        click(tab, "#refresh")
        expect(side.locator(".item")).to_have_count(1)
        expect(side).to_contain_text("佐藤さん")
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


def tasks_come_early(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        tab.set_viewport_size({"width": 1280, "height": 800})
        for title in ("提案書を作成して提出", "見積書を確認する"):
            box = row(tab, title).bounding_box()
            assert box["y"] + box["height"] <= 800, (title, box)
        focus = tab.locator(".focus").bounding_box()
        for button in tab.locator(".focus button").all():
            box = button.bounding_box()
            assert box["y"] >= focus["y"] and box["y"] + box["height"] <= focus["y"] + focus["height"], box
        fits(tab, "today-demo", shots)


def compact_guidance(ledger, browser, shots):
    title = "来期の予算案について各部門の要望を取りまとめて役員会議に向けた説明資料を作成する"
    ledger.cli("add", title, "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        row(tab, title).locator("[data-do=start]").click()
        ready(tab)
        for width in (731, 921, 1000, 1120, 1121, 1280):
            tab.set_viewport_size({"width": width, "height": 800})
            card = tab.locator(".focus")
            heading, box = card.locator("h2").bounding_box(), card.bounding_box()
            assert heading["height"] <= 140 and box["height"] <= 330, (width, heading, box)
            fits(tab, f"guidance-{width}", shots)


def folded_panels_report_trouble(ledger, browser, shots):
    ledger.cli("wait", "構成図", "--who", "佐藤さん", "--check", "明日15時")
    with ledger.screen(browser, width=390) as tab:
        begin(tab)
        # Change only what the page receives, so each trouble can be shown on its own.
        tab.evaluate("""()=>{ const real=api; window.fake=()=>{};
          api=async(...a)=>{ const d=await real(...a); if(d.tasks) fake(d); return d; }; }""")
        toggle = tab.locator("#wait-panel .fold-toggle")
        toggle.click()
        toggle.click()
        expect(tab.locator("#wait-panel .fold-body")).to_be_hidden()
        tab.evaluate("""()=>{ fake=d=>{ d.commitments[0].next_check='2020-01-01T00:00:00Z';
          d.calendar.status='failed'; d.source_sync=[{source:'outlook',status:'failed',at:d.now}]; }; }""")
        click(tab, "#refresh")
        for name, brief in (("wait", "確認時刻 1件"), ("calendar", "失敗"), ("inbox", "取込を確認")):
            expect(tab.locator(f"#{name}-panel .fold-toggle")).to_contain_text(brief)
            expect(tab.locator(f"#{name}-panel .fold-body")).to_be_visible()
        toggle.click()
        click(tab, "#refresh")
        expect(tab.locator("#wait-panel .fold-body")).to_be_hidden()


def narrow_panels_fold(ledger, browser, shots):
    with ledger.screen(browser, "demo", width=390) as tab:
        ledger.attach_demo()
        folded = tab.evaluate("document.documentElement.scrollHeight")
        text = row(tab, "見積書を確認する").locator(".title").bounding_box()
        assert text["width"] > 270, text
        fits(tab, "today-folded", shots)
        for name, brief in (("progress", "空き 105分"), ("wait", "ほかになし"), ("calendar", "予定 1件"), ("inbox", "候補 1件")):
            panel = tab.locator(f"#{name}-panel")
            toggle = panel.locator(".fold-toggle")
            expect(toggle).to_contain_text(brief)
            expect(panel.locator(".fold-body")).to_be_hidden()
            toggle.focus()
            tab.keyboard.press("Enter")
            expect(toggle).to_have_attribute("aria-expanded", "true")
            expect(panel.locator(".fold-body")).to_be_visible()
        fits(tab, "today-unfolded", shots)
        opened = tab.evaluate("document.documentElement.scrollHeight")
        print("narrow height", folded, "->", opened)
        assert folded < opened - 400
        click(tab, "#refresh")
        expect(tab.locator("#calendar-panel .fold-body")).to_be_visible()
        tab.locator("#calendar-panel .fold-toggle").click()
        expect(tab.locator("#calendar-panel .fold-body")).to_be_hidden()
        tab.set_viewport_size({"width": 1280, "height": 800})
        expect(tab.locator("#calendar-panel .fold-body")).to_be_visible()
        expect(tab.locator("#calendar-panel .fold-toggle")).to_be_hidden()
        tab.set_viewport_size({"width": 390, "height": 844})
        ledger.cli("add", "見積の大きい仕事", "--estimate", "480")
        tab.reload(wait_until="networkidle")
        expect(tab.locator("#progress-panel .fold-toggle")).to_contain_text("要調整")
        expect(tab.locator("#progress-panel .fold-body")).to_be_visible()


def refresh_keeps_an_opened_panel(ledger, browser, shots):
    ledger.cli("add", "見積書を確認する", "--estimate", "20")
    with ledger.screen(browser, width=390) as tab:
        begin(tab)
        tab.clock.install()
        tab.reload(wait_until="networkidle")
        toggle = tab.locator("#wait-panel .fold-toggle")
        toggle.click()
        ledger.cli("wait", "構成図", "--who", "佐藤さん", "--check", "明日15時")
        tab.clock.run_for(31000)
        expect(tab.locator("#wait-panel .fold-body")).to_contain_text("佐藤さん")
        expect(toggle).to_be_focused()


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
        tab.locator(".focus [data-do=done]").click()
        ready(tab)
        expect(tab.locator("#status [data-do=reopen]")).to_be_visible()
        toast = tab.locator("#status").bounding_box()
        assert toast["width"] > 300 and toast["x"] >= 0 and toast["x"] + toast["width"] <= 390, toast
        fits(tab, "today-narrow", shots)


CASES = [one_step_and_undo, repeated_click_and_keyboard, rows_stay_while_ticking,
         one_line_registration, registration_survives_lost_replies, undo_refuses_used_tasks,
         typing_continues_while_saving, second_click_hits_nothing, running_task_has_one_clock, blocked_tasks_have_no_shortcut,
         one_place_for_a_submission, tasks_come_early, compact_guidance,
         folded_panels_report_trouble, narrow_panels_fold, refresh_keeps_an_opened_panel, menu_groups, history_and_reload, unsaved_text, narrow]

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
