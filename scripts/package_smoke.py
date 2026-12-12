"""Verify a Windows distribution in a fresh folder without using a real profile."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import zipfile


def unpack(archive, root):
    expected = {"dayloop.exe", "Demo.cmd", "Reminders.cmd", "SHA256.txt", "START.txt"}
    assert re.fullmatch(r"dayloop-windows-[0-9a-f]{12}", archive.stem)
    with zipfile.ZipFile(archive) as package:
        assert package.testzip() is None
        for entry in package.infolist():
            if entry.is_dir():
                continue
            prefix, name = entry.filename.replace("\\", "/").split("/")
            assert prefix == archive.stem and name in expected, name
            expected.remove(name)
            (root / name).write_bytes(package.read(entry))
    assert not expected, expected
    exe = root / "dayloop.exe"
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    assert archive.stem.endswith(digest[:12])
    assert (root / "SHA256.txt").read_text().strip().lower() == digest + "  dayloop.exe"
    assert "ローカルで始める" in (root / "START.txt").read_text(encoding="utf-8")
    for file, args in [("Demo.cmd", "demo"), ("Reminders.cmd", "remind --watch")]:
        assert (root / file).read_text(encoding="ascii").splitlines() == [
            "@echo off", f'"%~dp0dayloop.exe" {args}'
        ]
    return exe


def verify_reminders(exe, home):
    # File-only delivery and a synthetic, already-due item. No live sources,
    # credentials, console toast, install or startup registration.
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
    env.update(DAYLOOP_HOME=str(home), PATH="")
    home.mkdir()
    (home / "config.toml").write_text('[notify]\nmethod = "file"\n', encoding="utf-8")

    def run(*args):
        return subprocess.run([exe, *args], cwd=home, env=env, capture_output=True,
                              encoding="utf-8", check=True, timeout=10).stdout

    assert "連携先 なし / AI 送信先 なし / 本文送信 無効" in run("privacy")
    assert "見積書" in run("quick", "田中さんに見積書を依頼した。明日15時に確認", "--preview")
    assert json.loads(run("commitment", "list"))["commitments"] == []
    args = {"op_id": "smoke-1", "counterparty": "テスト担当者", "request": "見積確認",
            "next_check": "2020-01-09T15:00:00+09:00", "source": "manual", "evidence": "合成データ"}
    result = json.loads(run("commitment", "register", "--json", json.dumps(args, ensure_ascii=False)))
    cid = result["commitment"]["id"]
    assert "未送信" in run("followup", cid)
    notification = home / "notify.txt"
    run("remind", "--snooze", "60")
    assert "通知 0 件" in run("remind") and not notification.exists()
    run("remind", "--snooze", "0")
    watcher = subprocess.Popen([exe, "remind", "--watch"], cwd=home, env=env,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
    try:
        until = time.monotonic() + 10
        while time.monotonic() < until and not notification.exists() and watcher.poll() is None:
            time.sleep(0.05)
        assert watcher.poll() is None and notification.exists()
        assert "通知 0 件" in run("remind")
    finally:
        if watcher.poll() is None:
            watcher.terminate()
        watcher.communicate(timeout=5)
    assert "通知 0 件" in run("remind")
    text = notification.read_text(encoding="utf-8")
    assert "見積確認" in text and len(text.splitlines()) == 1
    assert not (home / "ai-audit.jsonl").exists()
    assert not (home / "serve-state.json").exists()
    assert "下限" in run("jev-eval")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("zip", type=Path)
    parser.add_argument("--shots", type=Path)
    opts = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="Dayloop 検証 ") as d:
        root = Path(d)
        exe = unpack(opts.zip.resolve(), root)
        verify_reminders(exe, root / "テスト台帳")
        args = [sys.executable, Path(__file__).with_name("dashboard_smoke.py").resolve(), "--exe", exe]
        if opts.shots:
            args.extend(["--shots", opts.shots.resolve()])
        subprocess.run(args, cwd=root, check=True, timeout=180)
        print("package smoke passed")


if __name__ == "__main__":
    main()
