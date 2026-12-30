"""Run every Python smoke against one build and report each result. Local synthetic data only."""
import argparse
import os
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta
from pathlib import Path

HERE = Path(__file__).parent
# A new ux_*_smoke.py joins the run by its name alone, so CI cannot miss it.
SMOKES = ["dashboard_smoke", "work_smoke", "worker_demo", *sorted(p.stem for p in HERE.glob("ux_*_smoke.py"))]
LIMIT = 300
TAIL = 60
# Unbuffered, so a smoke that is stopped still leaves the lines it printed.
ENV = {**os.environ, "PYTHONUTF8": "1", "PYTHONUNBUFFERED": "1"}
REPORTING = threading.Lock()


def wait_for_date_change():
    # A smoke takes today's date once and the app reads the clock on every request, so a smoke must not
    # run across midnight. One that starts LIMIT seconds before it is stopped by then at the latest.
    now = datetime.now()
    left = (datetime.combine(now.date() + timedelta(days=1), datetime.min.time()) - now).total_seconds()
    if left < LIMIT:
        with REPORTING:
            print(f"waiting {left:.0f}s for the date to change", flush=True)
        time.sleep(left + 1)


def run(name, exe, logs):
    wait_for_date_change()
    log = logs / f"{name}.log"
    started = time.monotonic()
    with log.open("w", encoding="utf-8") as out:
        smoke = subprocess.Popen([sys.executable, "-B", str(HERE / f"{name}.py"), "--exe", str(exe)], stdout=out,
                                 stderr=subprocess.STDOUT, env=ENV)
        try:
            code = smoke.wait(timeout=LIMIT)
        except subprocess.TimeoutExpired:
            # The dashboard that the smoke started would outlive it and keep the exe locked.
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(smoke.pid)], capture_output=True)
            smoke.kill()
            smoke.wait()
            out.write(f"\nstopped after {LIMIT}s\n")
            code = 1
    with REPORTING:
        print(f"{'FAIL' if code else 'PASS'} {name} {time.monotonic() - started:.0f}s", flush=True)
        if code:
            lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
            print("\n".join(f"    {line}" for line in lines[-TAIL:]), flush=True)
    return code == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("names", nargs="*", metavar="name", help="smokes to run; all of them when omitted")
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--logs", type=Path, default=Path("target/smoke-logs"))
    parser.add_argument("--jobs", type=int, default=1, help="how many smokes run at the same time")
    args = parser.parse_args()
    unknown = sorted(set(args.names) - set(SMOKES))
    if unknown:
        parser.error(f"unknown smoke: {', '.join(unknown)}. Choose from: {', '.join(SMOKES)}")
    if not args.exe.is_file():
        parser.error(f"no build at {args.exe}")
    if args.jobs < 1:
        parser.error("--jobs takes 1 or more")
    # A failing smoke prints Japanese text, which a redirected Windows console cannot encode by default.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    args.logs.mkdir(parents=True, exist_ok=True)
    names, started = args.names or SMOKES, time.monotonic()
    exe = args.exe.resolve()
    if args.jobs == 1:
        # Without threads, Ctrl+C ends the run as soon as the current smoke stops.
        passed = [run(name, exe, args.logs) for name in names]
    else:
        with ThreadPoolExecutor(args.jobs) as pool:
            passed = list(pool.map(lambda name: run(name, exe, args.logs), names))
    failed = [name for name, ok in zip(names, passed) if not ok]
    print(f"{len(names) - len(failed)} passed, {len(failed)} failed in {time.monotonic() - started:.0f}s"
          + (f": {', '.join(failed)}" if failed else ""))
    sys.exit(1 if failed else 0)
