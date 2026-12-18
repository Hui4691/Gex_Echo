"""User-configured clients. Model selection belongs to the clients."""

import json
from dataclasses import asdict, dataclass
from hashlib import sha256
from pathlib import Path


@dataclass(frozen=True)
class Route:
    harness: str
    binary: str = ""

    def __post_init__(self):
        if self.harness not in ("codex", "claude-code") or not isinstance(self.binary, str):
            raise ValueError("UNKNOWN_HARNESS")
        if self.binary and not Path(self.binary).is_absolute():
            raise ValueError("BINARY_PATH")


@dataclass(frozen=True)
class ModelRoutes:
    worker: Route = Route("codex")
    reviewer: Route = Route("claude-code")

    def __post_init__(self):
        if not isinstance(self.worker, Route) or not isinstance(self.reviewer, Route):
            raise ValueError("MISSING_ROUTE")
        if self.worker.harness == self.reviewer.harness or (
            self.worker.binary
            and self.reviewer.binary
            and Path(self.worker.binary).resolve() == Path(self.reviewer.binary).resolve()
        ):
            raise ValueError("HARNESS_CONFLICT")

    def route(self, phase):
        return {"W": self.worker, "R1": self.reviewer, "R2": self.reviewer}[phase]

    def expected(self, phase):
        return ("W" if phase == "W" else "R", self.route(phase).harness)

    @property
    def fingerprint(self):
        return sha256(json.dumps(asdict(self), sort_keys=True).encode()).hexdigest()
