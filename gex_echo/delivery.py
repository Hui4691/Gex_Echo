"""Portable read-only export. The external digest checks bytes, not signer identity.

python3 -B -m gex_echo.delivery verify --archive package.zip --sha256 "$TRUSTED_DIGEST"

The v2 ZIP contains manifest.json and exactly the files reviewed at G4.
Do not run candidate code. Offline verification never extracts files or resolves links.
"""

import argparse
import json
import os
import re
import stat
import tempfile
from io import BytesIO
from pathlib import Path
from zipfile import ZIP_STORED, BadZipFile, ZipFile, ZipInfo

from . import assembly, checks
from .documents import decode, encode, mermaid_sources, sha
from .flow import Blocked, digest, require, tx
from .service import ident
from .transport import Client

FORMAT = "pm.delivery/1"
PACKAGE = "pm.delivery/2"
MAX_BYTES = 40 * 1024 * 1024
FIELDS = (
    "deployment_scope",
    "source",
    "source_ids",
    "version",
    "task_id",
    "state",
    "generation",
    "gate",
    "rev",
    "candidate",
    "packet",
)
ROW = ("gate", "generation", "packet", "candidate", "review")
HEX = re.compile(r"[0-9a-f]{64}")


def _member(gate, filename):
    require(
        type(gate) is int and gate in checks.FILES and checks.valid_member_name(filename),
        "INVALID_MEMBER",
    )
    return f"G{gate}/{filename}"


def _digest(value):
    require(type(value) is str and HEX.fullmatch(value), "INVALID_DIGEST")
    return value


def _head(obj, task):
    head = {k: obj[k] for k in FIELDS}
    head["rev"] = obj.get("delivery_rev", head["rev"])
    require(
        head["task_id"] == ident(task)
        and head["state"] == "CLOSED"
        and head["gate"] == 4
        and all(type(head[k]) is int and head[k] > 0 for k in ("rev", "generation", "gate")),
        "NOT_CLOSED",
    )
    _digest(head["version"])
    ident(head["source"])
    checks.text(head["deployment_scope"])
    ids = head["source_ids"]
    require(
        type(ids) is list and ids and len({ident(k) for k in ids}) == len(ids), "INVALID_SOURCES"
    )
    if obj.get("workflow") == "v2":
        head["workflow"] = "v2"
    return head


def _ledger(head, rows):
    require(type(rows) is list and len(rows) == 4, "INCOMPLETE_CHAIN")
    last = 0
    packets = set()
    for gate, row in enumerate(rows, 1):
        require(
            type(row["gate"]) is int
            and row["gate"] == gate
            and type(row["generation"]) is int
            and row["generation"] > last,
            "GENERATION",
        )
        last = row["generation"]  # revisions may leave gaps
        checks.text(row["review"])
        _digest(row["candidate"])
        packets.add(_digest(row["packet"]))
    require(
        all(rows[-1][k] == head[k] for k in ("packet", "candidate", "generation")), "CHAIN_MISMATCH"
    )
    if head.get("workflow") == "v2":
        for row in rows:
            covered = [r["gate"] for r in rows if r["packet"] == row["packet"]]
            require(covered == row.get("approval_gates"), "APPROVAL_SCOPE")
            checks.text(row.get("approval_reason"))
    else:
        require(len(packets) == 4, "CHAIN_MISMATCH")


def _kind(head):
    scope = head["deployment_scope"].lower().split("/")
    return (
        "SYNTHETIC"
        if set(scope) & {"offline", "test", "fixture", "integration", "demo"}
        else "SERVICE_SNAPSHOT"
    )


def _package(head, rows, read):
    """Check the local signed chain, then select the exact public G4 bytes."""
    chain = []
    for row in rows:
        item = read(row)
        require(digest(item) == row["candidate"], f"ARTIFACT_CHANGED G{row['gate']}")
        checks.candidate(
            item,
            row["gate"],
            set(head["source_ids"]),
            [s["rules"] for s in chain],
            workflow="v2",
            upstream=chain[-1] if chain else None,
        )
        chain.append(item)
    final = chain.pop()
    assembly.verify(chain, final)
    meta = final["assembly"]
    manifest = {
        "format": PACKAGE,
        "kind": _kind(head),
        "identity_attested": False,
        "task_id": head["task_id"],
        "rev": head["rev"],
        "generation": head["generation"],
        "template": meta["template"],
        "sources": meta["sources"],
        "files": meta["outputs"],
        "cases": meta["cases"],
        "rules": [r["id"] for r in final["rules"]],
        "gates": [{k: row[k] for k in ("gate", "generation", "candidate")} for row in rows],
        "approvals": [r["approval_gates"] for r in rows if r["gate"] == r["approval_gates"][0]],
    }
    return _archive(manifest, {k: v.encode() for k, v in final["files"].items()})


def _build(head, rows, read):
    _ledger(head, rows)
    if head.get("workflow") == "v2":
        return _package(head, rows, read)
    files, steps, trace = {}, [], {}
    for row in rows:
        gate = row["gate"]
        candidate = read(row)
        require(digest(candidate) == row["candidate"], "ARTIFACT_CHANGED")
        checks.candidate(candidate, gate, set(head["source_ids"]), [s["rules"] for s in steps])
        for rule in candidate["rules"]:
            key = rule["id"]
            item = trace.setdefault(key, {"source": rule["source"], "gates": []})
            require(item["source"] == rule["source"], "SOURCE_REASSIGNED")
            item["gates"].append(gate)
        members = {}
        for name, text in candidate["files"].items():
            path = _member(gate, name)
            body = text.encode("utf-8")
            files[path] = body
            members[name] = {"size": len(body), "sha256": sha(body)}
        require(len({k.lower() for k in members}) == len(members), "AMBIGUOUS_NAMES")
        steps.append(
            dict(
                {k: row[k] for k in ROW},
                summary=candidate["summary"],
                rules=candidate["rules"],
                files=members,
            )
        )
    manifest = {
        "format": FORMAT,
        "kind": _kind(head),
        "identity_attested": False,
        "head": head,
        "gates": steps,
        "trace": trace,
    }
    return _archive(manifest, files)


def _archive(manifest, files):
    files["manifest.json"] = encode(manifest)
    stream = BytesIO()
    with ZipFile(stream, "w") as archive:
        for name in sorted(files):
            item = ZipInfo(name)  # fixed timestamp, no platform-dependent paths
            item.create_system = 3
            item.external_attr = (stat.S_IFREG | 0o600) << 16
            archive.writestr(item, files[name])
    data = stream.getvalue()
    require(len(data) <= MAX_BYTES, "TOO_LARGE")
    head = manifest.get("head", manifest)
    summary = {
        "kind": manifest["kind"],
        "identity_attested": False,
        "archive_sha256": sha(data),
        "manifest_sha256": sha(files["manifest.json"]),
        "size": len(data),
        "files": len(files) - 1,
        "gates": len(manifest["gates"]),
        "rules": len(manifest.get("trace", manifest.get("rules"))),
        "generation": head["generation"],
        "rev": head["rev"],
    }
    if manifest["format"] == PACKAGE:
        summary["approvals"] = len(manifest["approvals"])
    return data, summary


def _check_package(manifest, archive):
    checks.exact(
        manifest,
        (
            "format",
            "kind",
            "identity_attested",
            "task_id",
            "rev",
            "generation",
            "template",
            "sources",
            "files",
            "cases",
            "rules",
            "gates",
            "approvals",
        ),
    )
    require(
        manifest["identity_attested"] is False and manifest["template"] == assembly.TEMPLATE,
        "ASSEMBLY_VERSION",
    )
    require(
        [gate for group in manifest["approvals"] for gate in group] == [1, 2, 3, 4]
        and all(manifest["approvals"]),
        "APPROVAL_SCOPE",
    )
    gates = manifest["gates"]
    require(
        [row["gate"] for row in gates] == [1, 2, 3, 4]
        and gates[-1]["generation"] == manifest["generation"],
        "INCOMPLETE_CHAIN",
    )
    for row in gates:
        _digest(row["candidate"])
    files = {name: archive.read(name) for name in manifest["files"]}
    assembly.validate_package(
        {name: raw.decode("utf-8") for name, raw in files.items()},
        manifest["files"],
        manifest["cases"],
    )
    for source, info in manifest["sources"].items():
        original = source.partition("/")[2]
        require(info["uses"] and set(info["uses"]) <= files.keys(), "UNUSED_SOURCE " + source)
        if original in files:
            require(info["sha256"] == sha(files[original]), "STALE_SOURCE " + source)
    return _archive(manifest, files)


def _check_archive(data):
    with ZipFile(BytesIO(data)) as archive:
        entries = archive.infolist()
        require(
            1 <= len(entries) <= 241 and sum(x.file_size for x in entries) <= MAX_BYTES,
            "INVALID_ARCHIVE",
        )
        seen = set()
        for entry in entries:
            name = entry.filename
            require(
                name == entry.orig_filename
                and name.lower() not in seen
                and entry.compress_type == ZIP_STORED
                and entry.file_size == entry.compress_size
                and not entry.flag_bits
                and stat.S_ISREG(entry.external_attr >> 16),
                "INVALID_MEMBER",
            )
            if name != "manifest.json" and "/" in name:
                prefix, _, base = name.partition("/")
                require(
                    prefix in ("G1", "G2", "G3", "G4") and _member(int(prefix[1]), base) == name,
                    "INVALID_MEMBER",
                )
            seen.add(name.lower())
        manifest = decode(archive.read("manifest.json"))
        if manifest["format"] == PACKAGE:
            rebuilt, summary = _check_package(manifest, archive)
            require(data == rebuilt, "NONCANONICAL_ARCHIVE")
            return summary
        head = _head(manifest["head"], manifest["head"]["task_id"])

        def read(row):
            require(type(row["files"]) is dict and len(row["files"]) <= 60, "INVALID_FILES")
            files = {}
            for name, meta in row["files"].items():
                raw = archive.read(_member(row["gate"], name))
                require(sha(raw) == meta["sha256"] and len(raw) == meta["size"], "FILE_CHANGED")
                files[name] = raw.decode("utf-8")
            return {"summary": row["summary"], "rules": row["rules"], "files": files}

        # Rebuilding checks all metadata, rules, hashes, exact members and canonical bytes.
        rebuilt, summary = _build(head, manifest["gates"], read)
        require(data == rebuilt, "NONCANONICAL_ARCHIVE")
        return summary


def _path(value):
    path = Path(value).absolute()
    require(
        path.parent.resolve(strict=True) == path.parent
        and path.suffix == ".zip"
        and not path.is_symlink(),
        "INVALID_PATH",
    )
    return path


def validate_diagrams(files):
    """Parse candidate diagrams before approval, with no browser or network."""
    for name, body in files.items():
        if not name.endswith(".md"):
            continue
        sources = mermaid_sources(body)
        require(
            len(sources) == len(re.findall(r"(?mi)^\s*```mermaid\b", body)), "DIAGRAM_PARSE " + name
        )
        for index, source in enumerate(sources, 1):
            _parse(source, name, index)


def _parse(source, name, index):
    from xml.etree import ElementTree
    try:
        from mmdr import Diagram
    except ImportError:
        # The isolated launcher may use the system interpreter. Only consult
        # the installation's own environment, never the task directory.
        import sys

        local = (
            Path(__file__).resolve().parents[1]
            / ".venv"
            / "lib"
            / f"python{sys.version_info.major}.{sys.version_info.minor}"
            / "site-packages"
        )
        if local.is_dir() and str(local) not in sys.path:
            sys.path.append(str(local))
        try:
            from mmdr import Diagram
        except ImportError:
            raise Blocked("MISSING_RENDERER mmdr==0.4.2") from None
    try:
        root = ElementTree.fromstring(Diagram(source, backend="merman").svg())
    except (ValueError, RuntimeError, ElementTree.ParseError):
        raise Blocked(f"DIAGRAM_PARSE {name} #{index}") from None
    require(root.tag == "{http://www.w3.org/2000/svg}svg" and len(root), "INVALID_RENDER " + name)


def _render(data):
    """Local parsing for current packages and requested legacy checks. Render each distinct diagram once, without browser or network."""
    rendered = set()
    with ZipFile(BytesIO(data)) as archive:
        for name in archive.namelist():
            if not name.endswith(".md"):
                continue
            sources = mermaid_sources(archive.read(name).decode())
            if name in ("flow.md", "sequence.md", "architecture.md"):
                require(sources, "MISSING_DIAGRAM " + name)
            for index, source in enumerate(sources, 1):
                if source in rendered:
                    continue
                _parse(source, name, index)
                rendered.add(source)
    require(rendered, "MISSING_DIAGRAM")
    return len(rendered)


def verify(path, expected_sha256, *, render=False):
    """Verify against a digest obtained separately from the exporter."""
    _digest(expected_sha256)
    target = _path(path)
    with os.fdopen(os.open(target, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        info = os.fstat(stream.fileno())
        require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_BYTES, "INVALID_ARCHIVE")
        data = stream.read(MAX_BYTES + 1)
    require(len(data) == info.st_size and sha(data) == expected_sha256, "ARCHIVE_CHANGED")
    try:
        summary = _check_archive(data)
        if render or "approvals" in summary:
            count = _render(data)
            if render:
                summary["rendered_diagrams"] = count
        return summary
    except (BadZipFile, LookupError, TypeError, ValueError, RecursionError, EOFError):
        raise Blocked("INVALID_ARCHIVE") from None


def export(service, actor, task_id, destination):
    """Export a closed revision without requesting changes or accepting model paths."""
    client = Client(service, actor)
    target = _path(destination)
    require(not target.exists(), "DESTINATION_EXISTS")

    def call(command, **params):
        return client.call(command, task_id=ident(task_id), **params)

    def read(row):
        return call("read_artifact", generation=row["generation"], candidate=row["candidate"])

    first = call("open_work")
    head = _head(first, task_id)
    rows = call("read_manifest")
    anchor = digest([first, rows])
    data, summary = _build(head, rows, read)
    with tempfile.TemporaryDirectory(dir=target.parent) as temp:
        staged = Path(temp, "delivery.zip")
        with staged.open("xb") as f:
            os.fchmod(f.fileno(), 0o600)
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        require(verify(staged, summary["archive_sha256"]) == summary, "READBACK_MISMATCH")
        with tx(service.db):
            for row in rows:
                require(digest(read(row)) == row["candidate"], "ARTIFACT_CHANGED")
            final = call("read_manifest")
            require(digest([call("open_work"), final]) == anchor, "REVISION_CHANGED")
            # Atomic no-overwrite publication. Never extract into a working tree.
            os.link(staged, target, follow_symlinks=False)
    return summary


def main():
    parser = argparse.ArgumentParser(description="Verify a read-only four-gate snapshot.")
    sub = parser.add_subparsers(required=True, dest="operation")
    offline = sub.add_parser("verify")
    offline.add_argument("--archive", required=True, type=Path)
    offline.add_argument("--sha256", required=True)
    offline.add_argument(
        "--render", action="store_true", help="Parse Mermaid diagrams locally with mmdr"
    )
    args = parser.parse_args()
    try:
        result = verify(args.archive, args.sha256, render=args.render)
        print(json.dumps(result, indent=2))
    except Blocked as exc:
        if args.render:
            raise SystemExit(str(exc)) from None
        raise SystemExit("DELIVERY_UNAVAILABLE") from None
    except (OSError, ValueError, TypeError, LookupError, RecursionError):
        raise SystemExit("DELIVERY_UNAVAILABLE") from None


if __name__ == "__main__":
    main()
