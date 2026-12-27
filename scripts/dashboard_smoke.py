"""End-to-end dashboard test with a temporary ledger and a loopback-only browser."""
import argparse
from datetime import datetime, timezone
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright


def verify_launches(exe, env, shots):
    """Both the sample and the first launch use fresh, disposable directories."""
    with tempfile.TemporaryDirectory(prefix="dayloop-first-") as directory:
        isolated = dict(env, DAYLOOP_HOME=str(Path(directory, "empty")), TEMP=directory, TMP=directory)
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)
            for command in ("demo", "dashboard"):
                proc = subprocess.Popen([exe, command, "--no-open"], stdout=subprocess.PIPE,
                                        cwd=directory, env=isolated, encoding="utf-8")
                try:
                    url = proc.stdout.readline().strip()
                    assert url.startswith("http://127.0.0.1:")
                    tab = browser.new_page(locale="ja-JP")
                    tab.set_default_timeout(5000)
                    tab.route("**/*", lambda r: r.continue_() if r.request.url.startswith(
                        url.split("#")[0]) else r.abort())
                    tab.goto(url, wait_until="networkidle")
                    if command == "demo":
                        expect(tab.locator("#body")).to_contain_text("デモモード")
                        expect(tab.locator("#body")).to_contain_text("仕様書の変更点をレビューする")
                        assert not Path(isolated["DAYLOOP_HOME"]).exists()
                        if shots:
                            tab.set_viewport_size({"width": 1390, "height": 1180})
                            tab.screenshot(path=str(shots / "demo.png"), full_page=True)
                            tab.locator("nav [data-id=retro]").click()
                            expect(tab.locator(".review")).to_contain_text("前週との比較")
                            tab.screenshot(path=str(shots / "demo-weekly.png"), full_page=True)
                        tab.locator("nav [data-id=inbox]").click()
                        expect(tab.locator("[data-do=sync]")).to_have_count(0)
                    else:
                        expect(tab.locator("#editor")).to_be_visible()
                        tab.get_by_role("button", name="ローカルで始める").click()
                        expect(tab.locator("#editor")).not_to_be_visible()
                        assert Path(isolated["DAYLOOP_HOME"], "permissions.toml").exists()
                        tab.locator("[data-do=new]").first.click()
                        tab.locator("[name=title]").fill("相手待ちで終業する例")
                        tab.locator("#submit").click()
                        expect(tab.locator("#editor")).not_to_be_visible()
                        tab.locator(".focus [data-do=new-wait]").click()
                        tab.locator("[name=who]").fill("取引先")
                        tab.locator("[name=evidence]").fill("サンプル依頼")
                        tab.locator("#submit").click()
                        expect(tab.locator("#editor")).not_to_be_visible()
                        expect(tab.locator(".focus")).to_contain_text("返答を待っています")
                        tab.locator("[data-do=closure]").click()
                        expect(tab.locator("#task-action option[value=finish_task]")).to_have_count(0)
                        tab.locator("#task-action").select_option("continue_waiting")
                        tab.locator("#submit").click()
                        expect(tab.locator("#dialog-title")).to_have_text("今日の記録を確定")
                        tab.locator("#submit").click()
                        expect(tab.locator("#editor")).not_to_be_visible()
                        expect(tab.locator(".focus")).to_contain_text("終了しました")
                        expect(tab.locator(".progress")).to_contain_text("0 / 1")
                        expect(tab.locator("#body")).to_contain_text("相手待ち継続")
                        assert len(list(Path(isolated["DAYLOOP_HOME"], "days").glob("*.md"))) == 1
                    tab.locator(".dock [data-do=quit]").click()
                    tab.locator("#submit").click()
                    assert proc.wait(timeout=5) == 0
                    tab.close()
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                        proc.wait(timeout=5)
            browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--shots", type=Path, help="optional output folder for synthetic screenshots")
    opts = parser.parse_args()
    exe = opts.exe.resolve()
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="dayloop-ui-") as d:
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
        env.update(DAYLOOP_HOME=d, PATH="")
        verify_launches(exe, env, opts.shots)

        def run(*args):
            return subprocess.run([exe, *args], check=True, cwd=d, env=env, capture_output=True,
                                  encoding="utf-8", timeout=10).stdout

        for name, minutes in [("見積書を確認する", 30), ("新機能の設計書をまとめる", 60)]:
            run("add", name, "--estimate", str(minutes))
        run("candidates", "add", "レビューの依頼 <img src=x>", "--source", "manual")
        daemon = subprocess.Popen([exe, "dashboard", "--no-open"], stdout=subprocess.PIPE,
                                  cwd=d, env=env, encoding="utf-8")
        try:
            launch_url = daemon.stdout.readline().strip()
            assert launch_url.startswith("http://127.0.0.1:")
            with sync_playwright() as p:
                browser = p.chromium.launch(headless=True)
                tab = browser.new_page(viewport={"width": 1366, "height": 900}, locale="ja-JP")
                tab.set_default_timeout(5000)
                errors = []
                tab.on("pageerror", lambda err: errors.append(str(err)))
                tab.route("**/*", lambda r: r.continue_() if r.request.url.startswith(
                    launch_url.split("#")[0]) else r.abort())
                tab.goto(launch_url, wait_until="networkidle")
                assert "#" not in tab.url
                assert not errors, errors
                expect(tab.locator(".focus")).to_contain_text("見積書を確認する")

                def button(name):
                    tab.get_by_role("button", name=name, exact=True).click()

                def click(selector):
                    tab.wait_for_selector("body:not([aria-busy])", state="attached")
                    tab.locator(selector).first.click()

                def submit():
                    click("#submit")
                    expect(tab.locator("#editor")).not_to_be_visible()

                def shot(name, width):
                    tab.set_viewport_size({"width": width, "height": 900})
                    tab.wait_for_timeout(100)
                    assert tab.evaluate("document.documentElement.scrollWidth<=innerWidth"), name
                    if opts.shots:
                        tab.screenshot(path=str(opts.shots / (name + ".png")), full_page=True)

                click("nav [data-id=settings]")
                button("ローカルのみで使う")
                submit()
                click("nav [data-id=inbox]")
                expect(tab.locator("#body")).to_contain_text("<img src=x>")
                assert not tab.locator("#body img").count()
                Path(d, "inbox").mkdir(exist_ok=True)
                Path(d, "inbox", "会議.md").write_text("TODO: 会議資料の確認\n", encoding="utf-8")
                click("[data-do=sync]")
                expect(tab.locator("#fields")).to_contain_text("外部の取込元　なし")
                click("#submit")
                expect(tab.locator("#dialog-title")).to_have_text("取込結果")
                expect(tab.locator("#fields")).to_contain_text("新しい候補 1件")
                submit()
                expect(tab.locator("#body")).to_contain_text("会議資料の確認")
                tab.locator(".item").filter(has_text="会議資料の確認").locator("[data-do=reject]").click()
                submit()
                click("[data-do=backlog]")
                click("[data-do=schedule]")
                click("nav [data-id=today]")
                click("[data-do=new]")
                click("[data-do=quick]")
                tab.locator("[name=text]").fill("明日までに週次報告を送る 30分")
                click("#submit")
                expect(tab.locator("[name=title]")).to_have_value("週次報告を送る")
                expect(tab.locator("[name=min]")).to_have_value("30")
                tab.locator("[name=min]").fill("45")
                submit()
                expect(tab.locator("#body")).to_contain_text("週次報告を送る")
                click(".focus [data-do=new-wait]")
                tab.locator("[name=who]").fill("田中さん")
                tab.locator("[name=request]").fill("見積書の回答")
                tab.locator("[name=evidence]").fill("合成データ・口頭で確認")
                submit()
                expect(tab.locator("#body")).to_contain_text("田中さん")
                click("[data-do=plan]")
                submit()
                expect(tab.locator("#body")).to_contain_text("計画確定")
                click("[data-do=start]")
                expect(tab.locator("#body")).to_contain_text("進行中")
                shot("today", 1366)
                shot("compact", 390)
                for name in ("inbox", "wait", "retro", "rules", "settings"):
                    click(f"nav [data-id={name}]")
                    expect(tab.locator(f"nav [data-id={name}]")).to_have_attribute("aria-current", "page")
                    shot(name + "-mobile", 360)
                click("nav [data-id=today]")
                click("[data-do=done]")
                expect(tab.locator(".progress")).to_contain_text("1 / 4")
                tab.reload(wait_until="networkidle")
                expect(tab.locator(".progress")).to_contain_text("1 / 4")
                click("nav [data-id=wait]")
                click("[data-do=promise]")
                click("[data-do=draft]")
                expect(tab.locator("#draft")).to_have_value(re.compile("田中さん"))
                tab.keyboard.press("Escape")
                click("[data-do=promise]")
                click("[data-do=reply]")
                tab.locator("[name=evidence]").fill("合成データ・回答を確認")
                submit()
                expect(tab.locator("#body")).to_contain_text("返答あり")
                click("[data-do=promise]")
                tab.locator("#decision").select_option("settle")
                tab.locator("[name=evidence]").fill("見積書受領")
                submit()
                expect(tab.locator("#body")).to_contain_text("決着")
                run("wait", "追加レビュー", "--who", "山田さん", "--check", "明日15時")
                jobs = json.loads(run("commitment", "list"))["commitments"]
                cid = next(c["id"] for c in jobs if c["request"] == "追加レビュー")
                now = datetime.now(timezone.utc).isoformat()
                run("commitment", "ingest", "--json", json.dumps({
                    "source": "fixture", "external_id": "reply-1", "source_ref": "fixture/response",
                    "kind": "reply", "occurred_at": now, "commitment_id": cid,
                    "evidence": "Re: レビューの件", "request": "一部確認中です",
                    "next_check": "2099-01-09T12:00:00+09:00"
                }, ensure_ascii=False))
                click("[data-do=refresh]")
                click("[data-do=update]")
                expect(tab.locator("#fields")).to_contain_text("一部確認中です")
                expect(tab.locator("#fields")).to_contain_text("Re: レビューの件")
                expect(tab.locator("#next-check-preview")).to_contain_text("2099")
                expect(tab.locator("#fields")).to_contain_text("相手待ちが解除")
                tab.locator("[name=choice]").select_option("apply")
                submit()
                expect(tab.locator("#body")).to_contain_text("返答あり")
                click("nav [data-id=today]")
                expect(tab.locator(".progress")).to_contain_text("1 / 4")
                # A narrow window folds the time panel until something needs attention.
                fold = tab.locator("#progress-panel .fold-toggle")
                if fold.is_visible() and fold.get_attribute("aria-expanded") == "false":
                    fold.click()
                click("#progress-panel [data-do=replan]")
                expect(tab.locator("#fields")).to_contain_text("空き")
                button("見積を追加")
                tab.locator("[name=minutes]").fill("25")
                click("#submit")
                expect(tab.locator("#dialog-title")).to_contain_text("残り時間の使い方")
                expect(tab.locator("#fields")).not_to_contain_text("見積がありません")
                tab.keyboard.press("Escape")
                expect(tab.locator("#body")).to_contain_text("25分")
                click("nav [data-id=rules]")
                click("[data-do=edit-rule]")
                tab.locator("[name=choice]").select_option("ask")
                tab.locator("[name=reason]").fill("本人が確認する")
                submit()
                expect(tab.locator("#body")).to_contain_text("毎回確認")
                click("nav [data-id=retro]")
                expect(tab.locator(".review")).to_contain_text("前週との比較")
                expect(tab.locator(".review")).to_contain_text("初回返答までの平均")
                expect(tab.locator(".stats")).to_contain_text("25%")
                click("[data-do=note]")
                tab.locator("[name=note]").fill("次週も朝に10分確認する <img src=x>")
                submit()
                expect(tab.locator(".note")).to_contain_text("<img src=x>")
                assert not tab.locator("#body img").count()
                shot("weekly", 1366)
                shot("weekly-mobile", 360)
                click("[data-do=week][data-id$='|-7']")
                expect(tab.locator(".note")).to_have_count(0)
                click("[data-do=week][data-id$='|7']")
                expect(tab.locator(".note")).to_contain_text("次週も朝に10分確認する")
                click("nav [data-id=settings]")
                click("#body [data-do=quit]")
                submit()
                expect(tab.locator("body")).to_contain_text("終了しました")
                assert not errors, errors
                browser.close()
            assert daemon.wait(timeout=5) == 0
            assert "見積書を確認する" in run("today")
            assert "次週も朝に10分確認する" in run("retro", "--yes")
            assert not Path(d, "ai-audit.jsonl").exists()
            print("dashboard smoke passed")
        finally:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=5)


if __name__ == "__main__":
    main()
