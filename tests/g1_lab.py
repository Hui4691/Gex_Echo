"""No model. Drive installed Pi through a loopback Responses fixture."""

import os, socketserver, shutil, http.server, json, subprocess, sys, tempfile, threading, time
from pathlib import Path
from trial_replay import Replay
import trial_terms

dumps = lambda x: json.dumps(x, ensure_ascii=False)


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        b = self.rfile.read(int(self.headers["Content-Length"]))
        if self.headers.get("Content-Encoding") == "zstd":
            import compression.zstd as zstd

            b = zstd.decompress(b)
        o = json.loads(b)
        reqs.append(o)
        idx = len(reqs)
        wire.append(len(b))
        expected = "workbuddy/glm-5.3-flash" if os.environ.get("PAIRED_READER") else "demo"
        assert o["model"] == expected
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        seq = 0

        def send(typ, **kw):
            nonlocal seq
            seq += 1
            self.wfile.write(
                (
                    "event: "
                    + typ
                    + "\ndata: "
                    + dumps(dict(type=typ, sequence_number=seq, **kw))
                    + "\n\n"
                ).encode()
            )

        resp = dict(
            id="resp_" + str(idx),
            object="response",
            created_at=1,
            status="in_progress",
            output=[],
            model=o["model"],
        )
        send("response.created", response=resp)
        answer = arg = None
        if tools:
            if idx == faults.get(mode):
                from trial_withdraw import withdraw

                withdraw(private, "invalidated" if mode == "invalidated" else "revoked")
                injected.append(idx)
            position = trace.position(replay.position(idx))
            kind = ["R1", "R2"][(position - 1) // turns]
            step = (position - 1) % turns
            if step or (mode == "old-page" and idx == 5):
                result = next(
                    x["output"]
                    for x in reversed(o["input"])
                    if x["type"] == "function_call_output"
                )
                if isinstance(result, list):
                    result = result[0]["text"]
                output = json.loads(result)
                if replay.enabled:
                    replay.observe(idx, output)
            if (mode == "broken" or replay.restart) and idx == 3:
                send(
                    "response.failed",
                    response=dict(
                        resp,
                        status="failed",
                        error={"code": "blocked", "message": "disconnected"},
                    ),
                )
                return
            tool = trace.next_tool(idx, output if step else None)
            if tool:
                name, arg = tool
            elif mode == "bridge" and step == 1:
                answer = fixture["claude"][idx // 2 - 1]
            elif step == 2:
                answer = {"receipt": "fake"} if mode == "forged" else output
            elif step == 1:
                name = "mcp__gex__submit_gate"
                arg = dict(
                    submission_id="s1",
                    kind=kind,
                    payload=fixture["claude"][position // 3],
                    evidence_refs=[
                        "fake" if mode == "cross" else output["evidence_ref"]
                    ],
                )
            else:
                name = "mcp__gex__search_code"
                arg = dict(queries=["booking"], purpose="查预约")
            if replay.enabled:
                answer = replay.inject(idx, answer, arg)
        else:
            answer = answers[idx - 1]
            if sys.argv[1:] == ["scope-retry"] and idx == 7:
                payload = json.loads(o["input"][1]["content"][0]["text"])
                key, = payload["findings"].keys()
                answer = dict(answer, rechecks={key: dict(observation="T1", actual="确认时复查，冲突保留首单")})
        if answer is None:
            item = dict(
                id="fc_" + str(idx),
                call_id="call_" + str(idx),
                type="function_call",
                name=name,
                arguments="",
                status="in_progress",
            )
            send("response.output_item.added", output_index=0, item=item)
            args = dumps(arg)
            send(
                "response.function_call_arguments.delta",
                item_id=item["id"],
                output_index=0,
                delta=args,
            )
            item.update(status="completed", arguments=args)
            send(
                "response.function_call_arguments.done",
                item_id=item["id"],
                output_index=0,
                arguments=args,
            )
        else:
            item = dict(
                type="message",
                id="msg_01",
                role="assistant",
                status="in_progress",
                content=[],
            )
            send("response.output_item.added", output_index=0, item=item)
            part = dict(type="output_text", text="", annotations=[])
            send(
                "response.content_part.added",
                item_id=item["id"],
                output_index=0,
                content_index=0,
                part=part,
            )
            part["text"] = dumps(answer)
            send(
                "response.output_text.delta",
                item_id=item["id"],
                output_index=0,
                content_index=0,
                delta=part["text"],
            )
            item.update(content=[part], status="completed")
        send("response.output_item.done", output_index=0, item=item)
        resp.update(
            status="completed",
            output=[item],
            usage=dict(
                input_tokens=20,
                output_tokens=5,
                total_tokens=25,
                input_tokens_details={"cached_tokens": 0},
                output_tokens_details={"reasoning_tokens": 0},
            ),
        )
        send("response.completed", response=resp)


faults = {"revoked": 1, "revoke-stage": 2, "revoke-final": 3, "invalidated": 1}
tmpdir = tempfile.TemporaryDirectory()
endpoint = tmpdir.name + "/gateway"
server = socketserver.UnixStreamServer(endpoint, Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()

raw = Path("crates/gex-cli/tests/fixtures/booking.json").read_text()
case = os.getenv("LAB_CASE", "booking")
need = "访客提交预约，值班员需要避免重复占用。"
if case == "equipment":
    for a, b in [
        ("访客", "实验员"),
        ("窗口", "实验室"),
        ("值班员", "设备管理员"),
        ("日历", "设备台账"),
        ("预约", "设备借用"),
    ]:
        raw = raw.replace(a, b)
        need = need.replace(a, b)
fixture = json.loads(raw)
# Positive control. This case now includes independent evidence from the user.
# The original negative (no such facts) remains in the unmodified booking file.
review = fixture["claude"][1]
review["additional_checks"] = []
for i, field in enumerate(("current", "feasibility"), 1):
    claim = review["analysis"][field]
    need += claim
    review["additional_checks"].append(dict(
        id=f"A{i}", base="T1", claim=claim, source="row1", quote=claim,
        kind="verified", step="核实需求出处", expected="有明确依据", actual="本人原文确认",
    ))
if sys.argv[1:] in (["choice-current"], ["choice-other"], ["choice-one"], ["choice-pair"], ["fast"], ["four"], ["recover-four"], ["cutover2"], ["cutover3"], ["archive4"], ["scope-retry"], ["disk2"], ["disk3"], ["disk4"]):
    import pi_four

    tools, reqs, wire = False, [], []
    answers = pi_four.prepare(Path(tmpdir.name), fixture, fast=sys.argv[1]=="fast")
    recovery=sys.argv[1]=="recover-four"
    if recovery:
        answers=answers[:4]+answers[2:4]+answers[4:5]+answers[4:6]+answers[5:]
    if sys.argv[1].startswith("choice-"):
        import trial_choice
        answers = trial_choice.prepare(Path(tmpdir.name), answers, sys.argv[1])
        pi_four.run(Path(tmpdir.name), reqs, choice=sys.argv[1])
        trial_choice.verify(Path(tmpdir.name), reqs, sys.argv[1])
    elif sys.argv[1] == "scope-retry":
        answers = pi_four.scoped_reviews(Path(tmpdir.name), answers)
        pi_four.run(Path(tmpdir.name), reqs, scoped=True)
    elif sys.argv[1][-1].isdigit():
        gate=int(sys.argv[1][-1])
        pi_four.legacy_fixture(Path(tmpdir.name),answers)
        if os.environ.get("TEST_BATCH"):
            assert gate==2 and os.environ.get("PAIRED_READER")
            answers=answers[2:6]
        else:
            answers=answers[(gate-1)*2:(gate-1)*2+2]
        pi_four.run(Path(tmpdir.name),reqs,True,gate,disk=sys.argv[1].startswith("disk"))
    else:
        pi_four.run(Path(tmpdir.name), reqs, recovery, fast=sys.argv[1]=="fast")
    server.shutdown()
    sys.exit(0)
for mode in sys.argv[1:] or ["P0"]:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        cfg = root / ".gex"
        cfg.mkdir()
        replay = Replay(mode)
        files = replay.sources(root)
        trace = trial_terms.Trace(mode)
        if trace.searches:
            trial_terms.prepare(root, files, mode)
        policy = cfg / "research.json"
        policy.write_text(dumps(dict(wiki=[], code=files, skills=True)))
        policy.chmod(0o600)
        injected = []
        private = root / "tmp"
        private.mkdir(mode=0o700)
        tools = replay.restart or mode in faults or bool(trace.searches) or mode in ("P2", "forged", "bridge", "broken", "cross")
        turns = 3 if tools and mode != "bridge" else 2
        reqs = []
        wire = []
        read = dict(
            verdict="SEARCH", queries=["booking"], kind="code", purpose="查预约"
        )
        if os.getenv("LAB_FACT"):
            row = dict(
                id="room",
                type="fact",
                source="fixture",
                purpose="共享日历",
                summary="有共享记录",
                evidence="值班员可查占用",
            )
            if os.getenv("LAB_FACT") == "prefetch":
                row["prefetch_on"] = ["预约"]
            (cfg / "knowledge.json").write_text(dumps(dict(entries=[row])))
        answers = [read, fixture["claude"][0], read, fixture["claude"][1]]
        if mode == "invalid":
            answers[0] = {"verdict": "PASS", "candidate": {}}
        draft = fixture["codex"][0]
        draft["candidate"]["summary"] = "W_CANARY"
        args = dict(
            endpoint=endpoint,
            pi=os.path.realpath(shutil.which("pi")),
            codex=os.path.realpath(shutil.which("codex")),
            mode="P2" if turns == 3 else "P0" if mode == "invalid" else mode,
            draft=draft,
            recovery=replay.restart,
            need=need,
        )
        if trace.searches:
            args["term_leads"] = trial_terms.leads()
        start = time.monotonic()
        p = subprocess.run(
            [os.environ["LAB"]],
            env={"TMPDIR": str(private), "HOME": str(private), "PATH": "/usr/bin:/bin"},
            cwd=root,
            input=dumps(args),
            capture_output=True,
            text=True,
            timeout=60,
        )
        stages = list(map(json.loads, p.stdout.splitlines()))
        print(
            mode,
            p.returncode,
            p.stderr[:1100],
            [(s["state"], s["detail"]) for s in stages],
            len(reqs),
            flush=True,
        )
        if mode == "invalid":
            assert (
                len(reqs) == 1
                and stages[-1]["state"] == "BLOCKED_RUNTIME"
                and stages[-1]["detail"] == "BAD_FORMAT"
            )
            continue
        if trace.searches:
            assert p.returncode == 0
            trial_terms.verify(stages, reqs, trace)
            continue
        if replay.enabled:
            assert p.returncode == 0
            replay.verify(stages, reqs)
            continue
        if mode in faults:
            assert injected == [faults[mode]]
            assert len(reqs) == faults[mode] and "W_CANARY" not in dumps(reqs)
            assert len(stages) >= 1 and stages[0]["state"] == "PLAN"
            if mode == "invalidated":
                assert p.returncode != 0 and "STALE" in p.stderr and len(stages) == 1
            else:
                assert p.returncode == 0 and len(stages) == 2
                assert stages[-1] == dict(state="BLOCKED_RUNTIME", detail="NOT_AVAILABLE", trial=None)
            print("PASS denied", mode, len(reqs))
            continue
        if mode in ("broken", "cross"):
            assert (
                stages[-1]["state"] == "BLOCKED_RUNTIME"
                and stages[-1]["detail"]
                == {"broken": "PI_PROTOCOL", "cross": "UNBOUND_SOURCE"}[mode]
            )
            continue
        if mode == "recovery":
            assert [s["state"] for s in stages] == [
                "PLAN",
                "BLOCKED_RUNTIME",
                "REVIEW",
                "HUMAN",
            ]
            assert len(reqs) == 9 and "W_CANARY" not in dumps(reqs[:6])
            continue
        if mode == "forged":
            assert len(reqs) == 3 and stages[-1]["detail"] == "RECEIPT_MISMATCH"
            continue
        assert [s["state"] for s in stages] == ["PLAN", "REVIEW", "HUMAN"]
        n = turns
        expected = (
            {
                "mcp__gex__" + x
                for x in [
                    "search_knowledge",
                    "search_code",
                    "read_skill",
                    "read_source",
                    "submit_gate",
                ]
            }
            if tools
            else set()
        )
        if mode == "bridge":
            expected.remove("mcp__gex__submit_gate")
        assert p.returncode == 0 and len(reqs) == 2 * n
        assert all({t["name"] for t in r.get("tools", [])} == expected for r in reqs)
        assert "W_CANARY" not in dumps(reqs[:n]) and "W_CANARY" in dumps(reqs[n:])
        if os.getenv("LAB_FACT"):
            assert all(
                ("值班员可查占用" in dumps(r)) == (os.getenv("LAB_FACT") == "prefetch")
                for r in reqs
            )
        assert all("function booking" in dumps(reqs[i]) for i in (1, n + 1))
        rows = []
        for stage in stages[1:]:
            proof = stage["trial"]
            assert len(proof["previous"]) == int(not tools)
            for run in proof["previous"] + [proof]:
                assert (
                    run["meter"]["input_tokens"] == 20 * (turns if tools else 1)
                    and run["meter"]["cost_usd"] is None
                )
                rows.append(run)
        print(
            dumps(
                dict(
                    mode=mode,
                    case=case,
                    synthetic=True,
                    ms=round(1000 * (time.monotonic() - start)),
                    processes=len(rows),
                    requests=len(reqs),
                    tools=sum(r["meter"]["tools"] for r in rows),
                    prompt_bytes=sum(r["meter"]["prompt_bytes"] for r in rows),
                    wire_bytes=sum(wire),
                    schema_bytes=sum(
                        len(
                            json.dumps(
                                r.get("tools", []),
                                ensure_ascii=False,
                                separators=(",", ":"),
                            ).encode()
                        )
                        for r in reqs
                        if r.get("tools")
                    ),
                    breakdown=wire,
                )
            )
        )
