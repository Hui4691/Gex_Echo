"""Concurrent callers and lost replies against the same private test journal."""
import json


def race(invoke, binary, mode, previous):
    from concurrent.futures import ThreadPoolExecutor
    from threading import Barrier

    barrier = Barrier(2, timeout=10)

    def call():
        barrier.wait()
        return json.loads(invoke(binary, mode, previous))

    with ThreadPoolExecutor(max_workers=2) as ex:
        futures = [ex.submit(call) for _ in range(2)]
        results = [future.result() for future in futures]

    completed = [r for r in results if r.get("busy") is not True]
    assert completed, "at least one call must complete"

    retry = json.loads(invoke(binary, mode, previous))
    assert retry.get("busy") is not True, "retry must complete"
    assert all(k in retry for k in ("state", "pin", "runs")), "retry must be complete"
    assert all(r == retry for r in completed), "completed results must match retry"

    return retry


def interrupted(invoke, binary, phases, snapshot, both, root, env):
    baseline = snapshot()
    previous = "start"
    pins = set()
    prior_runs = []
    for index, phase in enumerate(("R1", "W", "R2")):
        result = race(invoke, binary, "resume-test" if both else "resume-final", previous)
        pin = result["pin"]
        assert len(pin) == 64 and all(c in "0123456789abcdef" for c in pin)
        assert pin not in pins
        pins.add(pin)
        runs = result["runs"]
        assert runs[:-1] == prior_runs and runs[-1]["phase"] == phase
        assert [proof["phase"] for proof in runs] == phases
        assert len({r["run_id"] for r in runs}) == index + 1
        if index < 2:
            assert result["state"] == ("F2", "F2Review")[index]
            assert result["events"] == index + 3 + int(both)
        assert snapshot() == baseline
        previous, prior_runs = pin, runs
    # Simulate a crash between recording the intent and persisting the answer.
    # Only modify this disposable journal. Never release an ambiguous attempt.
    import subprocess
    mode = "resume-test" if both else "resume-final"
    files = list((root / "fast-journal").glob("step-*"))
    assert len(files) == 3
    step, = [p for p in files if json.loads(p.read_bytes())["result"]["proof"]["phase"] == "R1"]
    assert step.stat().st_mode & 0o777 == 0o600
    original = step.read_bytes()
    corrupt = json.loads(original)
    corrupt["result"]["answer"] = "{}"
    step.write_text(json.dumps(corrupt))
    bad = subprocess.run([binary, mode, "start"], cwd=root, env=env, text=True,
                         capture_output=True, timeout=30)
    assert bad.returncode and "STALE" in bad.stderr
    pending = b"pending-" + step.name[5:].encode()
    step.write_bytes(pending)
    for _ in range(2):
        assert json.loads(invoke(binary, mode, "start")) == {"busy": True}
        assert step.read_bytes() == pending
    assert phases == ["R1", "W", "R2"] and snapshot() == baseline
    print("PASS uncertain and corrupt", mode, flush=True)
    return result
