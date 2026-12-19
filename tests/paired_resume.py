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
        if index == 2:
            last_request = previous
        previous, prior_runs = pin, runs
    # Simulate a crash between recording the intent and persisting the answer.
    # Only modify this disposable journal. Never release an ambiguous attempt.
    import subprocess
    mode = "resume-test" if both else "resume-final"
    package = root / "handoff.zip"
    if result["state"] == "Delivered":
        expected = package.read_bytes()
        damaged = bytes([expected[0] ^ 1]) + expected[1:]
        package.write_bytes(damaged)
        bad = subprocess.run([binary, mode, last_request], cwd=root, env=env,
                             text=True, capture_output=True, timeout=30)
        assert bad.returncode and "ARCHIVE" in bad.stderr, bad.stderr
        assert package.read_bytes() == damaged
        package.unlink()
        assert json.loads(invoke(binary, mode, last_request)) == result
        assert package.read_bytes() == expected
        print("PASS damaged handoff refused and identical re-export", mode, flush=True)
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


def check_package(root, result, worker, reviewer, both):
    import hashlib
    import io
    import json
    import re
    import stat
    import zipfile

    zip_path = root / 'handoff.zip'
    if result['state'] != 'Delivered':
        assert not zip_path.exists()
        assert result['package'] is None
        return

    assert zip_path.is_file()
    assert stat.S_IMODE(zip_path.stat().st_mode) == 0o600
    raw = zip_path.read_bytes()
    assert result['package'] == hashlib.sha256(raw).hexdigest()

    with zipfile.ZipFile(io.BytesIO(raw), 'r') as zf:
        infos = zf.infolist()
        names = [zi.filename for zi in infos]
        assert len(infos) == 3
        assert len(names) == len(set(names))
        assert set(names) == {'manifest.json', 'change.md', 'checks.md'}
        for zi in infos:
            assert (zi.external_attr >> 16) == 0o100600
            assert zi.compress_type == zipfile.ZIP_STORED
        assert zf.testzip() is None

        member_bytes = {}
        for zi in infos:
            with zf.open(zi, 'r') as member:
                member_bytes[zi.filename] = member.read()

    texts = {}
    for name, data in member_bytes.items():
        assert b'NEVER_SEND_07' not in data
        try:
            texts[name] = data.decode('utf-8')
        except UnicodeDecodeError:
            raise AssertionError('member is not valid UTF-8')

    manifest = json.loads(texts['manifest.json'])
    assert isinstance(manifest, dict)
    for key in ('format', 'head', 'confirmations', 'files', 'source'):
        assert key in manifest
    assert manifest['format'] == 'fast-shadow-v1'
    assert manifest['head'] == result['pin']
    assert isinstance(manifest['confirmations'], int)
    assert not isinstance(manifest['confirmations'], bool)
    assert manifest['confirmations'] == (2 if both else 1)

    files = manifest['files']
    assert isinstance(files, dict)
    assert set(files) == {'change.md', 'checks.md'}
    for name in ('change.md', 'checks.md'):
        digest = hashlib.sha256(member_bytes[name]).hexdigest()
        assert isinstance(files[name], str)
        assert files[name] == digest

    source = manifest['source']
    assert isinstance(source, str)
    assert re.fullmatch(r'[0-9A-Fa-f]{64}', source) is not None


    change, checks = texts["change.md"], texts["checks.md"]
    draft = worker[1]["draft"]
    assert manifest["evidence"] == draft["evidence"]
    for field in ("boundary", "rollback"):
        assert worker[0]["risk"][field] in change
    for key in ("before", "after", "design", "verification", "adjacent", "prd", "delivery"):
        assert draft[key] in change
    for rule in worker[0]["candidate"]["rules"]:
        assert rule["behavior"] in checks and rule["test"] in checks
    observations = {v["id"]: v["actual"] for v in reviewer[3]["observations"]}
    for row in reviewer[2]["plan"]:
        section = checks.split("## " + row["id"] + " 验证步骤\n", 1)[1]
        section = re.split(r"\n## T[0-9]+ 验证步骤", section)[0]
        assert row["step"] in section and row["expected"] in section
        assert observations.pop(row["id"]) in section
    assert not observations
    print("PASS package bindings", both, flush=True)
