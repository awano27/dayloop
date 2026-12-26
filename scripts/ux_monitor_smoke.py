"""Exercise reminder state, stale forms and recovery in disposable local ledgers."""
import argparse
import hashlib
import json
import sqlite3
import subprocess
import tempfile
import time
from contextlib import closing
from datetime import datetime, timedelta, timezone
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ux_close_smoke import VIEWPORT, counts, reminder_row, setup, sql, visible_controls
from work_smoke import Ledger, click, fits


NOTICE = "#reminder-notice"
LATER = f"{NOTICE} [data-do=later]"
NEXT = f"{NOTICE} [data-do=next-check]"
HEARTBEAT = "kind='reminder_monitor' AND id='loop'"


def fixture(ledger, method):
    if method not in ("file", "none") or ledger.home.parent != ledger.root:
        raise ValueError("A temporary file-only or disabled test ledger is required")
    ledger.home.mkdir()
    config = f'[notify]\nmethod = "{method}"\n[intake]\noutlook = false\n[jev]\nmode = "off"\n'
    (ledger.home / "config.toml").write_text(config, encoding="utf-8")
    assert json.loads(ledger.cli("commitment", "list"))["commitments"] == []


def first_poll(ledger, tab):
    # Use the real polling path only on the *empty* file-only fixture. Stop
    # this child before a fictitious due appointment is created.
    if not (ledger.env["DAYLOOP_HOME"] == str(ledger.home)
            and ledger.home.resolve().parent == ledger.root.resolve()
            and ledger.root.name.startswith("dayloop-ux-monitor-")
            and tab.evaluate("data.notify") == "file"
            and (ledger.home / "config.toml").read_text(encoding="utf-8").startswith(
                '[notify]\nmethod = "file"\n')
            and sql(ledger, "SELECT COUNT(*) FROM commitments") == [(0,)]):
        raise RuntimeError("Refusing to launch a watcher outside the empty test ledger")
    process = subprocess.Popen(
        [ledger.exe, "remind", "--watch"], cwd=ledger.root, env=ledger.env,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    try:
        deadline = time.monotonic() + 8
        while process.poll() is None and time.monotonic() < deadline:
            rows = sql(ledger, "SELECT data FROM work_records WHERE " + HEARTBEAT)
            if rows:
                stamp = json.loads(rows[0][0])
                assert stamp["method"] == "file" and stamp["ok"] is True
                return stamp["checked_at"]
            time.sleep(0.05)
        raise AssertionError("No heartbeat appeared in the empty ledger")
    finally:
        if process.poll() is None:
            process.terminate()
        process.wait(timeout=5)


def request(ledger):
    now = datetime.now(timezone.utc).replace(microsecond=0)
    args = {"op_id": "monitor", "counterparty": "調達部", "request": "見積条件の確認",
            "source": "manual", "evidence": "架空の依頼メモ",
            "reply_due": (now + timedelta(hours=2)).isoformat(),
            "next_check": (now - timedelta(hours=1)).isoformat()}
    return json.loads(ledger.cli("commitment", "register", "--json",
                                 json.dumps(args, ensure_ascii=False)))["commitment"]


def screenshot(tab, shots, name):
    fits(tab, name, None)
    if shots:
        tab.screenshot(path=str(shots / f"monitor-{name}.png"), animations="disabled")


def open_request(tab):
    # Install timers before the application's setInterval. Reloading uses the
    # existing tab session, without logging or saving its private address.
    now = datetime.now().astimezone()
    tab.clock.install(time=now)
    tab.reload(wait_until="networkidle")
    setup(tab, now)
    expect(tab.locator(".progress")).to_contain_text("返答待ちで止まっている作業 0件")
    expect(tab.locator("#body")).to_contain_text("確認する依頼 1件")
    click(tab, "#body [data-do=promise]")
    expect(tab.locator(NOTICE)).to_be_visible()


def poll(tab, label):
    with tab.expect_response(lambda r: r.url.endswith("/api") and r.request.method == "POST"
                             and r.request.post_data_json["action"] == "reminder_status"):
        tab.clock.fast_forward(31_000)
    expect(tab.locator(NOTICE)).to_contain_text(label)


def reserve(ledger, tab):
    original = reminder_row(ledger)
    assert original["delivered_at"] is None and original["snooze_until"] is None
    start = datetime.now(timezone.utc)
    click(tab, LATER)
    end = datetime.now(timezone.utc)
    expect(tab.locator(NOTICE)).to_contain_text("再通知の希望を保存しました")
    expect(tab.locator(NOTICE)).to_contain_text("配信未確認")
    expect(tab.locator(LATER)).not_to_be_visible()
    current = reminder_row(ledger)
    until = datetime.fromisoformat(current["snooze_until"].replace("Z", "+00:00"))
    assert start <= until - timedelta(minutes=30) <= end
    assert original | {"snooze_until": current["snooze_until"]} == current
    assert sql(ledger, "SELECT COUNT(*) FROM reminder_delivery WHERE commitment_id<>''") == [(1,)]
    return current


def lifecycle(ledger, browser, shots):
    fixture(ledger, "file")
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        checked = first_poll(ledger, tab)
        request(ledger)
        open_request(tab)
        notice = tab.locator(NOTICE)
        expect(notice).to_contain_text("稼働中")
        expect(notice).to_contain_text("ファイル通知")
        assert visible_controls(tab, LATER) == 1
        screenshot(tab, shots, "running")
        saved = reserve(ledger, tab)
        click(tab, NEXT)
        expect(tab.locator("#fields [name=next]")).to_be_focused()
        note = tab.locator("#fields [name=evidence]")
        note.fill("入力途中の架空のメモ")
        ledger.cli("remind", "--snooze", "60")
        poll(tab, "休止中")
        expect(notice).to_contain_text("配信未確認")
        expect(note).to_be_in_viewport(ratio=0.99)
        screenshot(tab, shots, "paused")
        ledger.cli("remind", "--snooze", "0")
        poll(tab, "稼働中")
        # Age the confirmed sample in this fixture only, without waiting for
        # the real clock or simulating any delivery.
        stale = (datetime.now(timezone.utc) - timedelta(minutes=3)).isoformat()
        with closing(sqlite3.connect(ledger.home / "dayloop.db")) as db, db:
            changed = db.execute(
                "UPDATE work_records SET data=json_set(data,'$.checked_at',?) WHERE " + HEARTBEAT,
                (stale,))
            assert changed.rowcount == 1
        poll(tab, "稼働未確認")
        expect(notice).to_contain_text("remind --watch")
        expect(notice).to_contain_text("配信未確認")
        expect(note).to_have_value("入力途中の架空のメモ")
        expect(note).to_be_focused()
        expect(note).to_be_in_viewport(ratio=0.99)
        assert reminder_row(ledger) == saved
        screenshot(tab, shots, "stale")
        return {"watcher_checked_at": checked, "states": ["running", "paused", "running", "unknown"],
                "reservation": saved, "form_preserved": True, "steps": counts(tab)}


def disabled(ledger, browser, shots):
    fixture(ledger, "none")
    request(ledger)
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        open_request(tab)
        expect(tab.locator(NOTICE)).to_contain_text("無効")
        saved = reserve(ledger, tab)
        expect(tab.locator(NOTICE)).to_contain_text("配信されません")
        screenshot(tab, shots, "disabled")
        return {"state": "disabled", "reservation": saved, "steps": counts(tab)}


def conflict(ledger, browser, shots, *, reschedule):
    fixture(ledger, "file")
    c = request(ledger)
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        open_request(tab)
        expect(tab.locator(NOTICE)).to_contain_text("稼働未確認")
        expect(tab.locator(LATER)).to_be_visible()
        if reschedule:
            args = {"op_id": "other-client", "commitment_id": c["id"], "action": "defer",
                    "expected_revision": c["revision"], "confirmed": True, "evidence": "別画面で変更",
                    "next_check": (datetime.now(timezone.utc) + timedelta(hours=1)).isoformat()}
            ledger.cli("commitment", "check", "--json", json.dumps(args, ensure_ascii=False))
        else:
            ledger.cli("remind", "--id", c["id"], "--snooze", "60")
        changed = reminder_row(ledger)
        click(tab, LATER)
        message = tab.locator("#warning, #reminder-notice").filter(has_text="画面を更新").first
        expect(message).to_be_in_viewport(ratio=0.99)
        expect(tab.locator(LATER)).not_to_be_visible()
        assert reminder_row(ledger) == changed
        assert sql(ledger, "SELECT COUNT(*) FROM reminder_delivery") == [(0 if reschedule else 1,)]
        screenshot(tab, shots, "changed-time" if reschedule else "changed-reservation")
        return {"stale_write_rejected": True, "unchanged": changed, "steps": counts(tab)}


def status_failure(ledger, browser, shots):
    fixture(ledger, "file")
    request(ledger)
    with ledger.screen(browser, width=VIEWPORT["width"]) as tab:
        def fail(route):
            if route.request.method == "POST" and route.request.post_data_json["action"] == "reminder_status":
                return route.fulfill(status=500, json={"error": "テスト用の状態読込エラー"})
            route.fallback()

        tab.route("**/api", fail)
        open_request(tab)
        expect(tab.locator(NOTICE)).to_contain_text("確認できません")
        expect(tab.locator(LATER)).not_to_be_visible()
        expect(tab.locator("#fields [name=next]")).to_be_editable()
        expect(tab.locator("#fields [data-do=reply]")).to_be_enabled()
        tab.unroute("**/api", fail)
        poll(tab, "稼働未確認")
        expect(tab.locator(LATER)).to_be_visible()
        assert reminder_row(ledger)["snooze_until"] is None
        screenshot(tab, shots, "recovered")
        return {"status_recovered": True, "steps": counts(tab)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--shots", type=Path)
    opts = parser.parse_args()
    exe = opts.exe.resolve(strict=True)
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    results = {"sha256": hashlib.sha256(exe.read_bytes()).hexdigest(), "viewport": VIEWPORT}
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        try:
            for name, test, kwargs in [
                ("lifecycle", lifecycle, {}), ("disabled", disabled, {}),
                ("reschedule", conflict, {"reschedule": True}),
                ("snooze", conflict, {"reschedule": False}),
                ("recovery", status_failure, {}),
            ]:
                with tempfile.TemporaryDirectory(prefix="dayloop-ux-monitor-") as root:
                    ledger = Ledger(root, exe)
                    results[name] = test(ledger, browser, opts.shots, **kwargs)
                    assert not (ledger.home / "notify.txt").exists()
                    assert not (ledger.home / "serve-state.json").exists()
                    print(name, "passed", flush=True)
        finally:
            browser.close()
    if opts.shots:
        (opts.shots / "monitor-metrics.json").write_text(
            json.dumps(results, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
