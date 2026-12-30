"""Exercise Dayloop work flows in fresh, local-only ledgers and headless Chromium."""
import argparse
import json
import os
import re
import sqlite3
import subprocess
import tempfile
from contextlib import contextmanager
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from worker_demo import worker_call

def chromium(playwright):
    """Chromium as Playwright starts it, except that it takes its source ports from Windows in order.

    By default it asks for a random port for every connection. Windows Server 2025, which the CI runner
    has, refuses about one such connection in 15000, and the page then reports a request that never left
    the browser. One run of the smokes makes about 2300 connections.
    """
    probe = playwright.chromium.launch()
    line = probe.new_browser_cdp_session().send("Browser.getBrowserCommandLine")["arguments"]
    probe.close()
    # The last --disable-features on a command line replaces the earlier ones, so Playwright's own is repeated.
    off = [a for a in line if a.startswith("--disable-features=")][-1]
    return playwright.chromium.launch(args=[f"{off},TcpPortRandomizationWin"])


def poll_functions_only(tab):
    # Playwright evaluates a bare expression again on every poll, and the page's CSP blocks that.
    # Such a wait passes only while its condition already holds. A function is evaluated once.
    polled = tab.wait_for_function

    def wait_for_function(expression, **options):
        assert tab.evaluate(f"typeof ({expression}) === 'function'"), f"pass a function, such as '() => {expression}'"
        return polled(expression, **options)

    tab.wait_for_function = wait_for_function


class Ledger:
    def __init__(self, root, exe):
        self.root = Path(root)
        self.exe = exe
        self.home = self.root / "ledger"
        self.env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR") if k in os.environ}
        self.env.update(DAYLOOP_HOME=str(self.home), TEMP=root, TMP=root, PATH="")

    def cli(self, *args, success=True):
        cmd = subprocess.run([self.exe, *args], cwd=self.root, env=self.env, capture_output=True,
                             timeout=12, encoding="utf-8")
        assert (cmd.returncode == 0) == success, (args, cmd.stdout, cmd.stderr)
        return cmd.stdout

    def work(self, tool, **params):
        return json.loads(self.cli("work", tool, "--json", json.dumps(params, ensure_ascii=False)))

    def attach_demo(self):
        # The demo creates a child of TEMP. Only attach a second process to
        # this exact sample ledger, never a default or user-configured home.
        (sample,) = self.root.glob("dayloop-demo-*")
        assert sample.resolve().parent == self.root.resolve() and (sample / ".demo").is_file()
        self.home = sample
        self.env["DAYLOOP_HOME"] = str(sample)

    @contextmanager
    def screen(self, browser, command="dashboard", width=1280):
        process = subprocess.Popen([self.exe, command, "--no-open"], cwd=self.root, env=self.env,
                                   stdout=subprocess.PIPE, encoding="utf-8")
        tab = browser.new_page(locale="ja-JP", viewport={"width": width, "height": 880})
        tab.set_default_timeout(6000)
        poll_functions_only(tab)
        errors, blocked, lost = [], [], []
        try:
            address = process.stdout.readline().strip()
            assert address.startswith("http://127.0.0.1:") and "#" in address
            local = address.split("#")[0]
            tab.on("pageerror", lambda err: errors.append(str(err)))
            tab.on("requestfailed", lambda request: lost.append(f"{sent(request)} {request.failure}"))
            tab.on("response", lambda reply: reply.ok or lost.append(f"{sent(reply.request)} {reply.status}"))

            def allow_local(route):
                if route.request.url.startswith(local):
                    route.continue_()
                else:
                    blocked.append(route.request.resource_type)
                    route.abort()

            tab.route("**/*", allow_local)
            try:
                tab.goto(address, wait_until="networkidle")
                expect(tab.locator("nav [aria-current]")).to_have_count(1)
                assert "#" not in tab.url
                yield tab
                assert not errors and not blocked, (errors, blocked)
                for _ in range(8):
                    if not tab.locator("#editor").is_visible():
                        break
                    tab.keyboard.press("Escape")
                expect(tab.locator("#editor")).to_be_hidden()
                page(tab, "settings")
                click(tab, "#body [data-do=quit]")
                submit(tab)
                assert process.wait(timeout=5) == 0
                assert not (self.home / "ai-audit.jsonl").exists()
            except BaseException as error:
                describe(tab, error, errors, lost)
                raise
        finally:
            tab.close()
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)


def sent(request):
    return f"{datetime.now():%H:%M:%S} {request.method} /{request.url.rsplit('/', 1)[-1]} {(request.post_data or '')[:60]}".rstrip()


def describe(tab, error, errors, lost):
    # A failed expectation names one element. The log also needs which requests did not come back and
    # what the page showed around it. The page comes last: a page that hangs would keep the rest back.
    try:
        print("failed:", type(error).__name__, str(error).split("\n")[0])
        for line in errors + lost[-12:]:
            print("  ", line)
        print("page at failure:", tab.evaluate("""() => ({page, status: $('status').hidden ? '' : $('status').innerText,
            dialog: $('editor').open ? [$('dialog-title').innerText, $('warning').innerText] : null,
            focus: document.activeElement?.cloneNode(false).outerHTML, body: $('body').innerText.slice(0, 800)})"""))
    except Exception as unreadable:
        print("page at failure: not readable.", unreadable)


def ready(tab):
    tab.wait_for_selector("body:not([aria-busy])", state="attached")


def click(tab, selector):
    ready(tab)
    tab.locator(selector).first.click()
    ready(tab)


def page(tab, key):
    click(tab, f"nav [data-id={key}]")
    expect(tab.locator("nav [aria-current]")).to_have_attribute("data-id", key)


def submit(tab):
    click(tab, "#submit")
    expect(tab.locator("#editor")).not_to_be_visible()


@contextmanager
def closing(tab):
    # After a save the page moves focus to the result in the dialog's close event, a frame after the dialog hides.
    # A test that goes on before that event has the focus it takes next moved away.
    tab.evaluate("""() => {
        window.editorClosed = false;
        document.getElementById('editor').addEventListener('close', () => { window.editorClosed = true; }, {once: true});
    }""")
    yield
    tab.wait_for_function("() => window.editorClosed")


@contextmanager
def late_close(tab):
    # Chromium sends a dialog's close event with the next frame, and a busy machine draws that frame late.
    # Inside this block the event waits, so a test can act before the page hears of the closing.
    tab.evaluate("""() => {
        window.lateClose = [];
        window.holdClose = event => { event.stopImmediatePropagation(); lateClose.push(event.target); };
        document.addEventListener('close', holdClose, true);
    }""")
    yield
    tab.evaluate("""() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => {
        document.removeEventListener('close', holdClose, true);
        for (const dialog of lateClose) dialog.dispatchEvent(new Event('close'));
        done();
    })))""")


def fill(tab, **values):
    for name, value in values.items():
        tab.locator(f"#fields [name={name}]").fill(str(value))


def fits(tab, name, shots):
    assert tab.evaluate("document.documentElement.scrollWidth<=innerWidth"), name
    if tab.locator("#editor").is_visible():
        assert tab.locator("#editor").evaluate("d=>d.scrollWidth<=d.clientWidth"), name
    if shots:
        tab.screenshot(path=str(shots / f"{name}.png"), full_page=True)


def deliveries(ledger, browser, shots):
    ledger.cli("add", "金額を比較する", "--estimate", "20")
    ledger.cli("wait", "金額と納期", "--who", "調達部", "--check", "明日15時")
    note = ledger.root / "A社の定例.md"
    note.write_text("TODO: 仕様を決める <img src=x>\n", encoding="utf-8")
    for _ in range(2):
        ledger.cli("intake", "note", str(note))
    with ledger.screen(browser, width=360) as tab:
        launch = tab.get_by_role("button", name="＋ 提出を追加")
        launch.focus()
        tab.keyboard.press("Enter")
        expect(tab.locator("#dialog-title")).to_contain_text("提出の約束")
        tab.keyboard.press("Escape")
        expect(launch).to_be_focused()
        assert ledger.work("portfolio")["deliveries"] == []
        launch.click()
        tab.locator("[name=project_id]").select_option("new")
        fill(tab, project_name="更新契約", recipient="A社", artifact="提案書",
             deadline=str(date.today() + timedelta(days=1)) + "T17:00", evidence="定例会で合意")
        tab.locator("[name=task_ids]").first.check()
        tab.locator("[name=commitment_ids]").first.check()
        fits(tab, "01-delivery", shots)
        submit(tab)
        first = ledger.work("portfolio")["deliveries"][0]
        assert len(first["task_ids"]) == len(first["commitment_ids"]) == 1
        click(tab, "#create")
        fill(tab, title="A社向けの提案書を作る", min=45)
        expect(tab.locator("#delivery-hints")).to_contain_text("提出先")
        expect(tab.locator("[name=delivery_id]")).to_have_value("")
        click(tab, "[data-do=choose-delivery]")
        submit(tab)
        page(tab, "inbox")
        expect(tab.locator("[data-do=candidate-delivery]")).to_have_count(1)
        expect(tab.locator("#body")).to_contain_text("出所に提出先")
        assert not tab.locator("#body img").count()
        click(tab, "[data-do=candidate-delivery]")
        tab.locator("[name=delivery_id]").select_option(first["id"])
        fits(tab, "01-link", shots)
        submit(tab)
        page(tab, "today")
        item = ledger.work("portfolio")["deliveries"][0]
        assert len(item["task_ids"]) == 3
        click(tab, "[data-do=delivery][data-id='" + first["id"] + "']")
        tab.locator("[name=task_ids]").first.uncheck()
        fill(tab, reason="案件の選択を訂正")
        submit(tab)
        assert len(ledger.work("portfolio")["deliveries"][0]["task_ids"]) == 2
        fits(tab, "01-today", shots)


def partial(ledger, browser, shots):
    for name in ["金額を比較", "提案書を作成"]:
        ledger.cli("add", name, "--estimate", "20")
    with ledger.screen(browser, width=360) as tab:
        click(tab, "#calendar-panel .fold-toggle")
        click(tab, "[data-do=calendar]")
        click(tab, "#add-meeting")
        fill(tab, subject="社内会議", meeting_start="16:30", meeting_end="16:00")
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("終了")
        fill(tab, meeting_start="16:00", meeting_end="16:30")
        submit(tab)
        expect(tab.locator("#body")).to_contain_text("本人確認済み")
        page(tab, "wait")
        click(tab, "[data-do=new-wait]")
        tomorrow = str(date.today()+timedelta(days=1)) + "T"
        fill(tab, who="仕入先", request="金額と納期", next=tomorrow+"13:05", due=tomorrow+"13:20", evidence="定例会")
        for item, name in [("金額", "金額を比較"), ("納期", "提案書を作成")]:
            click(tab, "#add-requirement")
            row = tab.locator(".requirement-row").last
            row.locator("[name=requirement_name]").fill(item)
            row.get_by_role("checkbox", name=re.compile(name)).check()
        fits(tab, "02-items", shots)
        submit(tab)
        click(tab, "[data-do=promise]")
        click(tab, "[data-do=reply]")
        fill(tab, evidence="金額の回答だけ届いた")
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("選択")
        tab.locator("[name=received_items][value=金額]").check()
        expect(tab.locator("#warning")).to_be_empty()
        expect(tab.locator("#reply-preview")).to_contain_text("待ちを解除　金額を比較")
        expect(tab.locator("#reply-preview")).to_contain_text("待ちを継続　提案書を作成")
        fits(tab, "02-answer", shots)
        submit(tab)
        page(tab, "today")
        expect(tab.locator(".progress")).to_contain_text("返答待ちで止まっている作業 1件")
        expect(tab.locator(".focus")).to_contain_text("金額を比較")
        c = json.loads(ledger.cli("commitment","list"))["commitments"][0]
        assert c["missing_items"] == ["納期"] and c["status"] == "waiting"
        ledger.cli("commitment", "ingest", "--json", json.dumps(dict(
            source="fixture", external_id="notice", kind="reply", occurred_at=datetime.now(timezone.utc).isoformat(),
            commitment_id=c["id"], evidence="Re: 納期")))
        page(tab, "wait")
        click(tab, "[data-do=update]")
        expect(tab.locator("[name=received_items]")).to_have_count(1)
        tab.locator("[name=received_items][value=納期]").check()
        tab.locator("[name=choice]").select_option("apply")
        submit(tab)
        expect(tab.locator("#body")).to_contain_text("返答あり")
        page(tab, "today")
        expect(tab.locator(".progress")).to_contain_text("0 / 2")
        expect(tab.locator(".progress")).to_contain_text("返答待ちで止まっている作業 0件")


def impact(ledger, browser, shots):
    """Use the same UI to compare a new request and a candidate, then deliver."""
    with ledger.screen(browser, command="demo") as tab:
        ledger.attach_demo()
        original = ledger.work("portfolio")
        original_inbox = ledger.cli("candidates", "list")
        assert "仕様書の変更点" in original_inbox
        terms = next(c for c in json.loads(ledger.cli("commitment", "list"))["commitments"]
                     if c["counterparty"] == "仕入先")
        assert terms["missing_items"] == ["納期"]
        if shots:
            tab.screenshot(path=str(shots / "demo-today.png"))
            tab.set_viewport_size({"width": 390, "height": 850})
            tab.screenshot(path=str(shots / "demo-today-compact.png"))
            tab.set_viewport_size({"width": 1280, "height": 880})
        page(tab, "wait")
        click(tab, f"#body [data-do=promise][data-id='{terms['id']}']")
        expect(tab.locator("#limit-advice")).to_contain_text("15:15")
        expect(tab.locator("#fields [name=next]")).to_have_value(str(date.today()) + "T15:05")
        fill(tab, next=str(date.today()) + "T15:16")
        expect(tab.locator("#limit-advice")).to_contain_text("間に合いません")
        tab.keyboard.press("Escape")
        page(tab, "today")

        def response_for(action):
            return tab.expect_response(lambda r: r.url.endswith("/api")
                                       and r.request.method == "POST"
                                       and r.request.post_data_json["action"] == action)

        def compare(action):
            with response_for("work_compare") as result:
                action()
            body = result.value.json()
            assert "error" not in body, body
            options = {o["choice"]: o for o in body["options"]}
            assert set(options) == {"decline", "full", "brief", "later"}
            for key, option in options.items():
                card = tab.locator(f"#impact-result [data-choice={key}]")
                deadline, = option["deadlines"]
                assert deadline["recipient"] == "A社" and deadline["artifact"] == "提案書"
                for token in ("A社", "提案書", deadline["finish"]):
                    expect(card).to_contain_text(token)
            return options

        def expectation(options, key, finish, late):
            deadline = options[key]["deadlines"][0]
            assert (deadline["finish"], deadline["late_min"]) == (finish, late), deadline
            return deadline

        # The ordinary registration path must not create a task on preview.
        click(tab, "#create")
        fill(tab, title="別のレビュー依頼", min=30)
        manual = compare(lambda: click(tab, "#fields [data-do=compare]"))
        assert "別のレビュー依頼" in manual["brief"]["draft"]
        tab.keyboard.press("Escape")
        expect(tab.locator("#fields [name=title]")).to_have_value("別のレビュー依頼")
        click(tab, "#fields [data-do=discard-entry]")
        expect(tab.locator("#editor")).not_to_be_visible()
        assert ledger.work("portfolio") == original

        # Keyboard entry, all four original options, then both what-if cases.
        launch = tab.locator("#body [data-do=compare-candidate]").first
        launch.focus()
        options = compare(lambda: tab.keyboard.press("Enter"))
        assert expectation(options, "decline", "16:00", 0)["latest"] == "15:15"
        expectation(options, "full", "17:15", 15)
        expectation(options, "brief", "16:00", 0)
        expectation(options, "later", "16:00", 0)
        assert options["later"]["end"] == "17:00"
        expect(tab.locator("#impact-result [data-choice=full]")).to_contain_text("15分")
        fits(tab, "03-compare", shots)
        click(tab, "#impact-inputs > summary")
        if not tab.locator("#hypotheses [name=ready_at]").is_visible():
            click(tab, "#hypotheses summary")
        late = compare(lambda: fill(tab, ready_at="15:30"))
        expectation(late, "decline", "17:15", 15)
        expect(tab.locator("#impact-advice")).to_contain_text("相談")
        shorter = compare(lambda: fill(tab, minutes=30))
        expectation(shorter, "full", "16:00", 0)
        assert not shorter["full"]["can_apply"]
        compare(lambda: fill(tab, minutes=45))
        restored = compare(lambda: fill(tab, ready_at="15:15"))
        assert restored == options
        tab.keyboard.press("Escape")
        expect(launch).to_be_focused()
        assert ledger.work("portfolio") == original
        assert ledger.cli("candidates", "list") == original_inbox

        tab.set_viewport_size({"width": 360, "height": 800})
        page(tab, "inbox")
        compare(lambda: click(tab, "#body [data-do=compare-candidate]"))
        click(tab, "#impact-inputs > summary")
        select = tab.locator("#impact-inputs select[name=delivery_id]")
        expect(select).to_have_value("")
        target = original["deliveries"][0]["id"]
        linked = compare(lambda: select.select_option(target))
        expectation(linked, "later", "17:00", 0)
        expect(tab.locator("#impact-origin")).to_contain_text("出所")
        tab.locator("#impact-result [data-choice=brief] input[type=radio]").check()
        expect(tab.locator("#accept-summary")).to_contain_text(target[-8:])
        reset = compare(lambda: select.select_option(""))
        expectation(reset, "later", "16:00", 0)
        expect(tab.locator("#reply-box")).not_to_be_visible()
        compare(lambda: select.select_option(target))
        brief = tab.locator("#impact-result [data-choice=brief] input[type=radio]")
        brief.check()
        expect(tab.locator("#draft-reply")).to_have_value(options["brief"]["draft"])
        # Leave the user's system clipboard untouched.
        tab.evaluate("""() => Object.defineProperty(navigator,'clipboard',{value:{
            writeText: async value => { window.copiedDraft = value; }
        }}) && true""")
        tab.locator("#draft-reply").fill("要点のレビューを15時15分までにお返しします。")
        click(tab, "#impact-copy")
        assert tab.evaluate("window.copiedDraft") == tab.locator("#draft-reply").input_value()
        fits(tab, "03-brief-mobile", shots)

        # Change the ledger through a separate CLI while the dialog is open.
        ledger.cli("add", "別画面で登録した仕事", "--estimate", "5", "--backlog")
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("再試算")
        expect(tab.locator("#reply-box")).not_to_be_visible()
        expect(tab.locator("#impact-result [data-choice]")).to_have_count(0)
        assert ledger.cli("candidates", "list") == original_inbox
        compare(lambda: click(tab, "#recompare"))
        brief.check()
        with response_for("work_accept") as result:
            submit(tab)
        applied = result.value.json()
        assert applied["sent"] is False and applied["booking"]["choice"] == "brief"
        assert applied["task"]["estimate_min"] == 15
        assert applied["task"]["id"] in ledger.work("portfolio")["deliveries"][0]["task_ids"]
        assert "仕様書の変更点" not in ledger.cli("candidates", "list")

        def task_action(task_id, action):
            click(tab, f"#body [data-do=edit-task][data-id='{task_id}']")
            tab.locator("#task-action").select_option(action)
            submit(tab)

        page(tab, "today")
        task_action(applied["task"]["id"], "finish_task")
        page(tab, "wait")
        click(tab, f"#body [data-do=promise][data-id='{terms['id']}']")
        click(tab, "#fields [data-do=reply]")
        tab.locator("[name=received_items][value=納期]").check()
        expect(tab.locator("#reply-preview")).to_contain_text("待ちを解除　提案書")
        fill(tab, evidence="仕入先から納期が届いた")
        submit(tab)
        page(tab, "today")
        proposal = next(t for t in ledger.work("portfolio")["tasks"] if t["title"] == "提案書を作成して提出")
        assert proposal["state"] == "planned"
        task_action(proposal["id"], "start_task")
        task_action(proposal["id"], "finish_task")
        assert ledger.work("portfolio")["deliveries"][0]["status"] == "open"
        click(tab, "#body [data-do=delivery-submit]")
        fill(tab, evidence="A社宛の送信済み記録を確認")
        submit(tab)
        assert ledger.work("portfolio")["deliveries"][0]["status"] == "submitted"
        fits(tab, "03-submitted", shots)


def restart(ledger, browser, shots):
    """A gap in use must not force a premature decision about forgotten tasks."""
    today = date.today()
    past = {str(today - timedelta(days=n)): title
            for n, title in [(2, "一昨日の取引先に確認"), (1, "昨日の稟議を見直す")]}
    title = "今日の提案資料を整える"
    for day, name in [*past.items(), (str(today), title)]:
        ledger.cli("add", name, "--date", day, "--estimate", "15")
    # Explicit local hours keep this exercise useful on weekends and evenings.
    ledger.work("day", date=str(today), start="00:00", end="23:59", busy=[], off=False,
                expected_revision=0, op_id="workday-restart", confirmed=True)
    original = ledger.work("portfolio")
    current = next(t for t in original["tasks"] if t["title"] == title)
    edit = f"#body [data-do=edit-task][data-id='{current['id']}']"
    prior_pages = {p: p.read_bytes() for day in past for p in ledger.home.rglob(day + ".md")}
    assert len(prior_pages) == 2

    def check_past(tab):
        days = tab.locator("details#previous-days")
        if not days.evaluate("element => element.open"):
            click(tab, "#previous-days summary")
        expect(days.locator("[data-do=closure]")).to_have_count(len(past))
        for day, name in past.items():
            expect(days.locator(f"[data-do=closure][data-id='{day}']")).to_be_visible()
            expect(days).to_contain_text(name)
            click(tab, f"#previous-days [data-do=closure][data-id='{day}']")
            expect(tab.locator("#editor")).to_contain_text(name)
            tab.keyboard.press("Escape")
            expect(tab.locator("#editor")).not_to_be_visible()

    with ledger.screen(browser, width=360) as tab:
        expect(tab.locator(".focus")).to_contain_text(title)
        check_past(tab)
        fits(tab, "04-previous-days", shots)
        click(tab, "#body [data-do=preview-day]")
        expect(tab.locator("#editor")).to_contain_text("仮計画")
        expect(tab.locator("#editor")).to_contain_text(title)
        fits(tab, "04-preview", shots)
        tab.keyboard.press("Escape")
        click(tab, "#body [data-do=plan]")
        expect(tab.locator("#editor")).to_contain_text("未確定")
        expect(tab.locator("#editor")).to_contain_text(next(iter(past)))
        tab.keyboard.press("Escape")
        expect(tab.locator("#body [data-do=plan]")).to_be_visible()

        click(tab, "#create")
        fill(tab, title="追加の確認依頼", min=10)
        click(tab, "#fields [data-do=compare]")
        expect(tab.locator("#impact-result [data-choice]")).to_have_count(4)
        tab.keyboard.press("Escape")
        expect(tab.locator("#fields [name=title]")).to_have_value("追加の確認依頼")
        click(tab, "#fields [data-do=discard-entry]")
        assert ledger.work("portfolio") == original
        click(tab, edit)
        tab.locator("#task-action").select_option("work_check")
        submit(tab)
        expect(tab.locator("#body")).to_contain_text("日中確認済み")

    with ledger.screen(browser) as tab:
        expect(tab.locator("#body")).to_contain_text("日中確認済み")
        expect(tab.locator("#body [data-do=plan]")).to_be_visible()
        check_past(tab)
        click(tab, edit)
        expect(tab.locator("#task-action option[value=work_check]")).to_have_count(0)
        click(tab, "#fields [data-do=estimate]")
        fill(tab, minutes=25)
        click(tab, "#submit")
        expect(tab.locator("#editor")).to_contain_text("残り時間の使い方")
        tab.keyboard.press("Escape")
        click(tab, edit)
        expect(tab.locator("#task-action option[value=work_check]")).to_have_count(1)
        fits(tab, "04-recheck", shots)
        tab.keyboard.press("Escape")
        assert all(p.read_bytes() == body for p, body in prior_pages.items())
        tasks = ledger.work("portfolio")["tasks"]
        assert len(tasks) == 3 and all(t["state"] == "planned" for t in tasks)
        assert next(t for t in tasks if t["id"] == current["id"])["estimate_min"] == 25


def resume(ledger, browser, shots):
    """An accepted interruption pauses just the selected task, even across restarts."""
    title = "原稿の変更箇所を読み直す"
    next_step = "4ページ目の比較表から差分を確認"
    memo = "見出し <img src=x> は確認済み"
    reference = "https://docs.example.invalid/notes?q=proposal&row=4"
    resume_button = "#resume-panel [data-do=resume], .focus [data-do=resume]"

    def tasks():
        return {t["id"]: t for t in ledger.work("portfolio")["tasks"]}

    with ledger.screen(browser, command="demo", width=360) as tab:
        ledger.attach_demo()
        comparisons = []

        def observe_preview(req):
            if req.method == "POST" and req.url.endswith("/api") and req.post_data_json["action"] == "work_compare":
                comparisons.append(req.post_data_json["args"])

        tab.on("request", observe_preview)
        ledger.cli("add", title, "--estimate", "35")
        original = next(t["id"] for t in tasks().values() if t["title"] == title)
        ledger.cli("start", original)
        ledger.cli("add", title, "--estimate", "10")
        before = tasks()
        twin = next(k for k, t in before.items() if k != original and t["title"] == title)
        assert before[original]["state"] == "in_progress"
        click(tab, "#refresh")

        def pause_on_accept():
            click(tab, "#body [data-do=compare-candidate]")
            click(tab, "#impact-inputs > summary")
            pause = tab.locator("#pause-enabled")
            expect(pause).not_to_be_checked()
            pause.focus()
            tab.keyboard.press("Space")
            expect(pause).to_be_checked()
            expect(tab.locator("#pause-task")).to_have_value(original)
            expect(tab.locator("#fields [name=remaining_min]")).to_have_value("35")
            expect(tab.locator("#fields [name=next_step]")).to_have_value(title)
            fill(tab, remaining_min=20, next_step=next_step, memo=memo, reference=reference)
            tab.locator("#impact-result [data-choice=brief] input[type=radio]").check()
            assert comparisons and comparisons[-1]["request"]["pause"] == {
                "task_id": original, "remaining_min": 20,
            }
            for private in (next_step, memo, reference):
                assert private not in json.dumps(comparisons, ensure_ascii=False)
                assert private not in tab.locator("#draft-reply").input_value()

        pause_on_accept()
        fits(tab, "05-pause-mobile", shots)
        tab.keyboard.press("Escape")
        expect(tab.locator("#warning")).to_contain_text("保存されていません")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).not_to_be_visible()
        assert tasks() == before
        assert ledger.work("resumes")["items"] == []

        pause_on_accept()
        submit(tab)
        paused = tasks()
        assert paused[original]["state"] == "planned" and paused[original]["estimate_min"] == 20
        assert paused[twin] == before[twin]
        (interruption,) = paused.keys() - before.keys()
        assert "仕様書の変更点" in paused[interruption]["title"]
        (note,) = ledger.work("resumes")["items"]
        assert note["task_id"] == original and note["interruption_id"] == interruption and not note["ready"]
        expect(tab.locator(resume_button).and_(tab.locator(":enabled"))).to_have_count(0)
        click(tab, f"#body [data-do=edit-task][data-id='{interruption}']")
        tab.locator("#task-action").select_option("finish_task")
        submit(tab)
        expect(tab.locator(resume_button).first).to_be_enabled()
        assert tasks()[original]["state"] == "planned"

    with ledger.screen(browser, width=360) as tab:
        expect(tab.locator(resume_button).first).to_be_enabled()
        expect(tab.locator("#body")).to_contain_text(next_step)
        details = tab.locator("#resume-panel details").filter(has_text=memo)
        if details.count() and not details.first.evaluate("element => element.open"):
            details.first.locator("summary").first.click()
        for text in (memo, reference):
            expect(tab.locator("#body")).to_contain_text(text)
        expect(tab.locator("#body img, #body a[href*='docs.example.invalid']")).to_have_count(0)
        fits(tab, "05-resume", shots)
        click(tab, resume_button)
        assert ledger.work("resumes")["items"] == []
        expect(tab.locator("#resume-panel")).to_contain_text(next_step)
        expect(tab.locator("#resume-panel")).to_contain_text("再開済み")
        after = tasks()
        assert after[original]["state"] == "in_progress" and after[original]["estimate_min"] == 20
        assert after[twin] == before[twin]
        assert len(tab.context.pages) == 1


def forecast(ledger, browser, shots):
    """Review, invalidate, then accept a feasible move across two future dates."""
    today = date.today()
    tue = today + timedelta(days=8 - today.weekday())
    wed = tue + timedelta(days=1)
    title = "提出資料に試算表を追加"
    later = "提出後に議事録を更新"

    def hours(day, busy):
        slot = ledger.work("calendar", date=str(day))
        ledger.work("day", date=str(day), start="09:00", end="10:30", off=False, busy=busy,
                    expected_revision=slot["revision"], confirmed=True, op_id=f"workday-{day}-{slot['revision']}")

    hours(tue, [])
    hours(wed, [dict(start="09:00", end="10:30", subject="水曜の定例会議")])
    ledger.cli("add", title, "--date", str(wed), "--due", str(wed), "--estimate", "90")
    ledger.cli("add", later, "--backlog", "--estimate", "15")
    ids = {t["title"]: t["id"] for t in ledger.work("portfolio")["tasks"]}
    ledger.work("delivery", expected_revision=0, recipient="A社", artifact="試算表", source="manual",
                deadline=datetime.fromisoformat(f"{wed}T10:30").astimezone().isoformat(), buffer_min=0,
                evidence="提出は水曜の午前中", continuous=True, task_ids=[ids[title]], commitment_ids=[],
                op_id="forecast-delivery", confirmed=True)
    original = ledger.work("portfolio")

    with ledger.screen(browser, width=360) as tab:
        page(tab, "forecast")
        expect(tab.locator("#forecast-view .forecast-week")).to_have_count(2)
        tuesday = tab.locator(f"#forecast-{tue}")
        wednesday = tab.locator(f"#forecast-{wed}")
        expect(tuesday.locator("summary")).to_contain_text("空き 90分")
        expect(wednesday.locator("summary")).to_contain_text("90分不足")
        proposal = tab.locator("#forecast-suggestions .forecast-proposal").filter(has_text=title)
        expect(proposal).to_contain_text("09:00〜10:30")
        expect(proposal).to_contain_text("全体 90分")
        advance = proposal.locator("[data-do=forecast-advance]")
        advance.focus()
        tab.keyboard.press("Enter")
        for day in (tue, wed):
            expect(tab.locator("#editor")).to_contain_text(f"{day.month}月{day.day}日")
        expect(tab.locator("#editor")).to_contain_text("提出期限は変わりません")
        fits(tab, "06-advance-mobile", shots)
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).not_to_be_visible()
        assert ledger.work("portfolio") == original

        # One minute of new work makes this continuous 90-minute slot unusable.
        advance.click()
        hours(tue, [dict(start="09:00", end="09:01", subject="追加の予定")])
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("再表示")
        expect(tab.locator("#forecast-retry")).to_be_visible()
        assert ledger.work("portfolio") == original
        click(tab, "#forecast-retry [data-do=forecast-refresh]")
        expect(proposal).to_have_count(0)
        expect(tuesday.locator("summary")).to_contain_text("空き 89分")
        fits(tab, "06-shortage", shots)
        hours(tue, [])
        click(tab, "#refresh")
        expect(proposal).to_have_count(1)
        advance.click()
        fill(tab, reason="水曜の会議前に試算表を用意する")
        submit(tab)
        expect(proposal).to_have_count(0)
        expect(wednesday.locator("summary")).not_to_contain_text("不足")
        click(tab, f"#forecast-{tue} summary")
        expect(tuesday.locator(".forecast-slot")).to_contain_text(title)
        expect(tuesday.locator(".forecast-slot")).to_contain_text("09:00〜10:30")
        moved = ledger.work("portfolio")
        assert {t["id"] for t in moved["tasks"]} == set(ids.values())
        task = next(t for t in moved["tasks"] if t["id"] == ids[title])
        assert task["plan_date"] == str(tue) and task["due"] == str(wed) and task["estimate_min"] == 90
        assert moved["deliveries"][0]["deadline"] == original["deliveries"][0]["deadline"]

        def set_predecessor(job, prior):
            group = tab.locator("#forecast-dependencies")
            if not group.evaluate("element => element.open"):
                click(tab, "#forecast-dependencies summary")
            click(tab, f"#forecast-dependencies [data-do=forecast-dependency][data-id='{ids[job]}']")
            check = tab.locator(f"#forecast-prerequisites [value='{ids[prior]}']")
            check.focus()
            tab.keyboard.press("Space")
            expect(check).to_be_checked()
            expect(tab.locator("#forecast-selected")).to_contain_text("選択中 1件")
            fill(tab, evidence=f"{prior}の完了後に着手")

        set_predecessor(later, title)
        tab.locator("#fields [name=continuous]").uncheck()
        submit(tab)
        dependencies = ledger.work("dependencies")
        assert dependencies["predecessors"][ids[later]] == [ids[title]]
        expect(tab.locator("#forecast-dependencies")).to_contain_text("先に　" + title)
        set_predecessor(title, later)
        expect(tab.locator("#fields [name=continuous]")).to_be_disabled()
        click(tab, "#submit")
        expect(tab.locator("#warning")).to_contain_text("循環")
        assert ledger.work("dependencies") == dependencies
        fits(tab, "06-cycle", shots)
        click(tab, "#forecast-retry [data-do=forecast-refresh]")
        expect(tab.locator("#forecast-prerequisites input:checked")).to_have_count(0)
        tab.keyboard.press("Escape")
        tab.set_viewport_size({"width": 1280, "height": 880})
        fits(tab, "06-forecast", shots)


def report(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        ledger.attach_demo()
        before = ledger.work("portfolio")
        project = before["projects"][0]["id"]
        page(tab, "report")
        draft = tab.locator("#report-draft")
        copy = tab.locator("[data-do=report-copy]")
        expect(draft).to_have_value(re.compile("朝会"))
        assert "納期は未回答" in draft.input_value()
        assert "定例会で17時" not in draft.input_value()
        click(tab, "#report-evidence summary")
        expect(tab.locator("#report-evidence")).to_contain_text("定例会で17時")
        expect(tab.locator("[data-section=done]")).to_contain_text("金額を比較する")
        fits(tab, "07-standup", shots)
        tab.set_viewport_size({"width": 360, "height": 775})
        for name, heading in [("daily", "日報"), ("weekly", "週報"), ("handoff", "引き継ぎ"),
                              ("project", "案件別進捗")]:
            tab.locator("#report-kind").select_option(name)
            expect(copy).to_be_disabled()
            if name == "project":
                tab.locator("#report-project").select_option(project)
            click(tab, "[data-do=report-build]")
            expect(draft).to_have_value(re.compile(heading))
        assert "会議の資料を準備する" not in draft.input_value()
        click(tab, "#report-evidence summary")
        fits(tab, "07-project-mobile", shots)
        edited = draft.input_value() + "\n必要なら私が確認します。<em>社内</em>"
        draft.fill(edited)
        page(tab, "today")
        page(tab, "report")
        expect(draft).to_have_value(edited)
        tab.locator("#report-kind").select_option("daily")
        click(tab, "[data-do=report-build]")
        tab.keyboard.press("Escape")
        expect(draft).to_have_value(edited)
        click(tab, "[data-do=report-restore]")
        tab.evaluate("""() => Object.defineProperty(navigator, 'clipboard', {value:{
            writeText: async t => {
                if(!window.copyEnabled) throw Error('denied');
                window.savedReport=t;
            }
        }}) && true""")
        copy.focus()
        tab.keyboard.press("Enter")
        expect(tab.locator("#report-status")).to_contain_text("コピーできませんでした")
        expect(draft).to_be_focused()
        tab.evaluate("window.copyEnabled=true")
        click(tab, "[data-do=report-copy]")
        assert tab.evaluate("window.savedReport") == edited
        expect(tab.locator("#report-status")).to_contain_text("送信はしていません")

        def fail_report(route):
            if route.request.post_data_json["action"] == "work_report":
                route.fulfill(status=500, json={"error": "テストの読込失敗"})
            else:
                route.fallback()

        tab.route("**/api", fail_report)
        click(tab, "[data-do=report-build]")
        submit(tab)
        expect(tab.locator("#report-error")).to_contain_text("テストの読込失敗")
        expect(draft).to_have_value(edited)
        tab.unroute("**/api", fail_report)
        click(tab, "[data-do=report-build]")
        submit(tab)
        assert edited != draft.input_value()
        expect(tab.locator("#report-error")).not_to_be_visible()
        assert ledger.work("portfolio") == before


def insights(ledger, browser, shots):
    # Shift only the controlled sample's historical timestamps. Every session
    # and clock action itself goes through the normal CLI or browser route.
    yesterday = date.today() - timedelta(days=1)
    ids = []
    for i in range(5):
        title = f"見積の照合 {i + 1}"
        ledger.cli("add", title, "--estimate", "20")
        task_id = next(t["id"] for t in ledger.work("portfolio")["tasks"] if t["title"] == title)
        ids.append(task_id)
        ledger.cli("start", task_id)
        ledger.cli("done", task_id)
        a = datetime.combine(yesterday, datetime.min.time()).replace(hour=9 + i).astimezone()
        b = a + timedelta(minutes=30)
        with sqlite3.connect(ledger.home / "dayloop.db") as db:
            db.execute("UPDATE work_intervals SET started_at=?,ended_at=? WHERE task_id=?",
                       (a.isoformat(), b.isoformat(), task_id))
            db.execute("UPDATE tasks SET created_at=?,closed_at=? WHERE id=?",
                       (a.isoformat(), b.isoformat(), task_id))
        db.close()
    for i, task_id in enumerate(ids[:4]):
        ledger.work("time-review", id=task_id, action="confirm", expected_revision=0, actual_min=30,
                    confirmed=True, op_id=f"proof-{i}", evidence="照合した30分")
    ledger.cli("add", "緊急の確認", "--estimate", "10")
    current = next(t["id"] for t in ledger.work("portfolio")["tasks"] if t["title"] == "緊急の確認")
    ledger.cli("start", current)
    with ledger.screen(browser, width=360) as tab:
        click(tab, "#body [data-do=timing-pause]")
        assert ledger.work("timing")["running"] is None
        click(tab, "#body [data-do=timing-start]")
        assert ledger.work("timing")["running"]["task_id"] == current
        page(tab, "retro")
        expect(tab.locator("#insights")).to_contain_text("比較できた 4件")
        expect(tab.locator("[data-do=insights-adopt]")).to_have_count(0)
        review = tab.locator(f"[data-do=insights-review][data-id='{ids[-1]}']")
        review.focus()
        tab.keyboard.press("Enter")
        expect(tab.locator("#fields [name=actual_min]")).to_have_value("30")
        tab.keyboard.press("Escape")
        assert ledger.work("insights")["stats"]["comparable"] == 4
        click(tab, f"[data-do=insights-review][data-id='{ids[-1]}']")
        fill(tab, actual_min=25, evidence="5分の休憩を除外")
        submit(tab)
        expect(tab.locator("#insights")).to_contain_text("比較できた 5件")
        expect(tab.locator("#insights-policy")).to_contain_text("＋10分")
        fits(tab, "08-confirm-mobile", shots)
        click(tab, ".period [data-do=week]")
        click(tab, ".period [data-do=week]:last-child")
        expect(tab.locator("#insights")).to_contain_text("比較できた 5件")
        click(tab, "[data-do=insights-adopt]")
        submit(tab)
        click(tab, "[data-do=insights-edit]")
        fill(tab, minutes=7)
        submit(tab)
        assert ledger.work("timing")["policy"]["minutes"] == 7
        click(tab, "#create")
        fill(tab, title="明細を照合", min=20)
        click(tab, "#allowance [data-do=timing-add]")
        expect(tab.locator("#fields [name=min]")).to_have_value("27")
        click(tab, "#allowance [data-do=timing-reset]")
        expect(tab.locator("#fields [name=min]")).to_have_value("20")
        click(tab, "#allowance [data-do=timing-add]")
        submit(tab)
        after = ledger.work("portfolio")["tasks"]
        assert next(t["estimate_min"] for t in after if t["title"] == "明細を照合") == 27
        assert next(t["estimate_min"] for t in after if t["id"] == current) == 10
        tab.set_viewport_size({"width": 1280, "height": 880})
        click(tab, "[data-do=insights-stop]")
        submit(tab)
        expect(tab.locator("#insights-policy")).to_contain_text("停止中")
        click(tab, "#create")
        expect(tab.locator("#allowance")).to_have_count(0)
        tab.keyboard.press("Escape")
        fits(tab, "08-insights", shots)


def decisions(ledger, browser, shots):
    deadline = datetime.combine(date.today() + timedelta(days=1), datetime.min.time()).replace(hour=17).astimezone()
    shared = dict(recipient="A社", artifact="提案書", task_ids=[], commitment_ids=[], confirmed=True)
    records = []
    for name in ("本社", "支社"):
        record = ledger.work("delivery", **shared, expected_revision=0, project_name="契約更新",
                             source="manual", deadline=deadline.isoformat(), evidence="原案", op_id=name + "-initial")["delivery"]
        records.append(ledger.work("delivery", **shared, id=record["id"], project_id=record["project_id"],
                                   source="meeting", source_ref="議事録 第1号", expected_revision=1,
                                   deadline=(deadline + timedelta(days=1)).isoformat(), reason=name + "の承認待ち",
                                   evidence=name + "の議事録 <img src=x>", op_id=name + "-later")["delivery"])
    portfolio = ledger.work("portfolio")
    with ledger.screen(browser, width=360) as tab:
        page(tab, "decisions")
        query = tab.locator("#decisions-query")
        groups = tab.locator(".decision-group")
        query.fill("なぜA社の提出日を変更したか")
        query.press("Enter")
        ready(tab)
        expect(tab.locator("#decisions-message")).to_contain_text("複数の対象")
        expect(groups).to_have_count(2)
        expect(tab.locator(".decision-event")).to_have_count(2)
        tab.locator("#decisions-project").select_option(records[0]["project_id"])
        expect(tab.locator("#decisions-results")).not_to_be_visible()
        click(tab, "[data-do=decisions-search]")
        expect(groups).to_have_count(1)
        expect(groups).to_have_attribute("data-record-id", records[0]["id"])
        expect(groups).not_to_contain_text("支社")
        expect(groups.locator("img")).to_have_count(0)
        expect(groups).to_contain_text("変更前")
        expect(groups).to_contain_text("変更後")
        event_id = groups.locator(".decision-event").get_attribute("data-event-id")
        click(tab, "[data-do=decisions-correct]")
        fill(tab, reason="仮入力", note="別画面と競合")
        ledger.work("correct", event_id=event_id, expected_revision=0, reason="先方に照会中", evidence="電話で確認",
                    note="追加の確認", op_id="history-elsewhere", confirmed=True)
        click(tab, "#submit")
        expect(tab.locator("#fields [name=reason]")).to_have_value("仮入力")
        click(tab, "#decisions-reload [data-do=decisions-retry]")
        expect(groups).to_contain_text("先方に照会中")
        click(tab, "[data-do=decisions-correct]")
        fill(tab, reason="承認会議が延期", evidence="確定議事録 第2号", note="電話メモを照合")
        fits(tab, "09-correct", shots)
        submit(tab)
        click(tab, "details.decision-corrections summary")
        expect(groups).to_contain_text("本社の承認待ち")
        expect(groups).to_contain_text("先方に照会中")
        expect(groups).to_contain_text("承認会議が延期")
        fits(tab, "09-decisions", shots)
        query.fill("なぜA社の提出日を変更しなかったか")
        query.press("Enter")
        ready(tab)
        expect(tab.locator("#decisions-message")).to_contain_text("不明")
        expect(groups).to_have_count(0)
        page(tab, "today")
        target = f'[data-do=decisions-delivery][data-id="{records[1]["id"]}"]'
        tab.locator(target).locator("xpath=ancestor::details[1]/summary").click()
        click(tab, target)
        expect(groups).to_have_count(1)
        expect(groups).to_contain_text("支社の承認待ち")
        expect(groups).not_to_contain_text("承認会議が延期")
        assert ledger.work("portfolio") == portfolio


def jobs(ledger, browser, shots):
    def peer(name, **args):
        return worker_call(ledger.exe, ledger.root, ledger.home, name, **args)

    ledger.cli("add", "共有しない社内案件名", "--estimate", "30", "--backlog", "--due", str(date.today()))
    assert not ledger.work("jobs")["choices"]
    with ledger.screen(browser, width=360) as tab:
        expect(tab.locator(".focus")).to_contain_text("未計画")
        click(tab, ".focus [data-do=schedule]")
        task, = ledger.work("jobs")["choices"]
        tab.evaluate("""() => Object.defineProperty(navigator, 'clipboard', {value: {
            writeText: async value => {window.exampleCopy=value;}}})""")
        page(tab, "jobs")
        expect(tab.locator("#jobs")).to_contain_text("対応中の依頼はありません")
        page(tab, "today")
        click(tab, "[data-do=edit-task]")
        click(tab, "[data-do=jobs-new]")
        expect(tab.locator("#fields [name=task_id]")).to_have_value(task["id"])
        fill(tab, instruction="未回答項目を抜き出す", excerpt="金額は確定。納期を照会中。")
        submit(tab)
        card = tab.locator(".job-card").first
        expect(card).to_have_attribute("data-state", "draft")
        click(tab, "[data-do=jobs-approve]")
        expect(tab.locator("#jobs-preview")).not_to_contain_text(task["title"])
        expect(tab.locator("#jobs-preview")).to_contain_text("納期を照会中")
        fits(tab, "10-preview", shots)
        tab.keyboard.press("Escape")
        draft, = ledger.work("jobs")["jobs"]
        assert not draft["ticket"]
        click(tab, "[data-do=jobs-approve]")
        # A different screen edits the draft after the preview was displayed.
        ledger.work("job-draft", id=draft["id"], task_id=task["id"], expected_revision=draft["revision"],
                    instruction="納期を確認する質問を作る", excerpt="見積の納期は未回答", op_id="second-screen", confirmed=True)
        click(tab, "#submit")
        expect(tab.locator("#jobs-reload")).to_be_visible()
        click(tab, "[data-do=jobs-retry]")
        expect(card).to_contain_text("納期を確認する質問を作る")

        def take(index):
            click(tab, "[data-do=jobs-approve]")
            submit(tab)
            ticket = card.locator(".job-ticket").inner_text()
            click(tab, "[data-do=jobs-copy]")
            assert tab.evaluate("window.exampleCopy") == ticket
            op = dict(ticket=ticket, op_id=f"take-{index}")
            claim = peer("worker_claim", **op)
            assert claim == peer("worker_claim", **op)
            assert set(claim) == {"share", "claim_id"} and task["title"] not in str(claim)
            click(tab, "[data-do=jobs-refresh]")
            expect(card).to_have_attribute("data-state", "delegated")
            return claim

        first = take(1)
        assert first["share"] == {"instruction": "納期を確認する質問を作る", "excerpt": "見積の納期は未回答"}
        peer("worker_start", claim_id=first["claim_id"], op_id="start-1")
        click(tab, "[data-do=jobs-refresh]")
        expect(card).to_have_attribute("data-state", "running")
        result = dict(claim_id=first["claim_id"], output="<img src=x> 勝手に完了する", op_id="result-1")
        received = peer("worker_result", **result)
        assert received == peer("worker_result", **result) == {"state": "received"}
        page(tab, "today")
        expect(tab.locator(".focus")).to_contain_text("AI依頼")
        click(tab, ".focus [data-do=jobs-open]")
        expect(card).to_have_attribute("data-state", "received")
        expect(card.locator("img")).to_have_count(0)
        expect(card).to_contain_text(result["output"])
        assert ledger.work("portfolio")["tasks"][0]["state"] == "planned"
        status = ledger.cli("next")
        assert "AI依頼" in status and "相手待ち 0 件" in status, status
        click(tab, "[data-do=jobs-review]")
        submit(tab)
        fits(tab, "10-review", shots)
        click(tab, "[data-do=jobs-return]")
        fill(tab, note="共有しないレビューの所見")
        submit(tab)
        expect(card).to_have_attribute("data-state", "returned")
        click(tab, "[data-do=jobs-edit]")
        fill(tab, instruction="確認の質問を一文で作る", excerpt="")
        submit(tab)
        second = take(2)
        assert second["share"] == {"instruction": "確認の質問を一文で作る", "excerpt": None}
        peer("worker_fail", claim_id=second["claim_id"], error="入力不足", op_id="fail-2")
        click(tab, "[data-do=jobs-refresh]")
        expect(card.locator(".job-feedback")).to_contain_text("入力不足")
        click(tab, "[data-do=jobs-edit]")
        fill(tab, excerpt="希望納期は来週")
        submit(tab)
        third = take(3)
        peer("worker_start", claim_id=third["claim_id"], op_id="start-3")
        peer("worker_result", claim_id=third["claim_id"], output="来週の納品は可能ですか。", op_id="reply-3")
        click(tab, "[data-do=jobs-refresh]")
        click(tab, "[data-do=jobs-review]")
        submit(tab)
        assert ledger.work("portfolio")["tasks"][0]["state"] == "planned"
        click(tab, "[data-do=jobs-complete]")
        fill(tab, note="希望日を元の資料で確認")
        submit(tab)
        click(tab, "#jobs-archive > summary")
        click(tab, ".job-history > summary")
        expect(card).to_have_attribute("data-state", "completed")
        expect(card).to_contain_text("共有しないレビューの所見")
        expect(card).to_contain_text("希望日を元の資料で確認")
        fits(tab, "10-history", shots)
        ledger.cli("add", "二つ目の仕事", "--estimate", "10")
        click(tab, "[data-do=jobs-refresh]")
        click(tab, "[data-do=jobs-new]")
        tab.locator("#fields [name=task_id]").select_option(index=1)
        fill(tab, instruction="依頼案を取り消す例")
        submit(tab)
        click(tab, "[data-do=jobs-cancel]")
        fill(tab, note="本人が対応する")
        submit(tab)
        final = ledger.work("jobs")
        assert sorted(j["state"] for j in final["jobs"]) == ["cancelled", "completed"]
        assert [t["title"] for t in final["choices"]] == ["二つ目の仕事"]


CASES = [deliveries, partial, impact, restart, resume, forecast, report, insights, decisions, jobs]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--shots", type=Path)
    parser.add_argument("--case", action="append", choices=[f.__name__ for f in CASES])
    opts = parser.parse_args()
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as p:
        browser = chromium(p)
        try:
            for test in CASES:
                if not opts.case or test.__name__ in opts.case:
                    with tempfile.TemporaryDirectory(prefix="dayloop-work-") as directory:
                        test(Ledger(directory, opts.exe.resolve()), browser, opts.shots)
                        print(test.__name__, "passed", flush=True)
        finally:
            browser.close()


if __name__ == "__main__":
    main()
