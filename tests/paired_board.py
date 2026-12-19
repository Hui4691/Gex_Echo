"""Paired Linux build, actual board watcher and local Multica command simulator."""

from copy import deepcopy
import sqlite3
import sys
import tempfile
from contextlib import ExitStack, closing
from pathlib import Path
from uuid import uuid4

from paired_cli import REVIEW_STOPS, deployment, verify_usage
from test_rust_board import Watcher


def check_ambiguous(w, stop, counts):
    saved = deepcopy(w.state)
    before = counts()
    for role in ("notice", "reply"):
        original = w.comment("通过") if role == "reply" else w.state["comments"][-1]
        w.state["comments"].append(dict(original, content="冲突内容"))
        w.save()
        w.cli(error="MULTICA_COMMENTS")
        assert counts() == before and w.state["sent"] == saved["sent"]
        w.state = deepcopy(saved)
        w.save()
        assert w.cli() == stop and counts() == before
    print("PASS conflicting notice and approval", flush=True)


def verify_rounds(w, reviews, counts):
    """Check every reply against the current notification on the same card."""
    previous_rev = 0
    previous_notification = next(reversed(w.state["sent"].values()))
    for gate in REVIEW_STOPS[reviews]:
        stop = w.wait()
        assert (stop["state"], stop["gate"]) == ("HUMAN", gate)
        assert "route_preview" not in stop
        if w.config.get("require_all_gates"):
            assert stop["require_all_gates"] is True and stop["review_gates"] == [gate]
            assert stop["risk"]["opinions"]["W"]["count"] == 1
        assert stop["card"] == "mc_" + w.issue and stop["rev"] > previous_rev
        expected = (gate, 2 * gate + int(gate == 4))
        assert counts() == expected
        sent_before = dict(w.state["sent"])
        current_notification = next(reversed(sent_before.values()))
        assert current_notification != previous_notification
        if previous_rev == 0:
            check_ambiguous(w, stop, counts)
        w.comment(f"V{stop['generation']} R{stop['rev']} 通过", parent_id=previous_notification)
        invalid = [
            {"author_id": str(uuid4())},
            {"revision": 2},
            {"source_task_id": "tool"},
            {"parent_id": None},
            {"parent_id": previous_notification},
            {"author_type": "agent", "author_id": w.state["card"]["creator_id"]},
        ]
        for fields in invalid:
            w.comment("通过", **fields)
        assert w.cli() == stop
        assert w.state["sent"] == sent_before and counts() == expected
        w.comment("通过")
        after = w.cli()
        assert after["card"] == stop["card"] and after["rev"] > stop["rev"]
        assert counts() == expected
        print("accepted", gate, after["state"], flush=True)
        previous_rev = stop["rev"]
        previous_notification = current_notification
    assert after["state"] == "CLOSED" and w.state["card"]["status"] == "done"
    uri = w.cfg.with_name("board.sqlite").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        ((task,),) = db.execute("SELECT task FROM binding").fetchall()
    verify_usage(w.cli("usage", task), interrupted_phase="R1")
    assert w.cli()["state"] == "IDLE" and counts() == (4, 9)
    return after


def attach(w, reviews, stack, configure=None):
    """Use only the checkout simulator for board traffic, never a user profile."""
    temp = stack.enter_context(tempfile.TemporaryDirectory())
    _, _, routes, env, _, need, servers, cfg, _ = deployment(Path(temp), stack, reviews)
    if configure:
        configure(servers)
    assert (w.fx.bin / "multica").is_file() and (
        w.home / ".local/bin/multica"
    ).is_file()
    w.env.update(GEX_AGENT_ROUTES=str(routes), PATH=f"{w.fx.bin}:{env['PATH']}")
    for name in ["codex", "claude"]:
        (w.fx.bin / name).write_text('#!/bin/sh\n: >"$0.called"\nexit 1\n')
    w.config["review_count"] = reviews
    w.state["card"]["description"] = need

    def counts():
        for name in ["codex", "claude"]:
            assert not (w.fx.bin / (name + ".called")).exists()
        assert not any(server.errors for server in servers.values())
        return tuple(len(s.calls) for s in servers.values())

    stack.callback(counts)
    return cfg, counts


def exercise(reviews, *, strict=False):
    with ExitStack() as stack:
        w = Watcher()
        stack.callback(w.doCleanups)
        w.setUp()
        cfg, counts = attach(w, 1 if strict else reviews, stack)
        if strict:
            w.config.update(review_count=reviews, require_all_gates=True)
        card = w.state["card"]
        card.update(creator_type="agent", creator_id=str(uuid4()))
        card["requester_id"] = w.owner
        for change in (
            {"requester_id": None},
            {"requester_id": str(uuid4())},
            {"project_id": str(uuid4())},
            {"assignee_type": "agent", "assignee_id": str(uuid4())},
        ):
            w.state["card"] = dict(card, **change)
            w.save()
            assert w.cli()["state"] == "IDLE"
            assert not w.state["sent"] and counts() == (0, 0)
        w.state["card"] = card
        w.save()
        st = w.cli()
        print(st["state"], st.get("detail"), counts(), flush=True)
        assert st["state"] == "PLAN", str(st)[:360]
        endpoint = Path(cfg["reviewer"]["socket"])
        backup = endpoint.with_suffix(".paused")
        endpoint.rename(backup)
        try:
            first_stop = w.cli()
            assert first_stop["state"] == "BLOCKED_RUNTIME" and not w.state["sent"]
            # Simulate a successful post invisible to the first read-back.
            clients = [w.fx.bin / "multica", w.home / ".local/bin/multica"]
            originals = {path: path.read_text() for path in clients}
            try:
                for path, source in originals.items():
                    assert source.count('return state["comments"]') == 1
                    path.write_text(source.replace('return state["comments"]', 'return []'))
                w.cli(error="MULTICA_RECEIPT")
                sent = deepcopy(w.state["sent"])
                assert len(sent) == 1 and counts() == (1, 0)
            finally:
                for path, source in originals.items():
                    path.write_text(source)
            blocked = w.cli()
            assert blocked == first_stop
            assert w.state["sent"] == sent and len(w.state["comments"]) == 1
            print("PASS lost read-back, single post", flush=True)
            print(blocked["state"], blocked.get("detail"), counts(), flush=True)
            assert (
                blocked["state"] == "BLOCKED_RUNTIME"
                and blocked["detail"] == "PI_ENDPOINT"
            )
            assert w.cli() == blocked
        finally:
            backup.rename(endpoint)
        assert counts() == (1, 0)
        assert len(w.state["sent"]) == 1 and "Pi" in w.state["comments"][-1]["content"]
        w.comment("重试", author_id=str(uuid4()))
        assert w.cli() == blocked and counts() == (1, 0)
        w.comment("重试")
        resumed = w.cli()
        print(resumed["state"], resumed.get("detail"), counts(), flush=True)
        assert resumed["state"] == "PLAN" and resumed["rev"] > blocked["rev"]
        final = verify_rounds(w, reviews, counts)
        assert len(list(Path(final["folder"]).glob("*.zip"))) == 1
        print("PASS board", reviews, counts(), "CLOSED", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    for n in map(int, sys.argv[1:]) if sys.argv[1:] else (4, 2, 1):
        exercise(n)
