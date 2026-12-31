"""Exercise the day rail, the time strip, the quiet first screen and the demo guide. Local synthetic data only."""
import argparse
import json
import tempfile
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, chromium, click, fill, fits, late_close, page, ready, submit


def begin(tab):
    if tab.locator("#editor").is_visible():
        submit(tab)


def step(tab, name):
    return tab.locator(f".rail [data-phase={name}]")


def current(tab):
    return tab.locator(".rail [aria-current=step]").get_attribute("data-phase")


def share(mark, prop="left"):
    return float(mark.evaluate(f"x=>x.style.{prop}").rstrip("%"))


def console_errors(tab):
    found = []
    tab.on("console", lambda message: found.append(message.text) if message.type == "error" else None)
    return found


def rail_follows_the_day(ledger, browser, shots):
    for title in ("週次報告を作成する", "経費を精算する"):
        ledger.cli("add", title, "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        evening = tab.evaluate("data.brief.period") == "evening"
        expect(tab.locator(".rail .phase")).to_have_count(3)
        assert current(tab) == ("close" if evening else "plan")
        expect(step(tab, "plan")).to_contain_text("計画は未確定")
        expect(step(tab, "work").locator(".progress")).to_contain_text("0 / 2")
        expect(step(tab, "close")).to_contain_text("未確定 2件")
        fits(tab, "flow-plan", shots)

        click(tab, "#body [data-do=preview-day]")
        expect(tab.locator("#dialog-title")).to_have_text("今日の仮計画")
        tab.keyboard.press("Escape")
        click(tab, "#body [data-do=plan]")
        submit(tab)
        expect(step(tab, "plan")).to_have_attribute("data-state", "done")
        expect(step(tab, "plan")).to_contain_text("計画確定")
        expect(tab.locator("#body [data-do=plan]")).to_have_count(0)
        assert current(tab) == ("close" if evening else "work")

        for _ in range(2):
            tab.locator(".item.task [data-do=done]").first.click()
            ready(tab)
        expect(step(tab, "work")).to_have_attribute("data-state", "done")
        expect(step(tab, "work").locator(".progress")).to_contain_text("2 / 2")
        assert current(tab) == "close"
        expect(step(tab, "close")).to_contain_text("日誌を保存できます")

        click(tab, "#body [data-do=closure]")
        expect(tab.locator("#dialog-title")).to_contain_text("記録を確定")
        submit(tab)
        assert tab.evaluate("!!data.day.closed_at")
        expect(tab.locator(".rail [data-state=done]")).to_have_count(3)
        expect(tab.locator(".rail [aria-current]")).to_have_count(0)
        expect(step(tab, "close")).to_contain_text("日誌を保存")
        expect(tab.locator("#body [data-do=closure]")).to_have_count(0)
        expect(tab.locator("#body [data-do=preview-day]")).to_have_count(0)
        fits(tab, "flow-closed", shots)


def afternoon_rail(ledger, browser, shots):
    # The demo clock stands at 15:00, so these steps do not depend on when the test runs.
    with ledger.screen(browser, "demo") as tab:
        assert tab.evaluate("data.brief.period") == "daytime"
        assert current(tab) == "plan"
        click(tab, "#body [data-do=plan]")
        submit(tab)
        assert current(tab) == "work"
        expect(tab.locator(".rail [aria-current]")).to_have_count(1)


def empty_day_keeps_a_current_step(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        click(tab, "#body [data-do=plan]")
        submit(tab)
        expect(step(tab, "plan")).to_have_attribute("data-state", "done")
        expect(tab.locator(".rail [aria-current]")).to_have_count(1)
        assert current(tab) == ("close" if tab.evaluate("data.brief.period") == "evening" else "work")


def closing_counts_down(ledger, browser, shots):
    for title in ("週次報告を作成する", "経費を精算する"):
        ledger.cli("add", title, "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        click(tab, "#body [data-do=closure]")
        expect(tab.locator("#fields .closing-step")).to_have_text("終業前の確認 ・ 残り 2件")
        for _ in range(2):  # the reply draft calls this hook to draw the question again
            tab.evaluate("document.getElementById('task-action').reopen()")
            expect(tab.locator("#fields .closing-step")).to_have_text("終業前の確認 ・ 残り 2件")
        tab.locator("#task-action").select_option("set_not_done")
        fill(tab, reason="資料が届かなかった")
        click(tab, "#submit")
        expect(tab.locator("#fields .closing-step")).to_have_text("終業前の確認 ・ 残り 1件")
        fits(tab, "flow-closing", shots)
        tab.locator("#task-action").select_option("finish_task")
        click(tab, "#submit")
        expect(tab.locator("#dialog-title")).to_contain_text("記録を確定")
        expect(tab.locator("#fields .closing-step")).to_have_count(0)


def closing_goes_on_after_a_promise(ledger, browser, shots):
    ledger.cli("add", "週次報告を作成する", "--estimate", "20")
    now = datetime.now(timezone.utc)
    ledger.cli("commitment", "register", "--json", json.dumps(dict(
        counterparty="仕入先", request="納期を確認", evidence="メールで依頼", source="fixture", source_ref="ask",
        next_check=(now + timedelta(hours=1)).isoformat(), op_id="closing-ask"), ensure_ascii=False))
    asked, = json.loads(ledger.cli("commitment", "list"))["commitments"]
    ledger.cli("commitment", "ingest", "--json", json.dumps(dict(
        source="fixture", external_id="answer", kind="reply", occurred_at=now.isoformat(),
        commitment_id=asked["id"], evidence="金曜に届きます"), ensure_ascii=False))
    with ledger.screen(browser) as tab:
        begin(tab)
        click(tab, "#body [data-do=closure]")
        left = tab.locator("#fields .closing-step")
        expect(left).to_have_text("終業前の確認 ・ 残り 2件")
        tab.locator("#task-action").select_option("finish_task")
        click(tab, "#submit")
        expect(left).to_have_text("終業前の確認 ・ 残り 1件")
        tab.locator("#fields [name=choice]").select_option("apply")
        click(tab, "#submit")
        # Taking the reply leaves the promise itself to be settled.
        expect(tab.locator("#decision")).to_be_visible()
        expect(left).to_have_text("終業前の確認 ・ 残り 1件")
        tab.locator("#decision").select_option("settle")
        fill(tab, evidence="返答を読んだ")
        click(tab, "#submit")
        expect(tab.locator("#dialog-title")).to_contain_text("記録を確定")


def time_strip(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        errors = console_errors(tab)
        tab.reload(wait_until="networkidle")
        strip = tab.locator("#progress-panel .timeline")
        assert (strip.get_attribute("data-from"), strip.get_attribute("data-to")) == ("540", "1080")
        now = strip.locator(".now")
        expect(now).to_have_text("15:00")
        assert abs(share(now) - 66.67) < 0.1, share(now)
        meeting = strip.locator(".seg.meeting")
        assert "プロジェクト定例" in meeting.get_attribute("title")
        assert abs(share(meeting) - 77.78) < 0.1 and abs(share(meeting, "width") - 5.56) < 0.1
        held = strip.locator(".seg.hold")
        assert "提案書を作成して提出" in held.get_attribute("title")
        assert abs(share(held) - 69.44) < 0.1 and abs(share(held, "width") - 8.33) < 0.1
        assert abs(share(strip.locator(".due")) - 88.89) < 0.1
        past = strip.locator(".seg.past").bounding_box()
        lane = strip.locator(".lane").bounding_box()
        assert abs(past["x"] - lane["x"]) < 1 and abs(past["width"] - lane["width"] * 2 / 3) < 2, (past, lane)
        expect(strip).to_have_attribute("aria-label", "今日の時間割　09:00〜18:00、現在 15:00")
        assert [mark.get_attribute("aria-label") for mark in strip.get_by_role("button").all()] == [
            "15:15〜16:00　提案書を作成して提出（仮確保）", "16:00〜16:30　プロジェクト定例（予定）", "17:00　提出期限　A社 / 提案書"]
        expect(tab.locator("#progress-panel .legend")).to_have_text("仮確保予定提出期限")
        expect(tab.locator("#progress-panel .fold-toggle")).to_contain_text("空き 105分")
        fits(tab, "flow-strip", shots)

        tab.set_viewport_size({"width": 390, "height": 800})
        expect(strip).to_be_hidden()
        tab.locator("#progress-panel .fold-toggle").click()
        expect(strip).to_be_visible()
        box, lane = strip.locator(".seg.meeting").bounding_box(), strip.locator(".lane").bounding_box()
        assert box["width"] > 8 and lane["x"] <= box["x"] and box["x"] + box["width"] <= lane["x"] + lane["width"], (box, lane)
        fits(tab, "flow-strip-narrow", shots)
        assert not errors, errors


def strip_opens_what_it_shows(ledger, browser, shots):
    opened = {".seg.meeting": "勤務枠と予定を確認", ".seg.hold": "提案書を作成して提出", ".due": "提出の約束を編集"}
    with ledger.screen(browser, "demo") as tab:
        strip = tab.locator("#progress-panel .timeline")
        for mark, title in opened.items():
            strip.locator(mark).click()
            expect(tab.locator("#dialog-title")).to_have_text(title)
            tab.keyboard.press("Escape")
            expect(tab.locator("#editor")).to_be_hidden()
            expect(strip.locator(mark)).to_be_focused()
        tab.keyboard.press("Enter")
        expect(tab.locator("#dialog-title")).to_have_text("提出の約束を編集")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        panel = tab.locator("#calendar-panel [data-do=calendar]")
        panel.click()
        expect(tab.locator("#dialog-title")).to_have_text("勤務枠と予定を確認")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        expect(panel).to_be_focused()

        # The close event can arrive after the person has moved on. Focus stays where they went.
        with late_close(tab):
            strip.locator(".due").click()
            expect(tab.locator("#dialog-title")).to_have_text("提出の約束を編集")
            tab.keyboard.press("Escape")
            expect(tab.locator("#editor")).to_be_hidden()
            panel.focus()
        expect(panel).to_be_focused()

        tab.set_viewport_size({"width": 390, "height": 800})
        tab.locator("#progress-panel .fold-toggle").click()
        # A narrow mark is wider to press than it looks, but never at a neighbour's expense.
        for offset, title in ((lambda box: box["width"] + 5, "勤務枠と予定を確認"), (lambda box: -5, "提案書を作成して提出")):
            meeting = strip.locator(".seg.meeting").bounding_box()
            assert meeting["width"] < 24, meeting
            tab.mouse.click(meeting["x"] + offset(meeting), meeting["y"] + meeting["height"] / 2)
            expect(tab.locator("#editor")).to_be_visible()
            expect(tab.locator("#dialog-title")).to_have_text(title)
            tab.keyboard.press("Escape")
            expect(tab.locator("#editor")).to_be_hidden()


def focus_returns_after_the_allocation(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        opener = tab.locator("#progress-panel .row [data-do=replan]")
        for key in ("Enter", None):
            opener.focus()
            tab.keyboard.press(key) if key else opener.click()
            expect(tab.locator("#dialog-title")).to_have_text("残り時間の使い方")
            ready(tab)
            tab.keyboard.press("Escape")
            expect(tab.locator("#editor")).to_be_hidden()
            expect(opener).to_be_focused()

        # The same after an estimate was saved on the way.
        ledger.attach_demo()
        ledger.cli("add", "見積のない仕事")
        opener.click()
        click(tab, "#fields [data-do=estimate]")
        fill(tab, minutes=25)
        click(tab, "#submit")
        expect(tab.locator("#dialog-title")).to_have_text("残り時間の使い方")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        expect(opener).to_be_focused()


def near_deadlines_can_each_be_pressed(ledger, browser, shots):
    def draw(tab, *minutes):
        """Put the demo's deadline on the strip at each of these minutes of the day. Returns the marks."""
        tab.evaluate("""minutes => {
            const day = new Date(data.date + 'T00:00').getTime(), known = data.capacity.deadlines[0];
            window.known ??= known;
            data.capacity.deadlines = minutes.map((m, n) => ({...window.known, artifact: '資料' + n, deadline: new Date(day + m * 60000).toISOString()}));
            document.querySelector('.timeline').outerHTML = dayTimeline().split('<p class="legend"')[0];
            placeTimeline();
        }""", minutes)
        return tab.locator(".timeline .due")

    def pressed(tab, mark, offset):
        box = mark.bounding_box()
        return tab.evaluate("([x,y]) => [...document.querySelectorAll('.timeline .due')].indexOf(document.elementFromPoint(x,y).closest('.due'))",
                            [box["x"] + box["width"] / 2 + offset, box["y"] + 9])

    with ledger.screen(browser, "demo") as tab:
        per_minute = tab.locator(".timeline").bounding_box()["width"] / 540
        # 16 px apart. Each triangle is 10 px wide, and all of it opens its own deadline.
        marks = draw(tab, 900, 900 + round(16 / per_minute))
        for n in (0, 1):
            assert [pressed(tab, marks.nth(n), x) for x in (-4, 0, 4)] == [n] * 3, n
            expect(marks.nth(n)).to_have_attribute("data-do", "delivery")

        # A few px apart the triangles cover each other, so either one names both and opens the whole allocation.
        marks = draw(tab, 900 + round(5 / per_minute), 900)
        for n in (0, 1):
            expect(marks.nth(n)).to_have_attribute("data-do", "replan")
            for name in ("資料0", "資料1"):
                assert name in marks.nth(n).get_attribute("title")
        expect(tab.locator(".timeline .due[tabindex='0']")).to_have_count(1)
        # With more room on the strip they come apart again when the window changes, and join again with less.
        for width, size, stops, opens in (("3000px", 1300, 2, "delivery"), ("", 1280, 1, "replan"), ("3000px", 1300, 2, "delivery")):
            tab.evaluate("width => { document.querySelector('.timeline').style.width = width; }", width)
            tab.set_viewport_size({"width": size, "height": 880})
            expect(tab.locator(".timeline .due[tabindex='0']")).to_have_count(stops)
            expect(marks.nth(1)).to_have_attribute("data-do", opens)
        for n in (0, 1):
            expect(marks.nth(n)).to_have_attribute("data-do", "delivery")

        tab.set_viewport_size({"width": 1280, "height": 880})
        draw(tab, 900 + round(5 / per_minute), 900).nth(1).click()
        expect(tab.locator("#dialog-title")).to_have_text("残り時間の使い方")


def strip_clips_other_days(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        drawn = tab.evaluate("""() => {
          const day = new Date(data.date + 'T00:00'), at = hours => new Date(day.getTime() + hours * 3600000).toISOString();
          data.events = [{start: at(-2), end: at(26), subject: '終日研修'}];
          data.capacity.deadlines = [{deadline: at(19), recipient: 'B社', artifact: '見積書'}, {deadline: at(20), recipient: 'D社', artifact: '契約書'}, {deadline: at(41), recipient: 'C社', artifact: '報告'}];
          const box = document.createElement('div');
          box.innerHTML = dayTimeline();
          const training = [...box.querySelectorAll('.seg.meeting')].find(seg => seg.title.includes('終日研修'));
          const due = [...box.querySelectorAll('.timeline .due')];
          return {span: [training.dataset.from, training.dataset.to], due: due.map(d => [d.dataset.at, d.title, d.dataset.do]),
            label: training.getAttribute('aria-label')};
        }""")
        assert drawn["span"] == ["540", "1080"], drawn
        assert drawn["due"] == [["1080", "19:00　提出期限　B社 / 見積書、20:00　提出期限　D社 / 契約書", "replan"]], drawn
        assert drawn["label"] == "09:00〜18:00　終日研修（予定）", drawn


def day_off_has_no_strip(ledger, browser, shots):
    ledger.cli("add", "経費を精算する", "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        expect(tab.locator("#progress-panel .timeline")).to_be_visible()
        click(tab, "#calendar-panel [data-do=calendar]")
        tab.locator("#fields [name=off]").check()
        submit(tab)
        expect(tab.locator("#progress-panel .timeline")).to_have_count(0)
        expect(tab.locator("#progress-panel .fold-toggle")).to_contain_text("休業日")


def blank_ledger_is_quiet(ledger, browser, shots):
    with ledger.screen(browser) as tab:
        begin(tab)
        expect(tab.locator(".first-entry")).to_be_visible()
        expect(tab.locator(".rail")).to_be_visible()
        expect(tab.locator("#progress-panel .timeline")).to_be_visible()
        expect(tab.locator("#calendar-panel")).to_be_visible()
        expect(tab.locator("#wait-panel, #inbox-panel")).to_have_count(0)
        expect(tab.locator("#body h2").filter(has_text="今日のタスク")).to_have_count(0)
        expect(tab.locator("#body")).not_to_contain_text("提出の約束")
        fits(tab, "flow-blank", shots)

        tab.locator("#today-line").fill("見積書を確認する 20分")
        tab.keyboard.press("Enter")
        ready(tab)
        expect(tab.locator(".item.task")).to_contain_text("見積書を確認する")
        expect(tab.locator("#wait-panel, #inbox-panel")).to_have_count(2)
        expect(tab.locator("#body")).to_contain_text("提出の約束")


def planned_ahead_is_not_blank(ledger, browser, shots):
    ledger.cli("add", "来週の準備", "--date", (date.today() + timedelta(days=1)).isoformat())
    with ledger.screen(browser) as tab:
        begin(tab)
        expect(tab.locator(".first-entry")).to_be_visible()
        expect(tab.locator("#wait-panel, #inbox-panel")).to_have_count(2)
        expect(tab.locator("#body h2").filter(has_text="今日のタスク")).to_have_count(1)


def waiting_alone_shows_its_panel(ledger, browser, shots):
    ledger.cli("wait", "構成図", "--who", "佐藤さん", "--check", "明日15時")
    with ledger.screen(browser) as tab:
        begin(tab)
        expect(tab.locator("#wait-panel")).to_contain_text("佐藤さん")
        expect(tab.locator("#body h2").filter(has_text="今日のタスク")).to_have_count(1)


def demo_guide_ticks(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        guide = tab.locator(".demo-guide")
        expect(guide).to_contain_text("デモモード")
        expect(guide.locator("li")).to_have_count(3)
        expect(guide.locator("li.done")).to_have_count(0)
        page(tab, "inbox")
        click(tab, "#body [data-do=reject]")
        submit(tab)
        page(tab, "today")
        expect(guide.locator("li.done")).to_have_count(1)
        expect(guide.locator("li.done")).to_contain_text("急な依頼")


CASES = [rail_follows_the_day, afternoon_rail, empty_day_keeps_a_current_step, closing_counts_down, closing_goes_on_after_a_promise, time_strip,
         strip_opens_what_it_shows, focus_returns_after_the_allocation, near_deadlines_can_each_be_pressed, strip_clips_other_days, day_off_has_no_strip, blank_ledger_is_quiet, planned_ahead_is_not_blank,
         waiting_alone_shows_its_panel, demo_guide_ticks]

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
            with tempfile.TemporaryDirectory(prefix="dayloop-flow-") as root:
                case(Ledger(root, str(args.exe.resolve())), browser, args.shots)
            print("ok", case.__name__)
        browser.close()
