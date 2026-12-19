"""Try handles from a disconnected R1 after the host reopens its ledger."""

import json
from hashlib import sha256


class Replay:
    failures = {
        "bad-archive": (4, "RESEARCH_SNAPSHOT_UNAVAILABLE"),
        "old-staged": (4, "NO_SUBMISSION"),
        "old-ref": (5, "UNBOUND_SOURCE"),
        "old-receipt": (6, "RECEIPT_MISMATCH"),
    }

    def __init__(self, mode):
        self.mode = mode
        self.enabled = mode in self.failures or mode in ("old-page", "restore-archive")
        self.restart = self.enabled or mode == "recovery"
        self.old = {}
        self.cursor_denied = False
        self.damaged = False

    def sources(self, root):
        self.root = root
        files = ["booking.ts"]
        (root / files[0]).write_text("function booking() {}")
        if self.mode == "old-page":
            for extra in ("queue.ts", "rooms.ts"):
                (root / extra).write_text(f"// booking in {extra}")
                files.append(extra)
        return files

    def damage(self):
        # Only the temporary HOME created for this one lab process.
        base = self.root / "tmp/.local/share/gex-echo-community/research"
        archive, = base.iterdir()
        if archive.resolve() != archive or not archive.is_file() or archive.stat().st_nlink != 1:
            raise ValueError("expected one disposable archive")
        saved = archive.read_bytes()
        assert sha256(saved).hexdigest() == archive.name
        (self.root / "booking.ts").write_text("function booking() { LIVE_CANARY }")
        archive.write_bytes(saved.replace(b"function booking()", b"function bookingXX"))
        assert sha256(archive.read_bytes()).hexdigest() != archive.name
        if self.mode == "restore-archive":
            archive.write_bytes(saved)
            assert sha256(archive.read_bytes()).hexdigest() == archive.name

        self.damaged = True

    def position(self, index):
        if not self.restart or index <= 3:
            return index
        # The old cursor costs one tool round before starting over.
        if self.mode == "old-page" and index > 4:
            return index - 4
        return index - 3

    def observe(self, index, result):
        if index == 2:
            self.old["ref"] = result["evidence_ref"]
            if self.mode == "old-page":
                self.old["cursor"] = result["cursor"]
        elif index == 3:
            self.old["receipt"] = result["receipt"]
            if self.mode in ("bad-archive", "restore-archive"):
                self.damage()
        elif self.mode == "old-page" and index == 5:
            assert result == {"error": "STALE"}
            self.cursor_denied = True
        elif "evidence_ref" in result:
            assert result["evidence_ref"] != self.old["ref"]
            if self.mode == "old-page":
                assert result["cursor"] != self.old["cursor"]
        elif "receipt" in result:
            assert result["receipt"] != self.old["receipt"]

    def inject(self, index, answer, arg):
        if self.mode == "old-page" and index == 4:
            arg["cursor"] = self.old["cursor"]
        elif self.mode == "old-ref" and index == 5:
            arg["evidence_refs"] = [self.old["ref"]]
        elif (self.mode, index) in (("old-staged", 4), ("old-receipt", 6)):
            return {"receipt": self.old["receipt"]}
        return answer

    def verify(self, stages, reqs):
        assert stages[0]["state"] == "PLAN"
        assert stages[1] == dict(state="BLOCKED_RUNTIME", detail="PI_PROTOCOL", trial=None)
        # Before the test injects a stale handle the new client sees none of them.
        assert all(v not in json.dumps(reqs[3]) for v in self.old.values())
        if self.mode in ("bad-archive", "restore-archive"):
            assert self.damaged
        assert "LIVE_CANARY" not in json.dumps(reqs)
        assert "function bookingXX" not in json.dumps(reqs)
        if self.mode in ("old-page", "restore-archive"):
            cut = 7 if self.mode == "old-page" else 6
            if self.mode == "old-page":
                assert self.cursor_denied
            assert len(reqs) == cut + 3
            assert [s["state"] for s in stages[2:]] == ["REVIEW", "HUMAN"]
            assert "W_CANARY" not in json.dumps(reqs[:cut])
            assert "W_CANARY" in json.dumps(reqs[cut:])
            assert "function booking()" in json.dumps(reqs[cut-2])
            plan = stages[2]["trial"]
            assert len(plan["disclosures"]) == 1
            assert plan["evidence_refs"] == [plan["disclosures"][0]["ref"]]
            assert self.old["ref"] not in plan["evidence_refs"]
            assert plan["terminal"]["receipt"] != self.old["receipt"]
        else:
            count, reason = self.failures[self.mode]
            assert len(stages) == 3 and len(reqs) == count
            assert "W_CANARY" not in json.dumps(reqs)
            assert stages[-1] == dict(state="BLOCKED_RUNTIME", detail=reason, trial=None)
        print("PASS fresh session", self.mode)
