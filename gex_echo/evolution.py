"""Post-close, local-only method review. The worker and reviewer have no write API."""

import argparse
import json
import os
import re
import sqlite3
import subprocess
import sys
from contextlib import closing, contextmanager
from difflib import unified_diff
from pathlib import Path

from . import config
from .flow import Blocked, digest, require
from .routes import ModelRoutes
from .runtime import Runtime, RuntimeBlocked
from .runtime.protocol import decode, sha
from .skills import methods

_HOME = Path.home() / ".local/share/gex-echo-community/methods"
_SIGNALS = ("correction", "joint-miss", "test", "review", "production", "positive", "false-alarm")
_CAUSES = {
    "source": "补来源或核对过期证据",
    "directory": "调整可发现性、权限或补读额度",
    "worker": "W",
    "reviewer": "R",
    "direction": "仅本单或另行复用项目决定",
    "preference": "个人偏好另行处理",
}
_ANCHORS = dict(original="miss", alternative="ok", excluded="outside")
_TARGET = re.compile(r"[WR]/[a-z][a-z0-9-]{0,63}")


def _json(data):
    return json.dumps(data, ensure_ascii=False, sort_keys=True, indent=2) + "\n"


def _git(*args, data=None):
    cmd = [
        "git",
        "-c",
        "user.name=Gex Echo",
        "-c",
        "user.email=local@localhost",
        "--git-dir",
        str(_HOME / "active.git"),
        *args,
    ]
    return subprocess.run(
        cmd, input=data, text=True, encoding="utf-8", capture_output=True, check=True
    ).stdout.strip()


def active():
    """The complete runtime manifest is one Git tree. Readers use one revision."""
    if (
        not (_HOME / "active.git/refs/heads/main").exists()
        and not (_HOME / "active.git/packed-refs").exists()
    ):
        return "", {}
    head = _git("rev-parse", "refs/heads/main")
    return head, json.loads(_git("show", head + ":methods.json"))


def _commit(head, records, change):
    for folder in (_HOME, _HOME / "active.git"):
        require(
            not folder.is_symlink() and (not folder.exists() or folder.stat().st_uid == os.getuid()),
            "FORBIDDEN",
        )
    if not head:
        _HOME.mkdir(parents=True, exist_ok=True, mode=0o700)
        _git("init", "--bare", "--initial-branch=main")
    files = []
    for filename, data in (("methods.json", records), ("change.json", change)):
        blob = _git("hash-object", "-w", "--stdin", data=_json(data))
        files.append(f"100644 blob {blob}\t{filename}\n")
    tree = _git("mktree", data="".join(files))
    commit = _git(
        "commit-tree", tree, *(["-p", head] if head else []), "-m", change["action"] + " " + change["name"]
    )
    require(json.loads(_git("show", commit + ":methods.json")) == records, "INSTALL_MISMATCH")
    _git("update-ref", "refs/heads/main", commit, head or "0" * len(commit))
    require(active() == (commit, records), "INSTALL_MISMATCH")
    expected = methods.effective(records, change["scope"])
    package = methods.specialties(change["scope"])
    require(package["methods"] == expected, "INSTALL_MISMATCH")
    return dict(commit=commit, version=package["version"], **change)


@contextmanager
def _ledger(path):
    """Derive project and authorization from the installation, never model text."""
    database = path.parent / "board.sqlite"
    config.require_owner(path)
    installation = config.read(path)
    require(installation.get("workflow") == "v2", "V2_REQUIRED")
    cfg = config.settings(installation, path.parent)
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        require(
            db.execute("SELECT 1 FROM deployment WHERE scope=?", (cfg.scope,)).fetchone(), "WRONG_PROJECT"
        )
        yield db, cfg.scope


def _closed(path, task):
    from .service import Ledger

    with _ledger(path) as (db, scope):
        row = db.execute(
            """SELECT t.version, a.packet, a.seal FROM task t JOIN attempt a ON t.id=a.task
               JOIN decision d ON d.packet=a.packet
               WHERE t.id=? AND a.head=1 AND a.valid=1 AND a.state='CLOSED'
                 AND a.gate=4 AND t.paused IS NULL""",
            (task,),
        ).fetchone()
        require(row, "CLOSED_TASK_REQUIRED")
        Ledger(db).get(row[0])
    return dict(project=scope, task=task, version=row[0], packet=row[1], seal=row[2])


def _model(runtime, phase, payload):
    prompt = _json(payload)
    binding = digest([phase, prompt])
    result = runtime.run(phase, prompt, binding)
    proof = result.evidence
    require(
        proof.get("phase") == phase
        and proof.get("binding") == binding
        and proof.get("harness") == runtime.routes.route(phase).harness
        and proof.get("prompt_sha256") == sha(prompt)
        and proof.get("text_sha256") == sha(result.text)
        and proof.get("run_id")
        and not proof.get("fixture_only"),
        "RUN_MISMATCH",
    )
    return decode(result.text), proof


def _text(value):
    require(isinstance(value, str) and value.strip(), "MISSING_CONTENT")
    return value.strip()


def _samples(cases, scope):
    names = set(_ANCHORS) | {"independent"}
    if scope == "*":
        names.add("cross_project")
    require(set(cases) == names, "MISSING_CASES")
    samples = {}
    for key, row in cases.items():
        require(
            isinstance(row, dict)
            and row.get("expected") in _ANCHORS.values()
            and row.get("evidence")
            and row.get("case"),
            "HUMAN_LABEL_REQUIRED",
        )
        if key in _ANCHORS:
            require(_ANCHORS[key] == row["expected"], "WRONG_CASE_TYPE")
        text = _text(row["case"])
        require(_text(row["evidence"]) in text, "HUMAN_QUOTE_MISMATCH")
        index = digest(text)[:16]
        require(index not in samples, "DUPLICATE_CASE")
        samples[index] = text
    return samples


def _compare(cases, result):
    comparison = {}
    for name, row in cases.items():
        text = row["case"].strip()
        actual = result[digest(text)[:16]]
        quote = _text(actual.get("evidence"))
        comparison[name] = dict(
            expected=row["expected"],
            observed=actual["result"],
            expected_evidence=row["evidence"],
            observed_evidence=quote,
            reason=_text(actual["reason"]),
            matched=actual["result"] == row["expected"]
            and quote in text
            and row["evidence"].strip() in quote,
        )
    return comparison


class Evolution:
    def __init__(self, path, runtime=None):
        self.path = Path(path).resolve(strict=True)
        self.project = config.settings(config.read(self.path), self.path.parent).scope
        self.folder = self.path.parent / "learning"
        self.runtime = runtime or Runtime(ModelRoutes())

    def list(self):
        tasks = []
        if (self.path.parent / "board.sqlite").exists():
            with _ledger(self.path) as (db, _):
                db.row_factory = sqlite3.Row
                tasks = [
                    dict(r)
                    for r in db.execute(
                        """SELECT a.task, b.external_id AS card, a.state,
                              count(CASE WHEN c.action='RETURN' THEN 1 END) AS owner_returns
                       FROM attempt a JOIN binding b ON b.task=a.task
                       LEFT JOIN (challenge c JOIN decision d USING(nonce)) ON c.task=a.task
                       WHERE a.head=1 AND b.actor='local'
                       GROUP BY a.task ORDER BY owner_returns DESC, a.rowid DESC"""
                    )
                ]
        return dict(
            project=self.project,
            package=methods.specialties(self.project),
            tasks=tasks,
            records=sorted(p.name for p in self.folder.glob("*.json")),
        )

    def reads(self, task):
        from .service import Ledger

        receipts = []
        with _ledger(self.path) as (db, _):
            vault = Ledger(db)
            for gen, gate, body in db.execute(
                "SELECT gen,gate,body FROM attempt WHERE task=? ORDER BY gen", (task,)
            ):
                data = json.loads(body)
                for phase in ("W", "R1", "R2"):
                    key = data.get(phase, {}).get("evidence")
                    if key:
                        usage = vault.get(key).get("usage", {})
                        receipts.append(dict(gen=gen, gate=gate, phase=phase, usage=usage))
        return receipts

    def _save(self, kind, value):
        self.folder.mkdir(mode=0o700, exist_ok=True)
        key = digest(value)
        file = self.folder / (kind + "-" + key + ".json")
        if not file.exists():
            with file.open("x", encoding="utf-8") as out:
                out.write(_json(value))
        return dict(id=key, **self._get(kind, key))

    def _get(self, kind, key):
        require(re.fullmatch("[a-f0-9]{64}", key), "BAD_ID")
        path = self.folder / (kind + "-" + key + ".json")
        require(path.resolve() == path and path.stat().st_uid == os.getuid(), "FORBIDDEN")
        value = config.read(path)
        require(digest(value) == key, "STALE_BINDING")
        return value

    def record(self, task, signal, cause, note):
        require(signal in _SIGNALS and cause in _CAUSES, "BAD_FEEDBACK")
        return self._save(
            "feedback",
            dict(
                source=_closed(self.path, task),
                signal=signal,
                cause=cause,
                note=_text(note),
                action=_CAUSES[cause],
            ),
        )

    def propose(self, feedback, key, scope, invalid_if, method=None, retire=False):
        item = self._get("feedback", feedback)
        role = item["action"]
        require(role in ("W", "R"), "NOT_A_METHOD")
        name = role + "/" + key
        require(scope in (self.project, "*") and _TARGET.fullmatch(name), "BAD_SCOPE")
        require(item["source"] == _closed(self.path, item["source"]["task"]), "SOURCE_CHANGED")
        _, records = active()
        package = methods.effective(records, scope)
        before = package.get(name)
        proof = None
        if retire:
            require(before and method is None, "NOT_AVAILABLE")
        else:
            if method is None:
                method, proof = _model(
                    self.runtime,
                    "W",
                    dict(
                        prompt="只提炼适用于目标角色的方法。保留适用、排除条件及必问问题或独立反例。"
                        "返回 JSON，四个字段均为字符串，title、trigger、exclude、detail。",
                        role=role,
                        previous=before,
                        feedback=item["note"],
                    ),
                )
            require(
                isinstance(method, dict) and set(method) == {"title", "trigger", "exclude", "detail"},
                "BAD_METHOD",
            )
            method = {k: _text(v) for k, v in method.items()}
            require(method["trigger"] != method["exclude"], "BAD_METHOD")
            require(
                all(
                    method["detail"] != m["detail"] or method["trigger"] != m["trigger"]
                    for m in package.values()
                ),
                "DUPLICATE_METHOD",
            )
        diff = "".join(
            unified_diff(
                _json(before).splitlines(True), _json(method).splitlines(True), fromfile=name, tofile=name
            )
        )
        return self._save(
            "candidate",
            dict(
                feedback=feedback,
                name=name,
                scope=scope,
                method=method,
                invalid_if=_text(invalid_if),
                before=before,
                base=records.get(scope, {}).get(name),
                diff=diff,
                worker=proof,
            ),
        )

    def _sources(self, candidate, cases):
        feedback = self._get("feedback", candidate["feedback"])
        source = feedback["source"]
        role = _CAUSES.get(feedback["cause"])
        require(
            source["project"] == self.project
            and candidate["scope"] in (self.project, "*")
            and _TARGET.fullmatch(candidate["name"])
            and candidate["name"][0] == role == feedback["action"],
            "BAD_SCOPE",
        )
        require(source == _closed(self.path, source["task"]), "SOURCE_CHANGED")
        independent = cases["independent"]
        require(independent["task"] != source["task"], "INDEPENDENT_CASE_REQUIRED")
        evidence = [source, _closed(self.path, independent["task"])]
        if candidate["scope"] == "*":
            other = cases["cross_project"]
            extra = _closed(Path(other["config"]).resolve(strict=True), other["task"])
            require(extra["project"] != self.project, "OTHER_PROJECT_REQUIRED")
            evidence.append(extra)
        return evidence

    def challenge(self, candidate, cases):
        draft = self._get("candidate", candidate)
        samples = _samples(cases, draft["scope"])
        evidence = self._sources(draft, cases)
        # Freeze the operator's labels first. R1 receives only unlabelled text.
        rubric = self._save("rubric", dict(candidate=candidate, cases=cases, owner=os.getuid()))
        result, proof = _model(
            self.runtime,
            "R1",
            dict(
                prompt="独立检验拟用方法能否正确区分遗漏、合理方案和不适用。退役时检验保留的同角色方法。"
                "按样本编号返回 JSON 对象，各值包含 result（miss、ok 或 outside）、"
                "evidence（逐字引用样本中关键依据所在的完整句子）、reason（该判断对应的业务行为）。",
                method=draft["method"],
                cases=samples,
                retained=(
                    {
                        k: v
                        for k, v in methods.effective(active()[1], draft["scope"]).items()
                        if k != draft["name"] and k[0] == draft["name"][0]
                    }
                    if draft["method"] is None
                    else {}
                ),
            ),
        )
        require(isinstance(result, dict) and result.keys() == samples.keys(), "INCOMPLETE_REVIEW")
        require(not draft["worker"] or proof["run_id"] != draft["worker"]["run_id"], "RUN_MISMATCH")
        comparison = _compare(rubric["cases"], result)
        return self._save(
            "review",
            dict(
                candidate=candidate,
                rubric=rubric["id"],
                evidence=evidence,
                result=result,
                comparison=comparison,
                passed=all(row["matched"] for row in comparison.values()),
                reviewer=proof,
            ),
        )

    def approve(self, review, scope):
        challenge = self._get("review", review)
        draft = self._get("candidate", challenge["candidate"])
        require(scope == draft["scope"] and scope in (self.project, "*"), "BAD_SCOPE")
        require(challenge.get("rubric"), "HUMAN_LABEL_REQUIRED")
        rubric = self._get("rubric", challenge["rubric"])
        require(rubric.get("owner") == os.getuid(), "FORBIDDEN")
        require(rubric["candidate"] == challenge["candidate"], "STALE_BINDING")
        cases = rubric["cases"]
        require(challenge["evidence"] == self._sources(draft, cases), "SOURCE_CHANGED")
        require(_samples(cases, scope).keys() == challenge["result"].keys(), "INCOMPLETE_REVIEW")
        comparison = _compare(cases, challenge["result"])
        require(
            comparison == challenge["comparison"] and all(row["matched"] for row in comparison.values()),
            "REVIEW_FAILED",
        )
        head, records = active()
        name = draft["name"]
        target = records.setdefault(scope, {})
        require(
            target.get(name) == draft["base"]
            and methods.effective(records, scope).get(name) == draft["before"],
            "STALE_BINDING",
        )
        target[name] = dict(
            review=review, method=draft["method"], invalid_if=draft["invalid_if"], parent=head
        )
        return _commit(
            head,
            records,
            dict(
                action="approve",
                project=self.project,
                owner=os.getuid(),
                scope=scope,
                name=name,
                review=review,
                before=draft["base"],
            ),
        )

    def _release(self, commit):
        with _ledger(self.path) as (_, project):
            require(project == self.project, "WRONG_PROJECT")
        require(re.fullmatch("[0-9a-f]{40}|[0-9a-f]{64}", commit), "BAD_ID")
        change = json.loads(_git("show", commit + ":change.json"))
        require(
            change["action"] == "approve"
            and change["project"] == self.project
            and change["owner"] == os.getuid()
            and change["scope"] in (self.project, "*")
            and _TARGET.fullmatch(change["name"]),
            "FORBIDDEN",
        )
        return change

    def reverse(self, commit):
        """Create a fresh proposal against the latest target when edits intervened."""
        change = self._release(commit)
        review = self._get("review", change["review"])
        old = self._get("candidate", review["candidate"])
        return self.propose(
            old["feedback"],
            old["name"].split("/")[1],
            old["scope"],
            "回退目标的适用条件变化",
            old["before"],
            retire=old["before"] is None,
        )

    def rollback(self, commit):
        change = self._release(commit)
        head, records = active()
        name, scope = change["name"], change["scope"]
        target = records[scope]
        installed = json.loads(_git("show", commit + ":methods.json"))[scope][name]
        require(target.get(name) == installed, "LATER_EDIT_REQUIRES_NEW_REVIEW")
        if change["before"] is None:
            del target[name]
        else:
            target[name] = change["before"]
        return _commit(
            head,
            records,
            dict(
                action="rollback",
                project=self.project,
                owner=os.getuid(),
                scope=scope,
                name=name,
                reverted=commit,
            ),
        )


def main(argv=None):
    os.umask(0o077)
    parser = argparse.ArgumentParser(description="结案后登记脱敏反馈、独立验证与本人发布")
    parser.add_argument("--config", type=Path, default=Path(".gex/project.json"))
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("list", help="查看本项目运行包及本地记录")
    sub.add_parser("reads", help="查看一次任务的各关查阅回执").add_argument("task")
    record = sub.add_parser("record", help="登记脱敏反馈")
    record.add_argument("task")
    record.add_argument("signal", choices=_SIGNALS)
    record.add_argument("cause", choices=_CAUSES)
    record.add_argument("note")
    propose = sub.add_parser("propose", help="由工作端提炼，或提供已有方法稿")
    propose.add_argument("feedback")
    propose.add_argument("key")
    propose.add_argument("scope", help="项目标识或 '*'")
    propose.add_argument("invalid_if")
    action = propose.add_mutually_exclusive_group()
    action.add_argument("--method", type=Path)
    action.add_argument("--retire", action="store_true")
    challenge = sub.add_parser("challenge", help="用独立验收端检查四类或五类样本")
    challenge.add_argument("candidate")
    challenge.add_argument("cases", type=Path)
    approve = sub.add_parser("approve", help="本人确认这份复验单对应的版本与范围并启用")
    approve.add_argument("review")
    approve.add_argument("scope")
    rollback = sub.add_parser("rollback", help="停用指定发布并回退到此前版本")
    rollback.add_argument("commit")
    sub.add_parser("reverse", help="以当前版本为基线登记逆向候选").add_argument("commit")
    args = vars(parser.parse_args(argv))
    try:
        service = Evolution(args.pop("config"))
        command = args.pop("command")
        for key in ("method", "cases"):
            if args.get(key):
                args[key] = config.read(args[key])
        data = getattr(service, command)(**args)
        print(_json(data), end="")
    except (
        Blocked,
        OSError,
        sqlite3.Error,
        KeyError,
        ValueError,
        RuntimeBlocked,
        subprocess.CalledProcessError,
    ) as exc:
        print(f"Gex Echo · {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
