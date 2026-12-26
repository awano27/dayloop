"""Run both sides of one synthetic AI hand-off over local stdio.

This demo has no option to use a real ledger or accept a real ticket. Its
hard-coded output is a test fixture. It never starts a model or sends data.
"""
import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path


def worker_call(exe, root, home, name, *, expect_error=False, **arguments):
    """One call per connection, so the demo also exercises restart and retry."""
    if not Path(home).is_dir() or Path(home).resolve().parent != Path(root).resolve():
        raise ValueError("Only an isolated child ledger can be used")
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR") if k in os.environ}
    env.update(TEMP=str(root), TMP=str(root), DAYLOOP_HOME=str(home), PATH="")
    frames = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "dayloop-local-example", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": name, "arguments": arguments}},
    ]
    response = subprocess.run(
        [exe, "mcp", "--worker"], input="".join(json.dumps(m) + "\n" for m in frames),
        capture_output=True, cwd=root, env=env, timeout=12, encoding="utf-8", check=True,
    )
    init, reply = [json.loads(line) for line in response.stdout.splitlines() if line.strip()]
    if init["result"]["serverInfo"]["name"] != "dayloop-worker" or reply["id"] != 2:
        raise RuntimeError("Unexpected server or reply")
    result = reply["result"]
    if result["isError"] != expect_error:
        raise RuntimeError(f"Unexpected result of {name}")
    return json.loads(result["content"][0]["text"])


def demo(exe, root):
    home = root / "sample"
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR") if k in os.environ}
    env.update(TEMP=str(root), TMP=str(root), DAYLOOP_HOME=str(home), PATH="")

    def owner(*args):
        return subprocess.run([exe, *args], cwd=root, env=env, timeout=12, capture_output=True,
                              check=True, encoding="utf-8").stdout

    def work(tool, **args):
        return json.loads(owner("work", tool, "--json", json.dumps(args)))

    def peer(name, **args):
        return worker_call(exe, root, home, name, **args)

    # Owner actions below simulate button presses on entirely fictitious work.
    owner("add", "非共有の案件名", "--estimate", "20")
    task, = work("jobs")["choices"]
    draft = work("job-draft", task_id=task["id"], expected_revision=0, confirmed=True, op_id="draft",
                 instruction="不足している情報を整理する", excerpt="金額は確定。納期は未定。")["job"]
    print("Preview", draft["share"])
    approved = work("job-decide", action="approve", id=draft["id"], expected_revision=draft["revision"],
                    preview_id=draft["preview_id"], op_id="approve", confirmed=True)["job"]
    claim = peer("worker_claim", ticket=approved["ticket"], op_id="take")
    assert set(claim) == {"claim_id", "share"} and claim["share"] == draft["share"]
    repeated = peer("worker_claim", ticket=approved["ticket"], op_id="take")
    assert claim == repeated
    started = peer("worker_start", claim_id=claim["claim_id"], op_id="start")
    assert started == {"state": "running"}
    content = dict(claim_id=claim["claim_id"], op_id="result", output="納期の確認が必要です。")
    for _ in range(2):
        result = peer("worker_result", **content)
        assert result == {"state": "received"}
    received, = work("jobs")["jobs"]
    assert received["state"] == "received"
    assert work("portfolio")["tasks"][0]["state"] == "planned"
    print("Received, task still open", received["output"])
    review = work("job-decide", action="review", id=draft["id"], expected_revision=received["revision"],
                  op_id="review", confirmed=True)["job"]
    done = work("job-decide", action="complete", note="元資料と照合済み", id=draft["id"],
                expected_revision=review["revision"], op_id="done", confirmed=True)
    assert done["task"]["state"] == "done"
    print(" -> ".join(row["state"] for row in done["job"]["history"]))
    print("Isolated local worker demo passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    opts = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dayloop-local-worker-") as folder:
        demo(opts.exe.resolve(), Path(folder))
