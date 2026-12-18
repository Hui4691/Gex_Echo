"""Gex Echo task bridge. The daemon owns the task token. The service owns the models."""

import fcntl
import json
import os
import socket
import subprocess
import sys
import time
from pathlib import Path
from uuid import UUID, uuid4

from .config import channels, destination, issue_projects, routed_config
from .flow import require

HOME = Path.home() / ".local/share/gex-echo-community/board"
INBOX = HOME / "inbox"


def identity(value):
    require(isinstance(value, str) and str(UUID(value)) == value, "INVALID_ID")
    return value


def encode(message):
    return (json.dumps(message, ensure_ascii=False) + "\n").encode()


def read(stream):
    return json.loads(stream.readline(1024 * 1024))


def address(issue):
    return str(INBOX / (identity(issue) + ".sock"))


def send(issue, action, **data):
    """Only the agent's own process may write a native notification."""
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(85 if action == "post" else 4)
        try:
            client.connect(address(issue))
        except (FileNotFoundError, ConnectionRefusedError):
            return None
        client.sendall(encode(dict(action=action, **data)))
        with client.makefile("rb") as stream:
            answer = read(stream)
        require(answer.get("ok"), "NATIVE_" + action.upper())
        return answer


def tickets(agent):
    if not INBOX.is_dir():
        return []
    files = sorted(INBOX.glob("*.ready"), key=lambda item: item.stat().st_mtime_ns)
    return [identity(f.stem) for f in files if f.read_text() == agent]


def finish(issue, text):
    (INBOX / (identity(issue) + ".ready")).unlink(missing_ok=True)
    send(issue, "finish", text=text)


def event(**data):
    print(json.dumps(data, ensure_ascii=False), flush=True)


def notice(text):
    event(
        type="assistant",
        message=dict(
            role="assistant", id=str(uuid4()), content=[dict(type="text", text=text)]
        ),
    )


def incoming():
    for line in sys.stdin:
        obj = json.loads(line)
        if obj.get("type") == "control_request":
            event(
                type="control_response",
                response=dict(
                    subtype="success",
                    request_id=obj["request_id"],
                    response=dict(commands=[], models=[], agents=[]),
                ),
            )
        if obj.get("type") == "user":
            return
    raise ValueError("NO_INPUT")


def cli(*args, stdin=""):
    # Inherit the task-scoped CLI environment, never request the owner's credentials.
    r = subprocess.run(
        ["multica", *args, "--output", "json"],
        input=stdin,
        text=True,
        capture_output=True,
        timeout=75,
        check=True,
    )
    return json.loads(r.stdout)


def post(issue, request, config):
    args = [
        "issue",
        "comment",
        "add",
        issue,
        "--content-stdin",
        "--idempotency-key",
        request["key"],
    ]
    if request.get("parent"):
        args.extend(["--parent", identity(request["parent"])])
    project = issue_projects(config).get(issue)
    _, root = destination(routed_config(config, project) if project else config, HOME)
    root = root.resolve(strict=True)
    for raw in request["paths"]:
        path = Path(raw)
        require(
            path.resolve(strict=True) == path
            and path.is_relative_to(root)
            and path.relative_to(root).parts[0].endswith(" [mc_" + issue + "]")
            and path.is_file()
            and path.stat().st_nlink == 1,
            "BAD_DELIVERY_PATH",
        )
        args.extend(["--attachment", str(path)])
    if request["paths"]:
        args.append("--allow-external-file")
    result = cli(*args, stdin=request["content"])
    return identity(result["id"])


def serve(issue, agent, config):
    INBOX.mkdir(mode=0o700, exist_ok=True)
    with (
        (INBOX / (issue + ".lock")).open("a") as lock,
        socket.socket(socket.AF_UNIX) as server,
    ):
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return "本卡已有运行中的四关任务，新增评论将按当前版本核对。"
        path = Path(address(issue))
        path.unlink(missing_ok=True)
        server.bind(str(path))
        server.listen(2)
        server.settimeout(25)
        ticket = INBOX / (issue + ".ready")
        if not ticket.exists():
            tmp = ticket.with_suffix(".tmp")
            tmp.write_text(agent)
            tmp.replace(ticket)
        started = time.monotonic()
        status = "已提交给 Linux 四关服务，等待接单。"
        notice(status)
        try:
            while time.monotonic() - started < 2400:
                try:
                    conn, _ = server.accept()
                except TimeoutError:
                    notice(status)
                    continue
                with conn:
                    conn.settimeout(8)
                    with conn.makefile("rb") as stream:
                        req = read(stream)
                    action = req["action"]
                    response = {"ok": True}
                    if action == "post":
                        try:
                            response["id"] = post(issue, req, config)
                        except (
                            OSError,
                            ValueError,
                            subprocess.SubprocessError,
                            KeyError,
                        ):
                            response = {"ok": False}
                    elif action == "progress" and status != req["text"]:
                        status = req["text"]
                        notice(status)
                    conn.sendall(encode(response))
                    if action == "finish":
                        return req["text"]
            raise TimeoutError("RUN_LIMIT")
        finally:
            path.unlink(missing_ok=True)


def execute():
    config = json.loads((HOME / "board.json").read_text())
    spec = channels(config)["multica"]
    marker = json.loads(Path(".multica/daemon_task_context.json").read_text())
    agent = identity(spec["agent"])
    require(
        marker.get("managed_by") == "multica-daemon-task"
        and marker.get("agent_id") == agent
        and os.environ.get("MULTICA_WORKSPACE_ID") == spec["workspace"]
        and os.environ.get("MULTICA_TOKEN"),
        "WRONG_RUN",
    )
    if not marker.get("issue_id"):
        return "请在 Gex Echo 新建待办，将负责人设为「Gex Echo」。每张卡处理一条需求。"
    issue = identity(marker["issue_id"])
    info = cli("issue", "get", issue)
    require(
        info["id"] == issue and info["workspace_id"] == spec["workspace"], "WRONG_ISSUE"
    )
    if info.get("assignee_type") != "agent" or info.get("assignee_id") != agent:
        return "请将任务负责人设为「Gex Echo」以启动四关。"
    if (
        info.get("creator_type") != "member"
        or info.get("creator_id") != spec["owner"]
        or info.get("project_id") not in (None, spec["project"])
    ):
        return "本智能体只处理本人创建的需求。请使用绑定的私有项目或不选项目。"
    if info["status"] in ("done", "cancelled", "backlog") or info.get("blocked_count"):
        return "请把可启动的需求设为待办，并先解除任务依赖。"
    return serve(issue, agent, config)


def main():
    os.umask(0o077)
    t = time.monotonic()
    try:
        incoming()
        text = execute()
        failed = False
    except Exception as exc:
        reason = str(exc) if type(exc).__name__ == "Blocked" else type(exc).__name__
        text = f"四关服务连接异常（{reason}）。请检查 Linux 服务并在原任务重试。"
        failed = True
    notice(text)
    event(
        type="result",
        subtype="error_during_execution" if failed else "success",
        is_error=failed,
        result=text,
        num_turns=1,
        duration_ms=int(1000 * (time.monotonic() - t)),
    )
    if failed:
        raise SystemExit(1)
