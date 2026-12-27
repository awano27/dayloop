"""Measure Dayloop 2.1 entry, keyboard use, comparison and return from a break."""
import argparse
import hashlib
import json
import sqlite3
import tempfile
from contextlib import closing
from datetime import date, datetime, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from work_smoke import Ledger, click, fits, ready


DESKTOP = (1280, 720)
PHONE = (390, 844)
SENTENCE = "明日までに見積書を確認する 20分"


def reader(ledger):
    db = (ledger.home / "dayloop.db").resolve(strict=True)
    assert db.parent.parent == ledger.root.resolve()
    conn = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
    conn.row_factory = sqlite3.Row
    return closing(conn)


def tasks(ledger):
    with reader(ledger) as conn:
        return [dict(row) for row in conn.execute(
            "SELECT id,title,estimate_min,due,state,plan_date,carried_count,carried_from,"
            "state_reason FROM tasks ORDER BY rowid")]


def screenshot(tab, shots, name):
    fits(tab, name, None)
    if shots:
        tab.screenshot(path=str(shots / f"entry-{name}.png"), animations="disabled")


def measure(tab, size=DESKTOP):
    """Count button clicks and changed fields, not individual keystrokes or mouse-downs."""
    tab.set_viewport_size({"width": size[0], "height": size[1]})
    tab.clock.set_fixed_time(datetime.combine(date.today(), datetime.min.time()).replace(hour=15))
    tab.evaluate("""() => {
        Object.defineProperty(navigator, 'clipboard', {value:{
            writeText: async s => { window.testClipboard = s; }
        }});
    }""")
    if tab.locator("#editor").is_visible():
        expect(tab.locator("#dialog-title")).to_have_text("Dayloop を始める")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
    expect(tab.locator("nav [aria-current]")).to_have_attribute("data-id", "today")
    tab.evaluate("""() => {
        const m = window.entryMeasures = {
            size:[innerWidth,innerHeight], date:data.date, planning_at:data.planning_at,
            clicks:[], entries:[], selections:[], screens:['今日']
        };
        document.addEventListener('click', event => {
            const b = event.target.closest('button,summary');
            if (b && event.isTrusted) m.clicks.push(b.innerText.trim());
        }, true);
        document.addEventListener('input', event => {
            const t=event.target;
            if (t.matches('select,input[type=radio],input[type=checkbox]'))
                m.selections.push(t.name || t.id);
            else if (t.matches('textarea,input')) m.entries.push(t.name || t.id);
        },true);
        const editor = document.querySelector('#editor');
        new MutationObserver(() => {
            const active=editor.open ? document.querySelector('#dialog-title').textContent
                                    : document.querySelector('nav [aria-current]').innerText.trim();
            if (active !== m.screens.at(-1)) m.screens.push(active);
        }).observe(editor,{subtree:true,childList:true,attributes:true,attributeFilter:['open']});
    }""")


def totals(tab):
    m = tab.evaluate("window.entryMeasures")
    return dict(m, buttons=len(m["clicks"]), inputs=len(m["entries"]),
                transitions=len(m["screens"]) - 1)


def values(tab):
    return {k: tab.locator(f"#fields [name={k}]").input_value() for k in ("title", "min", "due")}


def registration(ledger, browser, shots, before):
    with ledger.screen(browser) as tab:
        measure(tab)
        assert not tasks(ledger)
        if before:
            click(tab, "#body [data-do=new]")
            click(tab, "#fields [data-do=quick]")
            tab.locator("#fields [name=text]").fill(SENTENCE)
            click(tab, "#submit")
        else:
            tab.locator("#today-line").fill(SENTENCE)
            click(tab, "[data-do=preview-entry]")
        expect(tab.locator("#dialog-title")).to_have_text("仕事の下書きを確認")
        tomorrow = str(date.today() + timedelta(days=1))
        draft = values(tab)
        assert draft == {"title": "見積書を確認する", "min": "20", "due": tomorrow}, draft
        assert not tasks(ledger)
        screenshot(tab, shots, "04-preview")
        click(tab, "#submit")
        expect(tab.locator("#editor")).to_be_hidden()
        saved, = tasks(ledger)
        assert (saved["title"], saved["estimate_min"], saved["due"], saved["state"]) == (
            draft["title"], 20, tomorrow, "planned")
        m = totals(tab)
        assert m["buttons"] == (4 if before else 2) and m["inputs"] == 1, m
        if not before:
            expect(tab.locator("#today-line")).to_have_value("")
            expect(tab.locator("[data-do=preview-entry]")).to_be_disabled()
        m.update(draft=draft, before_save=0, saved=1, started=False)
        return m


def entry_guards(ledger, browser, shots, before, case):
    """Each edge case starts with an independent empty Today page."""
    with ledger.screen(browser, width=PHONE[0]) as tab:
        measure(tab, PHONE)
        line, preview = tab.locator("#today-line"), tab.locator("[data-do=preview-entry]")
        editor = tab.locator("#editor")
        actions = []

        def record(req):
            if req.method == "POST" and req.url.endswith("/api"):
                actions.append(req.post_data_json["action"])

        def unsaved():
            ready(tab)
            assert not tasks(ledger)
            with reader(ledger) as conn:
                assert conn.execute("SELECT count(*) FROM commitments").fetchone()[0] == 0

        tab.on("request", record)
        if case == "invalid":
            for text in ("", " 　 "):
                line.fill(text)
                expect(preview).to_be_disabled()
                line.press("Enter")
                unsaved()
                expect(editor).to_be_hidden()
            assert "parse_entry" not in actions
            invalid = "見積書を確認する 0分"
            line.fill(invalid)
            click(tab, "[data-do=preview-entry]")
            expect(tab.locator("#line-message")).to_contain_text("見積")
            expect(line).to_have_value(invalid)
            expect(line).to_be_focused()
            expect(editor).to_be_hidden()
            screenshot(tab, shots, "04-invalid")
            click(tab, "#refresh")
            expect(line).to_have_value(invalid)
            line.fill(SENTENCE)
            click(tab, "[data-do=preview-entry]")
            expect(tab.locator("#fields [name=title]")).to_have_value("見積書を確認する")
            tab.keyboard.press("Escape")
            expect(editor).to_be_hidden()
            expect(line).to_have_value(SENTENCE)
        elif case == "ime":
            line.fill(SENTENCE)
            # Exercise both native key flags and the composition sequence
            # used by platforms where Enter itself has isComposing=false.
            line.evaluate("""el => {
                for (const extra of [{isComposing:true},{keyCode:229},{repeat:true}])
                    el.dispatchEvent(new KeyboardEvent('keydown',
                        {key:'Enter',bubbles:true,cancelable:true,...extra}));
                el.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
            }""")
            line.press("Enter")
            line.evaluate("""el => el.dispatchEvent(
                new CompositionEvent('compositionend',{bubbles:true}))""")
            unsaved()
            assert "parse_entry" not in actions, actions
            expect(editor).to_be_hidden()
            # Holding Enter while focus moves to the draft cannot submit it.
            preview.focus()
            tab.keyboard.down("Enter")
            expect(editor).to_be_visible()
            tab.keyboard.down("Enter")
            tab.keyboard.up("Enter")
            expect(editor).to_be_visible()
            assert actions.count("parse_entry") == 1
            title = tab.locator("#fields [name=title]")
            title.evaluate("""el => el.dispatchEvent(
                new CompositionEvent('compositionstart',{bubbles:true}))""")
            title.press("Enter")
            unsaved()
            expect(editor).to_be_visible()
            title.evaluate("""el => el.dispatchEvent(
                new CompositionEvent('compositionend',{bubbles:true}))""")
            assert "work_entry" not in actions
        elif case == "slow":
            corrected = "明日までに契約書を確認する 25分"

            def edit_while_pending(route):
                if route.request.method == "POST" and route.request.post_data_json["action"] == "parse_entry":
                    expect(tab.locator("body")).to_have_attribute("aria-busy", "true")
                    line.fill(corrected)
                route.fallback()

            tab.route("**/api", edit_while_pending)
            line.fill(SENTENCE)
            click(tab, "[data-do=preview-entry]")
            tab.unroute("**/api", edit_while_pending)
            expect(line).to_have_value(corrected)
            expect(editor).to_be_hidden()
            unsaved()
            click(tab, "[data-do=preview-entry]")
            expect(tab.locator("#fields [name=title]")).to_have_value("契約書を確認する")
            expect(tab.locator("#fields [name=min]")).to_have_value("25")
        elif case == "repeated":
            line.fill(SENTENCE)
            preview.dblclick()
            expect(editor).to_be_visible()
            unsaved()
            assert actions.count("parse_entry") == 1, actions
            title = "修正後の見積書を確認する"
            due = str(date.today() + timedelta(days=2))
            for name, text in (("title", title), ("min", "25"), ("due", due)):
                tab.locator(f"#fields [name={name}]").fill(text)
            unsaved()
            tab.locator("#submit").dblclick()
            ready(tab)
            expect(editor).to_be_hidden()
            saved, = tasks(ledger)
            assert (saved["title"], saved["estimate_min"], saved["due"], saved["state"]) == (
                title, 25, due, "planned")
            assert actions.count("work_entry") == 1, actions
            return dict(totals(tab), before_save=0, saves=1, started=False)
        else:
            raise ValueError(case)
        unsaved()
        return dict(totals(tab), previews=actions.count("parse_entry"), saves=0)


def switching(ledger, browser, shots, before):
    with ledger.screen(browser) as tab:
        measure(tab)
        click(tab, "#create")
        fields = {"title": "A社の見積条件を確認", "min": "25",
                  "due": str(date.today() + timedelta(days=2))}
        for name, text in fields.items():
            tab.locator(f"#fields [name={name}]").fill(text)
        assert values(tab) == fields
        click(tab, "#fields [data-do=quick]")
        click(tab, "#editor footer [data-do=cancel]")
        if before:
            expect(tab.locator("#editor")).to_be_hidden()
            click(tab, "#create")
        restored = values(tab)
        lost = [name for name, text in fields.items() if restored[name] != text]
        assert len(lost) == (3 if before else 0)
        assert not tasks(ledger)
        screenshot(tab, shots, "05-return")
        for name in lost:
            tab.locator(f"#fields [name={name}]").fill(fields[name])
        click(tab, "#submit")
        expect(tab.locator("#editor")).to_be_hidden()
        saved, = tasks(ledger)
        assert (saved["title"], saved["estimate_min"], saved["due"]) == (
            fields["title"], 25, fields["due"])
        return dict(totals(tab), original=fields, restored=restored, repeated_inputs=len(lost),
                    before_save=0, saved=1)


def keyboard(ledger, browser, shots, before):
    with ledger.screen(browser) as tab:
        measure(tab)
        # Saving replaces the empty-state button. The permanent header button
        # follows a different focus route and would hide the regression.
        click(tab, "#body [data-do=new]")
        tab.locator("#fields [name=title]").fill("見積書を確認する")
        tab.locator("#fields [name=min]").fill("20")
        click(tab, "#submit")
        expect(tab.locator("#editor")).to_be_hidden()
        saved, = tasks(ledger)
        assert saved["state"] == "planned"
        tab.wait_for_function("() => document.activeElement !== document.body")
        m = totals(tab)
        m["focus_after_registration"] = tab.evaluate(
            "document.activeElement.innerText.trim().slice(0,100)")
        screenshot(tab, shots, "06-focus")
        for count in range(50):
            if tab.evaluate("""id => document.activeElement.dataset.id === id &&
                    document.activeElement.innerText.includes('開始する')""", saved["id"]):
                break
            tab.keyboard.press("Tab")
        else:
            raise AssertionError("No keyboard route to start the saved original task")
        assert (count == 13 if before else count <= 2), count
        screenshot(tab, shots, "06-start")
        assert tasks(ledger) == [saved]
        tab.keyboard.press("Enter")
        ready(tab)
        started, = tasks(ledger)
        assert started["id"] == saved["id"] and started["state"] == "in_progress"
        return dict(m, tabs_to_start=count, started_with="Enter", started_once=True)


def comparison(ledger, browser, shots, before, size):
    with ledger.screen(browser, "demo", width=size[0]) as tab:
        ledger.attach_demo()
        measure(tab, size)
        with reader(ledger) as conn:
            def version():
                return conn.execute("PRAGMA data_version").fetchone()[0]
            start = version()
            click(tab, "#body [data-do=compare-candidate]")
            cards = tab.locator("#impact-result [data-choice]")
            expect(cards).to_have_count(4)
            tab.evaluate("Promise.all(document.getAnimations().map(a => a.finished))")
            positions = cards.evaluate_all("""cards => cards.map(card => {
                const radio = card.querySelector('[type=radio]');
                const r = radio.getBoundingClientRect();
                const d = card.closest('dialog').getBoundingClientRect();
                const visible = r.left>=Math.max(0,d.left) && r.right<=Math.min(innerWidth,d.right)
                    && r.top>=Math.max(0,d.top) && r.bottom<=Math.min(innerHeight,d.bottom)
                    && document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)===radio;
                return {choice:card.dataset.choice, recommended:card.innerText.includes('おすすめ'),
                        top:Math.round(r.top), visible};
            })""")
            visible = [item["choice"] for item in positions if item["visible"]]
            if before:
                assert len(visible) == (4 if size == DESKTOP else 0), positions
            else:
                assert "brief" in visible and positions[0]["recommended"], positions
                if size == DESKTOP:
                    assert len(visible) == 4, positions
                expect(tab.locator("#impact-advice")).to_contain_text("最大15分")
                expect(tab.locator("#impact-advice")).to_contain_text("150分")
            screenshot(tab, shots, f"07-{size[0]}")
            m = totals(tab)
            tab.locator("#impact-result [data-choice=brief] [type=radio]").check()
            expect(tab.locator("#reply-box")).to_be_visible()
            assert version() == start
            return dict(m, choices=positions, visible=len(visible), selection_wrote=False)


def carry(ledger, browser, shots, before, manual=False):
    today = date.today()
    original = today - timedelta(days=5)
    due = str(today + timedelta(days=2))
    ledger.cli("add", "見積条件を確認する", "--date", str(original), "--estimate", "25",
               "--due", due)
    ledger.work("day", date=str(today), start="09:00", end="18:00", busy=[], off=False,
                expected_revision=0, op_id="return-shift", confirmed=True)
    with ledger.screen(browser) as tab:
        measure(tab)
        old, = tasks(ledger)
        if not tab.locator("#previous-days").evaluate("d=>d.open"):
            click(tab, "#previous-days summary")
        click(tab, f"#previous-days [data-do=closure][data-id='{original}']")
        tab.locator("#task-action").select_option("carry_over")
        reason = "休暇から復帰"
        tab.locator("#fields [name=reason]").fill(reason)
        if before:
            expect(tab.locator("#fields [name=to]")).to_have_value("")
        else:
            expect(tab.locator("#carry-options [value=today]")).to_be_checked()
            expect(tab.locator("#carry-state")).to_contain_text(f"{today.day}日")
            expect(tab.locator("#carry-options")).to_contain_text("空き")
        if manual:
            if not before:
                tab.locator("#carry-preview [value=manual]").check()
            tab.locator("#fields [name=to]").fill(str(today))
            if not before:
                expect(tab.locator("#submit")).to_be_enabled()
        suffix = "-manual" if manual else ""
        screenshot(tab, shots, f"08-target{suffix}")
        assert tasks(ledger) == [old]
        click(tab, "#submit")
        expect(tab.locator("#dialog-title")).to_have_text("この日の記録を確定")
        src, new = tasks(ledger)
        assert (src["state"], src["state_reason"]) == ("carried", reason)
        assert (new["carried_from"], new["carried_count"], new["due"], new["estimate_min"]) == (
            src["id"], 1, due, 25)
        target = original + timedelta(days=1)
        while target.weekday() >= 5:
            target += timedelta(days=1)
        assert new["plan_date"] == str(target if before and not manual else today), new
        screenshot(tab, shots, f"08-result{suffix}")
        return dict(totals(tab), rows=2, from_date=src["plan_date"], to_date=new["plan_date"],
                    reason=src["state_reason"], carried_count=new["carried_count"],
                    due=new["due"], estimate_min=new["estimate_min"], lineage_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--before", action="store_true", help="Check the original 2.0 behavior")
    parser.add_argument("--case", action="append", choices=("04", "05", "06", "07", "08"))
    parser.add_argument("--shots", type=Path, help="Optional screenshot and JSON directory")
    opts = parser.parse_args()
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    exe = opts.exe.resolve(strict=True)
    report = {"exe_sha256": hashlib.sha256(exe.read_bytes()).hexdigest(),
              "before": opts.before, "local_time": datetime.now().astimezone().isoformat()}
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        report["chromium"] = browser.version
        try:
            cases = [("04", registration, ())]
            if not opts.before:
                cases.extend(("04_" + key, entry_guards, (key,))
                             for key in ("invalid", "ime", "slow", "repeated"))
            cases.extend([
                ("05", switching, ()), ("06", keyboard, ()),
                ("07_pc", comparison, (DESKTOP,)), ("07_mobile", comparison, (PHONE,)),
                ("08", carry, ()), ("08_manual", carry, (True,)),
            ])
            for name, case, extra in cases:
                if opts.case and name[:2] not in opts.case:
                    continue
                with tempfile.TemporaryDirectory(prefix="dayloop-entry-") as root:
                    report[name] = case(Ledger(root, exe), browser, opts.shots, opts.before, *extra)
                    print(name, json.dumps(report[name], ensure_ascii=False), flush=True)
        finally:
            browser.close()
    if opts.shots:
        (opts.shots / "entry-metrics.json").write_text(
            json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
