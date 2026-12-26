"""Dayloop UX #1 and the end-to-end acceptance flow. Loopback and fake data only."""
import argparse
import json
import tempfile
from datetime import date, datetime, timedelta
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, click, fill, fits, page, ready, submit
from ux_close_smoke import counts, setup


def comparison(tab, trigger):
    with tab.expect_response(lambda r: r.url.endswith("/api") and r.request.method == "POST"
                             and r.request.post_data_json["action"] == "work_compare") as resp:
        trigger()
    view = resp.value.json()
    assert "error" not in view, view
    expect(tab.locator("#impact-result [data-choice]")).to_have_count(4)
    return view


def preview(ledger, browser, before, shots, demo):
    with ledger.screen(browser, "demo" if demo else "dashboard") as tab:
        if demo:
            ledger.attach_demo()
        elif tab.locator("#editor").is_visible():
            tab.keyboard.press("Escape")
        setup(tab, datetime.combine(date.today(), datetime.min.time()).replace(hour=15))
        tab.set_viewport_size({"width": 1280, "height": 720})
        original = ledger.work("portfolio")
        request = "今日15時10分までに契約書をレビューする 30分" if demo else "今日16時までに仕様書をレビューする 30分"
        click(tab, "#create")
        click(tab, "#fields [data-do=quick]")
        fill(tab, text=request)
        click(tab, "#submit")
        title = tab.locator("#fields [name=title]").input_value()
        assert tab.locator("#fields [name=min]").input_value() == "30"
        view = comparison(tab, lambda: click(tab, "#fields [data-do=compare]"))
        actual = tab.locator("#fields [name=requested_by]").input_value()
        result = {"input": request, **counts(tab), "title": title, "by": actual, "recommended": view["recommended"],
                  "max_safe_min": view["max_safe_min"], "date": date.today().isoformat(),
                  "start": tab.locator("#fields [name=start]").input_value()}
        assert ledger.work("portfolio") == original
        fits(tab, "impact-demo" if demo else "impact-normal", shots)
        if before:
            assert "までに" in title
            if demo:
                assert actual == "16:00" and view["recommended"] == "brief"
        else:
            assert "までに" not in title
            assert actual == ("15:10" if demo else "16:00")
            if demo:
                assert view["max_safe_min"] == 10
                assert not any(opt["safe"] for opt in view["options"])
                for key, delay in [("full", 20), ("brief", 5), ("later", 110)]:
                    expect(tab.locator(f"[data-choice={key}]")).to_contain_text(f"{delay}分超過")
                expect(tab.locator("[data-choice=full]")).to_contain_text("15分遅延")
                expect(tab.locator("[data-choice=brief]")).to_contain_text("期限内")
                shorter = comparison(tab, lambda: click(tab, "#try-short"))
                assert shorter["recommended"] == "brief"
                expect(tab.locator("[data-choice=brief]")).to_contain_text("15:10")
                expect(tab.locator("[data-choice=brief]")).to_contain_text("希望内")
                assert ledger.work("portfolio") == original
                result["shortened"] = counts(tab)
                click(tab, "#impact-inputs > summary")
                comparison(tab, lambda: fill(tab, requested_by="14:40"))
                expired = comparison(tab, lambda: click(tab, "#impact-now"))
                assert tab.locator("[name=requested_by]").input_value() == "14:40"
                assert not any(o["safe"] for o in expired["options"])
                comparison(tab, lambda: fill(tab, requested_by="15:12"))
                click(tab, "#back-entry")
                expect(tab.locator("[name=requested_at]")).to_have_value(f"{date.today()}T15:12")
                comparison(tab, lambda: click(tab, "#fields [data-do=compare]"))
                expect(tab.locator("[name=requested_by]")).to_have_value("15:12")
                tab.keyboard.press("Escape")
                expect(tab.locator("[name=requested_at]")).to_have_value(f"{date.today()}T15:12")
                click(tab, "#fields [data-do=discard-entry]")
                expect(tab.locator("#editor")).not_to_be_visible()
                click(tab, "#create")
                click(tab, "#fields [data-do=quick]")
                fill(tab, text="明日午前中に見積を確認 15分")
                click(tab, "#submit")
                click(tab, "#fields [data-do=compare]")
                expect(tab.locator("[name=requested_date]")).to_have_value(str(date.today()+timedelta(days=1)))
                expect(tab.locator("[name=requested_by]")).to_have_value("")
                expect(tab.locator("#impact-result [data-choice]")).to_have_count(0)
                assert ledger.work("portfolio") == original
            else:
                assert view["max_safe_min"] is None and not any(o["safe"] for o in view["options"])
                click(tab, "#check-calendar")
                expect(tab.locator("#dialog-title")).to_have_text("勤務枠と予定を確認")
                comparison(tab, lambda: click(tab, "#calendar-back"))
                if not tab.locator("#fields [name=title]").is_visible():
                    click(tab, "#impact-inputs summary")
                expect(tab.locator("#fields [name=title]")).to_have_value(title)
                expect(tab.locator("[name=requested_by]")).to_have_value("16:00")
                click(tab, "#back-entry")
                submit(tab)
                saved = ledger.work("portfolio")
                task, = saved["tasks"]
                assert task["due"] == str(date.today()) and task["estimate_min"] == 30
                assert saved["requested_at"][task["id"]] == f"{date.today()}T16:00"
                expect(tab.locator("#body")).to_contain_text("回答希望")
        return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--before", action="store_true")
    parser.add_argument("--shots", type=Path)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    if args.shots:
        args.shots.mkdir(exist_ok=True, parents=True)
    results = []
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        try:
            for demo in [True, False]:
                with tempfile.TemporaryDirectory(prefix="dayloop-impact-") as root:
                    results.append(preview(Ledger(root, exe), browser, args.before, args.shots, demo))
        finally:
            browser.close()
    summary = json.dumps(results, ensure_ascii=False, indent=2)
    if args.shots:
        (args.shots / "impact-metrics.json").write_text(summary, encoding="utf-8")
    print(summary)


if __name__ == "__main__":
    main()
