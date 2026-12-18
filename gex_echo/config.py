"""One private ledger per installation. Keep legacy project and route identities stable."""

import json
import os
import re
from dataclasses import dataclass
from pathlib import Path

from .flow import digest, require

DEFAULT = Path.home() / ".local/share/gex-echo-community/board/board.json"
LEGACY_SCOPE = "board/generic"
LEGACY_PROFILES = {"cloud": "cloud", "local": "local"}


@dataclass(frozen=True)
class Settings:
    root: Path
    name: str
    output: Path
    scope: str
    channels: dict
    binding: str


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def require_owner(path):
    """Local privileged actions use the OS account owning this installation."""
    database = path.parent / "board.sqlite"
    require(
        os.getuid() == os.geteuid() == path.stat().st_uid == database.stat().st_uid,
        "FORBIDDEN",
    )


def channels(obj):
    if "channels" in obj:
        require("id" not in obj and "multica" not in obj, "MIXED_CONFIG")
        result = obj["channels"]
    else:
        result = {}
        if obj.get("id"):
            result["alma"] = {"id": obj["id"]}
        if obj.get("multica"):
            result["multica"] = obj["multica"]
    require(
        isinstance(result, dict)
        and result
        and all(isinstance(v, dict) for v in result.values()),
        "BAD_CHANNELS",
    )
    require("local" not in result or result == {"local": {}}, "LOCAL_ONLY")
    return result


def destination(obj, base):
    spec = obj["project"]
    if isinstance(spec, str):  # Original board.json, including native task wrappers.
        root, folder = Path(spec), "deliveries"
    else:
        require(isinstance(spec, dict), "BAD_PROJECT")
        root, folder = Path(spec["root"]), spec.get("output", "deliveries")
    root = (base / root).resolve(strict=True)
    require(root.is_dir(), "BAD_PROJECT_ROOT")
    require(
        isinstance(folder, str)
        and folder
        and not Path(folder).is_absolute()
        and not any(part in ("..", ".gex") for part in Path(folder).parts),
        "BAD_OUTPUT",
    )
    output = root / folder
    require(output != root and output.resolve() == output, "BAD_OUTPUT")
    return root, output


def settings(obj, base):
    targets = channels(obj)
    root, output = destination(obj, base)
    spec = obj["project"]
    alma_id = targets.get("alma", {}).get("id")
    if isinstance(spec, str):
        return Settings(
            root, root.name, output, LEGACY_SCOPE, targets, digest([str(root), alma_id])
        )
    if "multica" in targets:
        require(targets["multica"].get("profile"), "MULTICA_PROFILE")
    name = spec.get("name")
    key = spec.get("key")
    require(
        isinstance(name, str)
        and name.strip()
        and len(name) <= 80
        and name.isprintable(),
        "BAD_PROJECT_NAME",
    )
    require(
        isinstance(key, str) and re.fullmatch("[a-zA-Z0-9_-]{1,64}", key),
        "BAD_PROJECT_KEY",
    )
    return Settings(
        root,
        name,
        output,
        "project/" + key,
        targets,
        digest([str(root), name, str(output), key, sorted(targets), alma_id]),
    )


def adapters(cfg, injected=None):
    """Load just the enabled drivers. Optional modules need not even be installed."""
    for kind in sorted(cfg.channels):
        spec = cfg.channels[kind]
        if injected is not None and injected.kind == kind:
            driver = injected
        elif kind == "alma":
            from .alma import Alma

            driver = Alma(spec["id"], cfg.root)
        elif kind == "multica":
            from .multica import Multica

            driver = Multica(spec)
        elif kind == "local":
            from .local import Local

            driver = Local()
        else:
            raise ValueError(f"Unknown channel: {kind}")
        driver.project_name = cfg.name
        yield driver


def issue_projects(obj):
    """Explicit owner-configured issue IDs only. Issue text cannot select storage."""
    result = {}
    default = obj["project"]
    keys = {default.get("key")} if isinstance(default, dict) else set()
    for project in obj.get("issue_projects", []):
        key = project["key"]
        require(key not in keys and project["issues"], "DUPLICATE_PROJECT")
        keys.add(key)
        for issue in project["issues"]:
            require(issue not in result, "DUPLICATE_ISSUE")
            result[issue] = project
    return result


def routed_config(obj, project):
    spec = channels(obj)["multica"]
    require(spec.get("agent"), "NATIVE_ONLY")
    driver = dict(spec)
    driver.setdefault("profile", LEGACY_PROFILES[spec.get("instance", "local")])
    return dict(
        project=project,
        channels={"multica": driver},
        workflow=obj.get("workflow", "v1"),
        review_count=obj.get("review_count", 4),
    )
