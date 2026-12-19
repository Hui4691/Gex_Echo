"""Helpers for the real Pi client + local-only synthetic Responses fixture."""
import base64
import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path


def prepare(root, fixture, fast=False):
    commands = root / "bin"
    commands.mkdir()
    sentinel = commands / "claude"
    sentinel.write_text('#!/bin/sh\ntouch "$0.called"\nexit 1\n')
    sentinel.chmod(0o700)
    subprocess.run(["rustc", "--edition=2024", "crates/gex-cli/tests/fixtures/client.rs",
                    "-o", commands / "codex"], check=True)
    state = root / "responses"
    state.mkdir()
    (state / "codex").write_text("0")
    w = fixture["codex"]
    if fast:
        # Exercise wiring only. The route votes are synthetic, not business judgments.
        for row in [w[0], *fixture["claude"][:2]]:
            row["risk"].update(track="local", count=1, boundary="one label", rollback="restore")
    else:
        w[0]["risk"]["track"]="sensitive"
    files = w[2]["candidate"]["files"]
    del files["demo.md"]
    files["prototype.html"] = """<html><body id="room"><button data-pm="open" onclick="document.getElementById('send').hidden=false">选择</button>
<button id="send" hidden data-pm="confirm" onclick="document.body.innerText='时段已占用，请改选'">确认</button><script>void 0</script></body></html>"""
    files["map.md"] = files["map.md"].replace("节点", "页面").replace("| - |", "| #room |") + "\nS1: open confirm"
    for i, draft in enumerate(w):
        item = dict(type="agent_message", text=json.dumps(draft))
        (state / f"codex-{i}").write_text(json.dumps(dict(type="item.completed", item=item))
                                          + '\n{"type":"turn.completed"}')
    review = fixture["claude"]
    for gate, pos in enumerate((2, 4, 6), 1):
        review[pos]["plan"][0]["covers"] = [f"G{g}/B1" for g in range(1, gate+1)]
    for pos in (3, 5, 8):
        review[pos]["additional_checks"] = []
    review[8]["handoff_checks"] = dict(B1=dict(quote=review[7]["behavior"],
                                                status="match", reason="只接受首单"))
    return review


def legacy_fixture(root, answers):
    # Populate a synthetic historical receipt chain with a named protocol stub.
    # The executable named claude stays a failing sentinel throughout.
    shutil.copy2(root / "bin/codex",root / "bin/legacy-demo")
    state=root / "responses"
    (state / "legacy-demo").write_text("0")
    for i,answer in enumerate(answers):
        envelope=dict(type="result",subtype="success",num_turns=1,is_error=False,result=json.dumps(answer))
        (state / f"legacy-demo-{i}").write_text(json.dumps(envelope))


def scoped_reviews(root, answers):
    # The first R2 confuses a hypothesis with a signed obligation. Only the
    # second one can send W a defect. The repaired draft needs a fresh R1.
    filename = root / "responses/codex-1"
    repaired = filename.read_text()
    event, done = repaired.splitlines()
    frame = json.loads(event)
    draft = json.loads(frame["item"]["text"])
    assert "提交时检查。" in draft["candidate"]["files"]["sequence.md"]
    draft["candidate"]["files"]["sequence.md"] = draft["candidate"]["files"]["sequence.md"].replace(
        "提交时检查。", "提交和确认时均检查，冲突则保留首单。")
    frame["item"]["text"] = json.dumps(draft)
    (root / "responses/codex-2").write_text(json.dumps(frame) + "\n" + done)
    valid = dict(base="T1", source="G1/B1", quote="同一时段只接受首个预约",
                 failure="仅在提交时检查，两个窗口并发确认后两单同时生效")
    invented = dict(base="T1", source="plan/T1", quote="取消后归还名额", failure="要求补做取消")
    invalid = dict(verdict="REVISE", findings=[valid, invented])
    revision = dict(verdict="REVISE", findings=[valid])
    return answers[:3] + [invalid, revision, answers[2], answers[3]]


def run(root, requests, recovery=False, legacy=None, scoped=False, disk=False, fast=False, choice=None):
    env = dict(HOME=str(root), PATH=f"{root}/bin:/usr/bin:/bin",
               TEST_PI=os.path.realpath(shutil.which("pi")))
    if choice:
        env["TEST_CHOICE"] = choice
    if fast:
        env["TEST_FAST"]="1"
    if scoped:
        env["TEST_SCOPE_RETRY"]="1"
    if recovery:
        env["TEST_RECOVERY"]="1"
    if legacy:
        env["TEST_LEGACY_GATE"]=str(legacy)
    (root / "bin/ego-browser").symlink_to(shutil.which("ego-browser"))
    (root / "bin/node").symlink_to(shutil.which("node"))
    binary = Path(os.environ["CARGO_TARGET_DIR"]) / "debug/examples/pi_workflow"
    if disk:
        assert legacy
        env["TEST_DISK_STEP"]="save"
    reader=os.environ.get("PAIRED_READER")
    batch = os.environ.get("TEST_BATCH")
    if batch:
        assert reader and legacy==2
        env["TEST_BATCH"]="1"
        for client,counts in [("codex",(3,4,2)),("legacy-demo",(5,9,4))]:
            rows=[(root/"responses"/f"{client}-{i}").read_bytes() for n in counts for i in range(n)]
            for i,row in enumerate(rows):
                (root/"responses"/f"{client}-{i}").write_bytes(row)
    if reader:
        assert disk and legacy in (2,3,4)
        env["TEST_PAIRED_RESTART"]="1"
        if legacy==4:
            env["TEST_PI"]=str(root / "absent-pi")
            assert not Path(env["TEST_PI"]).exists()
    p = subprocess.run([binary], cwd=root, env=env, capture_output=True,
                       text=True, timeout=160)
    if disk:
        if reader:
            from paired_restart import prepare_reader
            env["GEX_AGENT_ROUTES"], sink = prepare_reader(root,env["TEST_PI"])
            if legacy==4:
                Path(env.pop("GEX_AGENT_ROUTES")).unlink()
            binary=Path(reader)
        snapshots={}
        for label in (["old"] if legacy==4 else ["old","new","reviewed"]):
            assert p.returncode==0,(p.stdout,p.stderr)
            line,=[v for v in p.stdout.splitlines() if v.startswith("pin "+label+" ")]
            env.update(TEST_DISK_STEP=label, TEST_DISK_PIN=line.split()[-1])
            for suffix in (".sqlite",".json"):
                filename=root/(label+suffix)
                snapshots[filename]=hashlib.sha256(filename.read_bytes()).digest()
            if label=="old":
                bad=subprocess.run([binary],cwd=root,env=dict(env,TEST_DISK_PIN="wrong"),capture_output=True,timeout=30)
                assert bad.returncode and b"WRONG_PIN" in bad.stderr and not requests
            p=subprocess.run([binary],cwd=root,env=env,capture_output=True,text=True,timeout=90)
            assert all(hashlib.sha256(f.read_bytes()).digest()==h for f,h in snapshots.items())
            print("disk restart",label,"immutable snapshots",len(snapshots),flush=True)
        if reader:
            from paired_restart import verify_reader
            verify_reader(root,legacy,sink)
    print(p.stdout, p.stderr, len(requests), flush=True)
    if choice:
        assert p.returncode == 0 and "verified arbitration " + choice in p.stdout
        assert not (root / "bin/claude.called").exists()
        expected = "2" if choice in ("choice-one", "choice-pair") else "3"
        assert (root / "responses/codex").read_text().strip() == expected
        return
    if scoped:
        assert p.returncode == 0 and "scoped revision verified" in p.stdout
        assert not (root / "bin/claude.called").exists()
        assert (root / "responses/codex").read_text().strip() == "3"
        assert len(requests) == 7
        original, retry, fresh, final = [
            json.loads(req["input"][1]["content"][0]["text"]) for req in requests[3:]
        ]
        assert original == retry
        assert fresh["phase"] == "R1" and not {"feedback","findings","candidate","plan"} & fresh.keys()
        assert final["phase"] == "R2" and len(final["findings"]) == 1
        finding, = final["findings"].values()
        assert "G1/B1" in finding and "两单同时生效" in finding and "取消" not in finding
        assert "提交和确认时均检查" in final["candidate"]["files"]["sequence.md"]
        return
    if legacy:
        assert p.returncode==0 and not (root / "bin/claude.called").exists()
        if disk and legacy in (2, 3):
            assert f"fresh owner accepted once G{legacy}" in p.stdout
        if batch:
            assert (root/"responses/legacy-demo").read_text()=="18"
            assert (root/"responses/codex").read_text()=="9"
            assert len(requests)==4
            from paired_cli import inspect_request
            from paired_batch import audit
            audit(root)
            for i,req in enumerate(requests,2):
                inspect_request("reviewer",i,req)
            print("mixed G2/G3 rechecked, G4 unchanged",flush=True)
            return
        assert (root / "responses/legacy-demo").read_text().strip()==str({2:4,3:5,4:9}[legacy])
        assert (root / "responses/codex").read_text().strip()==str(legacy)
        if legacy==4:
            assert "archive read only" in p.stdout and not requests
            return
        assert f"cutover G{legacy} verified" in p.stdout and len(requests)==2
        for stage,req in zip(("R1","R2"),requests):
            payload=json.loads(req["input"][1]["content"][0]["text"])
            assert payload["gate"]==legacy and payload["phase"]==stage
            assert ("candidate" in payload)==(stage=="R2")
            if stage=="R1":
                assert payload["prior_rules"] and "plan" not in payload
            if stage=="R2" and legacy==3:
                data=base64.b64decode(req["input"][1]["content"][1]["image_url"].split(",")[1])
                assert hashlib.sha256(data).hexdigest()==payload["prototype_screenshot"]["sha256"]
        return
    if fast:
        assert p.returncode == 0 and "shadow source verified" in p.stdout, (p.stdout,p.stderr)
        assert "shadow F2 restarted and stale review rejected" in p.stdout
        print("PASS host-bound fast preview, stale and unread references rejected")
    assert p.returncode == 0 and "synthetic CLOSED" in p.stdout
    assert (root / "responses/codex").read_text().strip() == "4"
    assert not (root / "bin/claude.called").exists()
    order=[0,1,2,3,2,3,4,4,5,5,6,7,8] if recovery else list(range(9))
    assert len(requests) == len(order)
    for index, req in zip(order,requests):
        assert not req.get("tools")
        content = [x for v in req["input"] if v["role"] == "user" for x in v["content"]]
        images = [v for v in content if v["type"] == "input_image"]
        payload = json.loads(next(v["text"] for v in content if v["type"] == "input_text"))
        if index == 5:
            image, = images
            data = base64.b64decode(image["image_url"].split(",")[1], validate=True)
            assert hashlib.sha256(data).hexdigest() == payload["prototype_screenshot"]["sha256"]
        else:
            assert not images
        if index in (0, 2, 4, 6):
            assert payload["phase"] == "R1" and "candidate" not in payload
        if index == 7:
            assert set(payload) == {"gate","phase","files","contract"}
    print(f"PASS Pi 4 gates, {len(order)} isolated calls, browser PNG digest, G4 blind handoff, zero legacy calls")
