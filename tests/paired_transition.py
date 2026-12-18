"""Validation helper for replay gate transitions."""

_HEADER_KEYS = ("task", "gen", "rev", "candidate", "approved_hash", "state")
_STATE_KEYS = ("generation", "rev", "gate", "state", "candidate", "task_id")


def _require(condition, message):
    if not condition:
        raise ValueError(message)


def _positive_int(value, name):
    _require(type(value) is int and value > 0, f"{name} must be a positive integer")


def _gate(value, name):
    _require(type(value) is int and value in (2, 3), f"{name} must be integer 2 or 3")
    return value


def _nonempty_str(value, name):
    _require(isinstance(value, str) and value, f"{name} must be a nonempty string")


def _validate_record(record, label):
    _require(isinstance(record, dict), f"{label} must be a dict")
    _require(
        all(key in record for key in _HEADER_KEYS), f"{label} is missing a required key"
    )

    _nonempty_str(record["task"], f"{label}.task")
    _positive_int(record["gen"], f"{label}.gen")
    _positive_int(record["rev"], f"{label}.rev")
    _nonempty_str(record["candidate"], f"{label}.candidate")
    _nonempty_str(record["approved_hash"], f"{label}.approved_hash")

    state = record["state"]
    _require(isinstance(state, dict), f"{label}.state must be a dict")
    _require(
        all(key in state for key in _STATE_KEYS),
        f"{label}.state is missing a required key",
    )

    _positive_int(state["generation"], f"{label}.state.generation")
    _positive_int(state["rev"], f"{label}.state.rev")
    _gate(state["gate"], f"{label}.state.gate")
    _nonempty_str(state["state"], f"{label}.state.state")
    _nonempty_str(state["candidate"], f"{label}.state.candidate")
    _nonempty_str(state["task_id"], f"{label}.state.task_id")
    return state


def check_transition(before, after, gate):
    """Validate a before/after transition for gate 2 or 3, raising ValueError on mismatch."""
    expected_gate = _gate(gate, "gate")
    before_state = _validate_record(before, "before")
    after_state = _validate_record(after, "after")

    for key in ("task", "gen", "rev", "candidate", "approved_hash"):
        _require(before[key] == after[key], f"header {key} must match")

    for label, record, state in (
        ("before", before, before_state),
        ("after", after, after_state),
    ):
        _require(state["gate"] == expected_gate, f"{label}.state.gate must match gate")
        _require(
            state["task_id"] == record["task"], f"{label}.state.task_id must match task"
        )
        _require(
            state["candidate"] == record["candidate"],
            f"{label}.state.candidate must match candidate",
        )

    _require(
        before_state["generation"] == before["gen"],
        "before.state.generation must equal gen",
    )
    _require(before_state["rev"] == before["rev"], "before.state.rev must equal rev")
    expected_before = "HUMAN" if expected_gate == 2 else "REVIEW"
    _require(
        before_state["state"] == expected_before,
        f"before.state.state must be {expected_before}",
    )

    _require(
        after_state["generation"] == before["gen"] + 1,
        "after.state.generation must equal gen + 1",
    )
    _require(
        after_state["rev"] > before["rev"], "after.state.rev must be greater than rev"
    )
    _require(after_state["state"] == "PLAN", "after.state.state must be PLAN")
