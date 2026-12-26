"""Run the same 10 workflows on two local binaries, each in its own ledger."""
import argparse
import hashlib
import json
import tempfile
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

from playwright.sync_api import sync_playwright

import ux_close_smoke as closing
import ux_entry_smoke as entry
import ux_impact_smoke as impact
import ux_reply_smoke as reply
from work_smoke import Ledger


def stamp():
    return datetime.now().astimezone().isoformat(timespec="milliseconds")


def judgments(ledger, browser, before, wanted):
    """Measure each deadline independently, including a manually chosen 10-minute scope."""
    from playwright.sync_api import expect
    from work_smoke import click, fill
    from datetime import date, time

    phrase = "15時10分" if wanted == "15:10" else "16時"
    text = f"今日{phrase}までに契約書をレビューする 30分"
    rows = []
    with ledger.screen(browser, "demo") as tab:
        ledger.attach_demo()
        closing.setup(tab, datetime.combine(date.today(), time(15)))
        tab.set_viewport_size({"width": 1280, "height": 720})
        original = ledger.work("portfolio")
        click(tab, "#create")
        click(tab, "#fields [data-do=quick]")
        fill(tab, text=text)
        click(tab, "#submit")
        view = impact.comparison(tab, lambda: click(tab, "#fields [data-do=compare]"))
        actual = tab.locator("#fields [name=requested_by]").input_value()
        assert tab.locator("#fields [name=start]").input_value() == "15:00"
        for choice, minutes in ([("full", 30), ("brief", 15), ("brief", 10)]
                                if wanted == "15:10" else [("brief", 15)]):
            if minutes == 10:
                if tab.locator("#impact-inputs:not([open])").count():
                    click(tab, "#impact-inputs summary")
                view = impact.comparison(tab, lambda: fill(tab, brief_min="10"))
            option = next(t for t in view["options"] if t["choice"] == choice)
            assert option["minutes"] == minutes and option["start"] == "15:00"
            assert option["end"] == f"15:{minutes:02d}"
            d, = option["deadlines"]
            card = tab.locator(f'[data-choice="{choice}"]')
            expect(card).to_contain_text(option["end"])
            expect(card).to_contain_text(d["finish"])
            visible = card.inner_text()
            warned = "希望時刻までに終わりません" in visible or "分超過" in visible
            expected_late = max(0, minutes - (10 if wanted == "15:10" else 60))
            expected_finish = "17:15" if minutes == 30 else "16:00"
            assert d["finish"] == expected_finish
            assert d["late_min"] == (15 if minutes == 30 else 0)
            assert ("15分遅延" in visible) == (minutes == 30)
            safe = not expected_late and minutes < 30
            if not before:
                assert option["answer_late_min"] == expected_late
                assert actual == wanted and warned == bool(expected_late) and option["safe"] == safe
                assert ("おすすめ" in visible) == safe
            rows.append({"requested": wanted, "shown": actual, "minutes": minutes,
                         "answer": option["end"], "delivery": d["finish"], "late_alarm": warned,
                         "expected_answer_late_min": expected_late,
                         "alarm_correct": warned == bool(expected_late),
                         "safe": option["safe"], "safe_correct": option["safe"] == safe,
                         "recommended": "おすすめ" in visible})
        assert ledger.work("portfolio") == original
    return rows


def run(exe, before, dest, judgments_only):
    label = "before" if before else "after"
    dest = dest / label
    dest.mkdir(parents=True, exist_ok=True)
    result = {"before": before, "binary_sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
    # Run the cases that use the real service clock first. The others use the
    # built-in exercise clock for planning. Neither changes the host clock.
    cases = [
        ("03", closing.snooze, ()), ("04", entry.registration, ()),
        ("05", entry.switching, ()), ("06", entry.keyboard, ()),
        ("08", entry.carry, ()), ("10", reply.report, ()),
        ("01-normal", impact.preview, (False,)), ("01-demo", impact.preview, (True,)),
        ("02", closing.end_of_day, ()), ("07-pc", entry.comparison, (entry.DESKTOP,)),
        ("07-phone", entry.comparison, (entry.PHONE,)), ("09", reply.reply, ()),
    ]
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        result["browser"] = browser.version
        try:
            if judgments_only:
                results = []
                for wanted in ("15:10", "16:00"):
                    with tempfile.TemporaryDirectory(prefix="dayloop-check-") as root:
                        results.extend(judgments(Ledger(root, exe), browser, before, wanted))
                result["cases"] = results
                result["alarms"] = sum(x["alarm_correct"] for x in results)
                result["joint"] = sum(x["safe_correct"] for x in results)
                (dest / "judgments.json").write_text(
                    json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
                print(label, "correct response warnings", result["alarms"], "correct joint checks", result["joint"])
                return result
            for name, case, extra in cases:
                with tempfile.TemporaryDirectory(prefix="dayloop-pair-") as root:
                    ledger = Ledger(root, exe)
                    started = stamp()
                    if case is impact.preview:
                        data = case(ledger, browser, before, dest, *extra)
                    else:
                        data = case(ledger, browser, dest, before, *extra)
                    result[name] = {"start": started, "end": stamp(), "observed": data}
                    (dest / "measures.json").write_text(
                        json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
                    print(label, name, started, result[name]["end"], flush=True)
        finally:
            browser.close()
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--judgments-only", action="store_true",
                        help="Compare the 4 scripted deadline judgments on the 15:00 exercise clock")
    args = parser.parse_args()
    with ThreadPoolExecutor(max_workers=2) as pool:
        jobs = [pool.submit(run, binary.resolve(strict=True), before, args.out, args.judgments_only)
                for before, binary in [(True, args.before), (False, args.after)]]
        old, new = [job.result() for job in jobs]
    assert old["browser"] == new["browser"] and old["binary_sha256"] != new["binary_sha256"]


if __name__ == "__main__":
    main()
