"""Cross-check the top decision against unscheduled requests and pending submissions."""

import argparse
import hashlib
import re
import tempfile
import traceback
from datetime import datetime, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ux_close_smoke import VIEWPORT, at, sample_delivery, setup, shift, sql
from ux_entry_smoke import tasks
from work_smoke import Ledger, click, fill, fits, page


def request_only(ledger, browser):
    today = shift(ledger)
    wanted = f"{today}T15:05"
    title = "依頼資料を見直す"
    ledger.work("entry", date=str(today), title=title, estimate_min=10, backlog=True,
                requested_at=wanted, op_id="request-only", confirmed=True)
    original, = tasks(ledger)
    assert original["due"] is None and original["plan_date"] is None
    assert original["state"] == "backlog" and original["estimate_min"] == 10
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, at(today, 15))
        assert tab.evaluate("data.planning_at.slice(11,16)") == "15:00"
        decision = tab.evaluate("data.brief.decision")
        focus = tab.locator("#body .focus").first
        text = focus.inner_text()
        print("request-only at 15:00", decision["kind"], repr(text), flush=True)
        assert decision["kind"] == "restore" and decision["id"] == original["id"]
        expect(focus).to_be_in_viewport()
        assert title in text and "未計画" in text
        assert re.search(r"回答希望[^。\n]*15:05", text)
        assert not re.search(r"期限[はが：:\s]*(?:本日|今日|\d+[年/月-]|超過)", text)
        assert not re.search(r"期限(?:を過ぎ|を超え|切れ)", text)
        assert tasks(ledger) == [original]
        fits(tab, "request-only focus", None)
        click(tab, f"#body .focus [data-do=schedule][data-id='{original['id']}']")
        saved, = tasks(ledger)
        assert saved == dict(original, state="planned", plan_date=str(today))
        assert ledger.work("portfolio")["requested_at"][saved["id"]] == wanted


def deferred_and_verify(ledger, browser):
    today = shift(ledger)
    first = sample_delivery(ledger, today - timedelta(days=1), "A社")
    second = sample_delivery(ledger, today, "B社")
    memo = "受付控えと宛先を照合する"
    revisit = at(today, 15, 30)
    when = revisit.strftime("%Y-%m-%dT%H:%M")
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        setup(tab, at(today, 15))
        assert tab.evaluate("data.planning_at.slice(11,16)") == "15:00"
        click(tab, "#body [data-do=closure]")
        check = f"[data-do=delivery-check][data-id='{first['id']}']"
        if not tab.locator("#fields " + check).is_visible():
            click(tab, "#fields .submission-panel details summary")
        click(tab, "#fields " + check)
        expect(tab.locator("#fields [name=next_check]")).to_have_value(when)
        fill(tab, action=memo)
        click(tab, "#submit")
        expect(tab.locator("#fields .submission-panel")).to_contain_text(memo)
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        existing = ledger.work("portfolio")["deliveries"]
        held = {d["id"]: d for d in existing}
        assert len(held) == 2 and all(d["status"] == "open" for d in existing)
        assert held[second["id"]]["revision"] == second["revision"]
        for d in (first, second):
            assert held[d["id"]]["deadline"] == d["deadline"]
        follow = held[first["id"]]["follow_up"]
        assert datetime.fromisoformat(follow["next_check"].replace("Z", "+00:00")) == revisit
        assert follow["action"] == memo and not held[second["id"]].get("follow_up")
        assert not sql(ledger, "SELECT closed_at FROM days WHERE closed_at IS NOT NULL")
        decision = tab.evaluate("data.brief.decision")
        panel = tab.locator("#pending-submit")
        active = tab.evaluate("data.submission_checks.map(d => d.recipient)")
        print("pending at 15:00", decision["kind"], decision["title"], "checks", active,
              "panel", panel.count(), "next", "15:30", flush=True)
        assert decision["kind"] == "verify" and decision["id"] == second["id"]
        assert set(active) == {"A社", "B社"}
        expect(tab.locator("#body .focus").first).to_contain_text("B社")
        assert panel.count() == 1, "Missing pending items while another delivery needs verification"
        expect(panel).to_be_visible()
        expect(panel).to_contain_text("2件")
        # The first action belongs to B. Opening and cancelling it must not
        # reuse or rewrite the note stored for A.
        click(tab, f"#body .focus [data-do=delivery-check][data-id='{second['id']}']")
        expect(tab.locator("#fields")).to_contain_text("B社")
        expect(tab.locator("#fields [name=action]")).to_have_value("")
        tab.keyboard.press("Escape")
        expect(tab.locator("#editor")).to_be_hidden()
        for d in (first, second):
            row = panel.locator(f".submit-line:has([data-id='{d['id']}'])")
            if not row.is_visible():
                click(tab, "#pending-submit details summary")
            expect(row).to_be_visible()
            expect(row).to_contain_text(d["recipient"])
            expect(row).to_contain_text("17:00")
            if d is first:
                for label in ("期限経過", "15:30", memo):
                    expect(row).to_contain_text(label)
            else:
                expect(row).not_to_contain_text(memo)
        fits(tab, "simultaneous submission checks", None)
        page(tab, "inbox")
        page(tab, "today")
        expect(panel).to_contain_text(memo)
        if not tab.locator("#pending-submit " + check).is_visible():
            click(tab, "#pending-submit details summary")
        click(tab, "#pending-submit " + check)
        expect(tab.locator("#fields [name=next_check]")).to_have_value(when)
        expect(tab.locator("#fields [name=action]")).to_have_value(memo)
        tab.keyboard.press("Escape")
        assert ledger.work("portfolio")["deliveries"] == existing
        assert sql(ledger, "SELECT action FROM work_changes WHERE kind='delivery' ORDER BY seq") == [
            ("create",), ("create",), ("follow_up",)]


CASES = {"request-only": request_only, "pending": deferred_and_verify}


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
                    with tempfile.TemporaryDirectory(prefix="dayloop-attention-") as root:
                        CASES[name](Ledger(root, exe), browser)
                    print(name, "passed", flush=True)
                except Exception:
                    failed.append(name)
                    print(name, re.sub(r"https?://\S+", "[local]", traceback.format_exc()), flush=True)
        finally:
            browser.close()
    if failed:
        raise SystemExit("Failed attention checks: " + ", ".join(failed))


if __name__ == "__main__":
    main()
