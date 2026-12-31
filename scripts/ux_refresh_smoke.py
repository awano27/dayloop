"""Exercise the refresh every 30 s and the first load when a read gets no answer. Loopback and fake data only."""
import argparse
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, chromium, click, page
from ux_today_smoke import begin, row

ENDED = "接続が終了しました。Dayloopを開き直してください。"
TICK = 30000


def meet(tab, action, which=lambda n: True, answer=None):
    """Keep requests from the server: those for `action`, or for every action when it is None, that `which` picks by count.

    Without an answer the request fails before it leaves the browser, as when Windows refuses the connection.
    Returns the actions asked for so far and the call that lets every request through again.
    """
    seen = []

    def handle(route):
        asked = route.request.post_data_json["action"]
        if action in (None, asked):
            seen.append(asked)
            if which(len(seen)):
                return route.fulfill(json=answer) if answer else route.abort("connectionfailed")
        route.fallback()

    tab.route("**/api", handle)
    return seen, lambda: tab.unroute("**/api", handle)


def hold(tab, action):
    """Keep the first request for `action` waiting and fail the later ones.

    Returns the list that gets the waiting request and the call that lets every request through again.
    """
    waiting = []

    def handle(route):
        if route.request.post_data_json["action"] != action:
            return route.fallback()
        if waiting:
            return route.abort("connectionfailed")
        waiting.append(route)

    tab.route("**/api", handle)
    return waiting, lambda: tab.unroute("**/api", handle)


@contextmanager
def screen(ledger, browser, paused=True):
    ledger.cli("add", "見積書を確認する", "--estimate", "20")
    with ledger.screen(browser) as tab:
        begin(tab)
        if paused:
            # An installed clock still runs with real time. Paused before the load, it moves only with run(),
            # and the page refreshes exactly every 30 s of it. pause_at refuses a time that has passed,
            # so it gets 10 s of slack for a slow machine.
            now = time.time()
            tab.clock.install(time=now)
            tab.clock.pause_at(now + 10)
            tab.reload(wait_until="networkidle")
        yield tab


def until(tab, done, what):
    """Let Playwright handle requests until `done` holds. A paused clock stands still meanwhile."""
    for _ in range(240):
        if done():
            return
        tab.wait_for_timeout(25)
    raise AssertionError(f"{what} did not come")


def through(tab):
    until(tab, lambda: not tab.evaluate("refreshing"), "the end of the page's refresh")


def run(tab, ms):
    """Move the page's clock on, then wait until the page is through a refresh that this began."""
    tab.clock.run_for(ms)
    through(tab)


def written(tab):
    """Record every text put into the notice from now on, also one taken away at once. Returns the call that reads them."""
    tab.evaluate("""() => {
        window.written = [];
        new MutationObserver(records => records.forEach(record => record.addedNodes.forEach(node => written.push(node.textContent))))
            .observe(document.getElementById('status'), {childList: true});
    }""")
    return lambda: tab.evaluate("written")


def up(tab, text):
    expect(tab.locator("#status")).to_be_visible()
    expect(tab.locator("#status")).to_have_text(text)


def a_lost_refresh_is_sent_again(ledger, browser):
    with screen(ledger, browser) as tab:
        polls, release = meet(tab, "snapshot", lambda n: n == 1)
        notices = written(tab)
        ledger.cli("add", "あとから入った仕事", "--estimate", "10")
        run(tab, TICK)
        expect(row(tab, "あとから入った仕事")).to_be_visible()
        assert polls == ["snapshot"] * 2, polls
        ledger.cli("add", "その次に入った仕事", "--estimate", "10")
        run(tab, TICK)
        expect(row(tab, "その次に入った仕事")).to_be_visible()
        assert notices() == [], notices()
        release()


def a_server_that_stopped_is_reported_until_it_answers(ledger, browser):
    with screen(ledger, browser) as tab:
        polls, release = meet(tab, "snapshot")
        run(tab, TICK)
        up(tab, ENDED)
        assert polls == ["snapshot"] * 2, polls
        # Other notices leave after 9 s. This one stays, also through the next refresh that fails.
        run(tab, 20000)
        up(tab, ENDED)
        run(tab, 10000)
        assert polls == ["snapshot"] * 4, polls
        up(tab, ENDED)
        ledger.cli("add", "あとから入った仕事", "--estimate", "10")
        release()
        run(tab, TICK)
        expect(row(tab, "あとから入った仕事")).to_be_visible()
        expect(tab.locator("#status")).to_be_hidden()


def the_notice_comes_back_after_another_one(ledger, browser):
    with screen(ledger, browser) as tab:
        status = tab.locator("#status")
        sent, release = meet(tab, None)
        run(tab, TICK)
        up(tab, ENDED)
        click(tab, ".item.task [data-do=done]")
        expect(status).to_be_visible()
        expect(status).not_to_have_text(ENDED)
        # No refresh is due in these 9 s. The notice comes back by itself when the other one leaves.
        run(tab, 9000)
        up(tab, ENDED)
        assert sent == ["snapshot", "snapshot", "finish_task"], sent
        run(tab, 2 * TICK)
        up(tab, ENDED)
        release()
        click(tab, "#refresh")
        up(tab, "更新しました")
        run(tab, 3600)
        expect(status).to_be_hidden()


def a_failure_that_a_newer_refresh_overtook_is_dropped(ledger, browser):
    with screen(ledger, browser) as tab:
        waiting, release = hold(tab, "snapshot")
        tab.clock.run_for(TICK)
        until(tab, lambda: waiting, "the background read")
        ledger.cli("add", "あとから入った仕事", "--estimate", "10")
        click(tab, "#refresh")
        expect(row(tab, "あとから入った仕事")).to_be_visible()
        waiting[0].abort("connectionfailed")
        through(tab)
        # A notice for the failure would wait behind this one and show when it leaves.
        up(tab, "更新しました")
        run(tab, 3600)
        expect(tab.locator("#status")).to_be_hidden()
        release()


def an_answer_that_a_newer_failure_overtook_is_dropped(ledger, browser):
    with screen(ledger, browser) as tab:
        waiting, release = hold(tab, "snapshot")
        tab.clock.run_for(TICK)
        until(tab, lambda: waiting, "the background read")
        fails, mend = meet(tab, "refresh")
        click(tab, "#refresh")
        assert fails == ["refresh"] * 2, fails
        mend()
        ledger.cli("add", "あとから入った仕事", "--estimate", "10")
        waiting[0].continue_()
        through(tab)
        expect(row(tab, "あとから入った仕事")).to_have_count(0)
        # The failed refresh says so for 9 s. The standing notice is behind it, and the older answer did not take it down.
        run(tab, 9000)
        up(tab, ENDED)
        release()


def a_lost_first_load_is_sent_again(ledger, browser):
    with screen(ledger, browser, paused=False) as tab:
        loads, release = meet(tab, "refresh", lambda n: n == 1)
        tab.reload(wait_until="networkidle")
        expect(row(tab, "見積書を確認する")).to_be_visible()
        expect(tab.locator("#status")).to_be_hidden()
        assert loads == ["refresh"] * 2, loads
        release()


FAILED = "読み込めませんでした"


def the_refresh_button_loads_a_page_that_never_loaded(ledger, browser):
    with screen(ledger, browser) as tab:
        loads, release = meet(tab, "refresh")
        tab.reload(wait_until="networkidle")
        expect(tab.locator("#body")).to_contain_text(FAILED)
        up(tab, ENDED)
        expect(tab.locator("#refresh svg")).to_be_visible()
        click(tab, "#refresh")
        until(tab, lambda: len(loads) == 4, "the second load")
        expect(tab.locator("#body")).to_contain_text(FAILED)
        release()

        # Pressed while a load is under way, the button starts no second one.
        waiting, release = hold(tab, "refresh")
        click(tab, "#refresh")
        until(tab, lambda: waiting, "the load")
        click(tab, "#refresh")
        expect(tab.locator("#editor")).to_be_hidden()
        waiting[0].continue_()
        expect(row(tab, "見積書を確認する")).to_be_visible()
        until(tab, lambda: not tab.evaluate("starting"), "the end of the load")
        expect(tab.locator("#editor")).to_be_hidden()
        expect(tab.locator("#status")).to_be_hidden()
        release()


def going_back_during_the_first_load_introduces_nothing(ledger, browser):
    with screen(ledger, browser) as tab:
        page(tab, "settings")
        waiting, release = hold(tab, "refresh")
        tab.reload(wait_until="commit")
        until(tab, lambda: waiting, "the first load")
        # The page before it asks for the day as well. That newer read fails, and the first one answers late.
        tab.evaluate("() => { history.back(); }")
        up(tab, "Failed to fetch")
        waiting[0].continue_()
        until(tab, lambda: not tab.evaluate("starting"), "the end of the load")
        expect(tab.locator("#editor")).to_be_hidden()
        release()
        run(tab, TICK)
        expect(row(tab, "見積書を確認する")).to_be_visible()
        expect(tab.locator("#editor")).to_be_hidden()


def a_page_whose_own_read_failed_is_loaded_again(ledger, browser):
    with ledger.screen(browser) as tab:
        page_reads, release = meet(tab, "history")
        tab.evaluate("() => { history.replaceState({page: 'settings'}, '', '/'); }")
        tab.reload(wait_until="networkidle")
        expect(tab.locator("#body")).to_contain_text(FAILED)
        assert page_reads == ["history"], page_reads
        release()
        click(tab, "#refresh")
        expect(tab.locator("#dialog-title")).to_have_text("Dayloop を始める")


def a_page_that_never_loaded_recovers_by_itself(ledger, browser):
    with ledger.screen(browser) as tab:
        now = time.time()
        tab.clock.install(time=now)
        tab.clock.pause_at(now + 10)
        loads, release = meet(tab, "refresh")
        tab.reload(wait_until="networkidle")
        expect(tab.locator("#body")).to_contain_text(FAILED)
        expect(tab.locator("#editor")).to_be_hidden()
        release()
        run(tab, TICK)
        # A ledger without any record still gets its introduction.
        expect(tab.locator("#dialog-title")).to_have_text("Dayloop を始める")


def a_lost_save_is_not_sent_again(ledger, browser):
    with screen(ledger, browser) as tab:
        saves, release = meet(tab, "finish_task")
        click(tab, ".item.task [data-do=done]")
        expect(tab.locator("#status.error")).to_be_visible()
        # Focus leaves the list, so the page refreshes itself again. Neither that refresh nor the button sends the save.
        tab.locator("#heading").click()
        polls, stop = meet(tab, "snapshot", lambda n: False)
        run(tab, TICK)
        click(tab, "#refresh")
        assert polls == ["snapshot"] and saves == ["finish_task"], (polls, saves)
        stop()
        release()


def an_error_from_the_server_is_shown_as_it_is(ledger, browser):
    with screen(ledger, browser) as tab:
        polls, release = meet(tab, "snapshot", answer={"error": "台帳を読めませんでした"})
        run(tab, TICK)
        up(tab, "台帳を読めませんでした")
        assert polls == ["snapshot"], polls
        ledger.cli("add", "あとから入った仕事", "--estimate", "10")
        release()
        run(tab, TICK)
        expect(row(tab, "あとから入った仕事")).to_be_visible()
        expect(tab.locator("#status")).to_be_hidden()


def a_quit_that_got_no_answer_leaves_the_refresh_running(ledger, browser):
    with screen(ledger, browser) as tab:
        quits, release = meet(tab, "shutdown", lambda n: n == 1)
        page(tab, "settings")
        click(tab, "#body [data-do=quit]")
        click(tab, "#submit")
        expect(tab.locator("#warning")).not_to_be_empty()
        assert quits == ["shutdown"], quits
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        page(tab, "today")
        ledger.cli("add", "あとから入った仕事", "--estimate", "10")
        run(tab, TICK)
        expect(row(tab, "あとから入った仕事")).to_be_visible()
        release()


CASES = [a_lost_refresh_is_sent_again, a_server_that_stopped_is_reported_until_it_answers,
         the_notice_comes_back_after_another_one, a_failure_that_a_newer_refresh_overtook_is_dropped,
         an_answer_that_a_newer_failure_overtook_is_dropped, a_lost_first_load_is_sent_again,
         the_refresh_button_loads_a_page_that_never_loaded, going_back_during_the_first_load_introduces_nothing,
         a_page_whose_own_read_failed_is_loaded_again, a_page_that_never_loaded_recovers_by_itself,
         a_lost_save_is_not_sent_again, an_error_from_the_server_is_shown_as_it_is,
         a_quit_that_got_no_answer_leaves_the_refresh_running]

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=[case.__name__ for case in CASES])
    args = parser.parse_args()
    with sync_playwright() as playwright:
        browser = chromium(playwright)
        for case in CASES:
            if args.case and case.__name__ not in args.case:
                continue
            with tempfile.TemporaryDirectory(prefix="dayloop-refresh-") as root:
                case(Ledger(root, str(args.exe.resolve())), browser)
            print("ok", case.__name__)
        browser.close()
