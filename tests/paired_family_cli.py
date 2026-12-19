"""Public CLI journey with synthetic local endpoints and a fresh process per command."""
import json
import subprocess
import tempfile
from pathlib import Path
from contextlib import ExitStack

from paired_cli import deployment
from paired_linked import prepare
from shadow_fixture import shadow_answers
from test_rust_compat import RUST


def exercise():
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        home, _, _, env, project, _, servers, _, _ = deployment(root, stack, 4)
        need, w, r = shadow_answers(False)
        servers["worker"].answers = w
        servers["reviewer"].answers = r
        (home / "AGENTS.md").write_text("NEVER_SEND_07")

        def cli(*args, data=None, error=None):
            p = subprocess.run([RUST, "--project", project, *args], cwd=root, env=env,
                               input=json.dumps(data, ensure_ascii=False) if data is not None else "",
                               capture_output=True, timeout=180, text=True)
            if error:
                assert p.returncode and error in p.stderr, (args[0], p.stderr, p.stdout[:150])
                return
            assert p.returncode == 0, (args[:3], p.stderr, p.stdout[:150])
            if args[0] != "init":
                return json.loads(p.stdout)

        cli("init", "--reviews", "4")
        cli("new", need)
        st = cli("run")
        assert st["state"] == "HUMAN" and st["gate"] == 1
        worker, reviewer, start = prepare(servers)
        card = st["card"]

        def family(*args, **kw):
            return cli("family", card, *args, **kw)

        current = r[1]["analysis"]
        rule = w[0]["candidate"]["rules"][0]
        first = dict(id="from", rules=["B1"], requires=[], track="standard", independent=True,
                     result="说明冲突", owner="访客", success="保留说明",
                     goal=current["need"], scope=rule["behavior"], direction=current["feasibility"],
                     evidence=current["current"], acceptance=rule["test"])
        second = dict(first, id="to", requires=["from"], result="按提示另选时段")
        third = dict(first, id="partial", result="其他独立入口")
        del third["evidence"]
        rows = [first, second, third]
        offer = family("offer", data=rows)
        candidate = offer["binding"]["parent"]["candidate"]
        family("split", candidate, "wrong", "attempt1", data=rows, error="SPLIT_NOT_CONFIRMED")
        group = family("split", candidate, offer["id"], "request1", data=rows)
        assert group == family("split", candidate, offer["id"], "request1", data=rows)
        family("split", candidate, offer["id"], "request2", data=rows, error="ALREADY_SIGNED")
        family("split", candidate, offer["id"], "request1", data=rows[:-1], error="CONFLICT")
        assert group["selection"] == family("list")["selection"]
        print("PASS explicit owner split at signed G1", flush=True)

        def step(key, gate):
            current = family("run", key)
            assert current["gate"] == gate and current["state"] == "HUMAN", str(current)[:250]
            assert Path(current["folder"], "进度与决策.md").is_file()
            assert family("show", key)["view"] == current["view"]
            request = f"approve-{key}-{gate}"
            family("reply", key, "wrong", request, "通过", error="STALE")
            result = family("reply", key, current["view"], request, "通过")
            if gate == 4:
                assert result["state"] == "CLOSED" and Path(result["archive"]).is_file()
            return result

        for key in ("from", "to"):
            step(key, 2)
        family("mechanism", "from", "to", error="UNRESOLVED_RISK")
        ready = family("mechanism", "from", "to")
        assert ready == family("mechanism", "from", "to")
        for key in ("from", "to"):
            step(key, 3)
            step(key, 4)
        quotes = {"from":rule["behavior"], "to":rule["behavior"]}
        family("handoff", "from", "to", data=quotes, error="OPEN_GOAL")
        edge = family("handoff", "from", "to", data=quotes)
        refs = [edge["receipt"]]
        family("review", data=refs, error="NO_DELIVERY")
        for gate in range(1, 5):
            last = step("partial", gate)
        assert family("review", data=refs)["stopped"] == "OPEN_GOAL"
        view = family("review", data=refs)
        assert view["state"] == "HUMAN"
        path = Path(last["archive"])
        original = path.read_bytes()
        path.write_bytes(original + b"!")
        family("confirm", view["receipt"], "finish", error="OUTPUT_CONFLICT")
        path.write_bytes(original)
        signed = family("confirm", view["receipt"], "finish")
        assert signed["seal"] == cli("status")["family"]["seal"]
        assert signed == family("confirm", view["receipt"], "finish")
        assert len(reviewer.calls) == start+32 and len(worker.calls) == 11
        assert not reviewer.errors and not worker.errors
        cli("new","另一张合成单")
        print("PASS CLI family review, tamper rejection, signature and next intake",flush=True)


if __name__ == "__main__":
    exercise()
