"""Exercise the day rail, the time strip, the quiet first screen and the demo guide. Local synthetic data only."""
import argparse
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, click, fill, fits, page, ready, submit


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


def closing_counts_down(ledger, browser, shots):
    for title in ("週次報告を作成する", "経費を精算する"):
        ledger.cli("add", title, "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        click(tab, "#body [data-do=closure]")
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
        expect(strip).to_have_attribute("aria-label", "今日の時間割　09:00〜18:00、現在 15:00、15:15〜16:00 仮確保 提案書を作成して提出、"
                                        "16:00〜16:30 予定 プロジェクト定例、17:00 提出期限 A社 / 提案書")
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


CASES = [rail_follows_the_day, closing_counts_down, time_strip, day_off_has_no_strip, blank_ledger_is_quiet,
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
        browser = playwright.chromium.launch()
        for case in CASES:
            if args.case and case.__name__ not in args.case:
                continue
            with tempfile.TemporaryDirectory(prefix="dayloop-flow-") as root:
                case(Ledger(root, str(args.exe.resolve())), browser, args.shots)
            print("ok", case.__name__)
        browser.close()
