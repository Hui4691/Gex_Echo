"""Same inert button as the historical R2 control, with worker preflight enabled."""
import json
from test_rust_engine import Engine, sample, RUST


def check():
    fx = Engine()
    try:
        fx.setUp()
        assert fx.binary == RUST
        fx.enable_browser()
        draft = json.loads((fx.bin / "3W").read_text())
        html = sample.UI.replace("hidden=false", "hidden=true")
        assert html != sample.UI
        draft["candidate"]["files"]["prototype.html"] = html
        fx.set("3W", draft)
        status = fx.reply(fx.reply(fx.start()))
        assert (status["gate"], status["state"], status["detail"]) == (3, "BLOCKED_RUNTIME", "G3_SELF_CHECK_FAILED")
        seen = [json.loads(row) for row in (fx.bin / "seen").read_text().splitlines()]
        gate = [r for r in seen if r["gate"] == 3]
        assert [r["phase"] for r in gate] == ["W", "W"]
        assert gate[1]["self_check"]["prototype"] == html
        assert "plan" not in gate[1]
        print("PASS G3 dead control stopped before R1 after one attempt to repair")
    finally:
        fx.doCleanups()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    check()
