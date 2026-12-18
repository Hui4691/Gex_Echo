"""Run a single service projection in a fresh, non-interactive personal CLI session."""

import base64
import os
import re
import secrets
import shutil
import signal
import subprocess
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

from .images import manifest
from .protocol import RuntimeBlocked, answer, check, encode, sha

_COMMAND = {"codex": "codex", "claude-code": "claude"}
_SYSTEM = "Return only the requested JSON object. Do not invoke any tools."
_DISABLED = (
    "apps",
    "plugins",
    "hooks",
    "memories",
    "multi_agent",
    "multi_agent_v2",
    "shell_tool",
    "unified_exec",
    "shell_snapshot",
    "image_generation",
    "code_mode",
    "code_mode_host",
    "remote_plugin",
)
_SESSION = (
    "CODEX_APP_",
    "CODEX_THREAD_",
    "CODEX_SESSION_",
    "CODEX_SAGE_",
    "CODEX_TOOL_",
    "CODEX_MCP_",
    "CODEX_INTERNAL_",
    "CLAUDE_CODE_SESSION",
    "CLAUDE_CODE_REMOTE",
    "MCP_",
    "MAGPIE_",
    "HERDR_",
    "ALMA_",
)


@dataclass(frozen=True)
class Result:
    text: str
    evidence: dict

    @property
    def trace(self):
        return sha(encode(self.evidence))


def binary(route):
    return shutil.which(route.binary or _COMMAND[route.harness])


def _invoke(args, payload, cwd, env, deadline):
    remaining = deadline - time.monotonic()
    check(remaining > 0)
    with subprocess.Popen(
        args,
        cwd=cwd,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    ) as process:
        try:
            out, _ = process.communicate(payload, timeout=remaining)
        except BaseException:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            raise
        check(process.returncode == 0)
        return out


def _isolated_env(work, harness):
    """Create a per-call client profile. Never inherit another client's token or user settings."""
    root = work.parent
    home = root / "home"
    env = {
        "HOME": str(home),
        "PATH": os.defpath,
        "LANG": "C.UTF-8",
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_CACHE_HOME": str(root / "cache"),
        "XDG_DATA_HOME": str(root / "data"),
        "XDG_STATE_HOME": str(root / "state"),
        "TMPDIR": str(root / "tmp"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CEILING_DIRECTORIES": str(root),
    }
    if harness == "codex":
        variable, folder, filename = "CODEX_HOME", ".codex", "auth.json"
        tokens = ("CODEX_API_KEY", "OPENAI_API_KEY")
        endpoint = "OPENAI_BASE_URL"
    else:
        variable, folder, filename = "CLAUDE_CONFIG_DIR", ".claude", ".credentials.json"
        tokens = ("CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN")
        endpoint = "ANTHROPIC_BASE_URL"
    profile = home / folder
    env[variable] = str(profile)
    for name in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "TMPDIR", variable):
        Path(env[name]).mkdir(mode=0o700)
    token = next((name for name in tokens if os.environ.get(name)), None)
    if token:
        env[token] = os.environ[token]
        if os.environ.get(endpoint):
            env[endpoint] = os.environ[endpoint]
    else:
        credentials = Path(os.environ.get(variable, Path.home() / folder)) / filename
        if credentials.is_file():
            temporary = profile / filename
            shutil.copyfile(credentials, temporary)
            temporary.chmod(0o600)
    return env


def _codex(exe, work, env, deadline, prompt, images, *, isolated=False):
    if not isolated:
        # Ordinary calls use the user's configured provider, default model and login.
        source = Path(env.get("CODEX_HOME", Path.home() / ".codex")).absolute()
        home = work.parent
        config = home / ".codex"
        config.mkdir()
        for name in ("config.toml", "auth.json"):
            if (source / name).is_file():
                (config / name).symlink_to(source / name)
        env.update(HOME=str(home), CODEX_HOME=str(config), XDG_CONFIG_HOME=str(home))
    options = []
    for flag in (
        "project_doc_max_bytes=0",
        f'developer_instructions="{_SYSTEM}"',
        'web_search="disabled"',
        "notify=[]",
        *(f"features.{feature}=false" for feature in _DISABLED),
    ):
        options.extend(("-c", flag))

    # Codex merges empty TOML tables with configured entries. Disable named servers
    # individually, then check that no enabled entry remains. Never log the table.
    def active():
        table = _invoke([exe, "mcp", "list", *options], b"", work, env, deadline)
        names = []
        for line in table.decode().splitlines():
            parts = line.split()
            if "enabled" in parts:
                check(re.fullmatch(r"[\w-]+", parts[0]))
                names.append(parts[0])
        return names

    servers = active()
    for name in servers:
        options.extend(("-c", f"mcp_servers.{name}.enabled=false"))
    if servers:
        check(not active())
    args = [
        exe,
        "exec",
        "--ephemeral",
        "--skip-git-repo-check",
        "--json",
        "--color",
        "never",
        "-s",
        "read-only",
        *options,
    ]
    for index, image in enumerate(images, 1):
        path = work / f"{index}.png"
        path.write_bytes(image)
        args.extend(("-i", str(path)))
    return _invoke([*args, "-"], prompt.encode(), work, env, deadline)


def _claude(exe, work, env, deadline, prompt, images):
    # Safe mode keeps the ordinary login and model selection, without CLAUDE.md,
    # plugins, hooks or auto-memory. Only the supplied inline images cross stdin.
    args = [
        exe,
        "-p",
        "--safe-mode",
        "--setting-sources",
        "user",
        # Claude expands @file before tools run. An empty tool list alone still reads it.
        "--settings",
        '{"permissions":{"deny":["Read","Bash","WebFetch","WebSearch","Grep","Glob"]}}',
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config",
        '{"mcpServers":{}}',
        "--no-session-persistence",
        "--no-chrome",
        "--tools",
        "",
        "--max-turns",
        "1",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--system-prompt",
        _SYSTEM,
    ]
    content = [
        {
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": "image/png",
                "data": base64.b64encode(img).decode("ascii"),
            },
        }
        for img in images
    ]
    content.append({"type": "text", "text": prompt})
    message = {"type": "user", "message": {"role": "user", "content": content}}
    return _invoke(args, encode(message) + b"\n", work, env, deadline)


class Runtime:
    supports_images = True

    def __init__(self, routes, *, isolated=False):
        self.routes = routes
        self.isolated = isolated

    def run(self, phase, prompt, binding, timeout=300, images=()):
        try:
            check(
                phase in ("W", "R1", "R2")
                and isinstance(prompt, str)
                and prompt.strip()
                and isinstance(binding, str)
                and binding
                and type(timeout) in (int, float)
                and timeout > 0
            )
            deadline = time.monotonic() + timeout
            hashes = manifest(images, with_review=phase == "R2")
            route = self.routes.route(phase)
            check(route.harness in _COMMAND)
            executable = binary(route)
            check(executable)
            launch = _codex if route.harness == "codex" else _claude
            extra = {}
            with tempfile.TemporaryDirectory(prefix="pm-cli-", dir="/tmp") as temp:
                work = Path(temp) / "work"
                work.mkdir()
                if self.isolated:
                    env = _isolated_env(work, route.harness)
                    # The launcher can attest to the environment it supplied. Neither
                    # CLI's answer stream certifies a complete loaded-material manifest.
                    extra["isolation"] = dict(
                        home=sha(env["HOME"]), isolated=True, loaded=None,
                        evidence=sha(encode([route.harness, sorted(env), sha(str(work)), sha(prompt)])),
                    )
                else:
                    env = {
                        k: v
                        for k, v in os.environ.items()
                        if k not in ("PWD", "OLDPWD", "CLAUDECODE") and not k.startswith(_SESSION)
                    }
                options = {"isolated": True} if self.isolated and route.harness == "codex" else {}
                raw = launch(os.path.abspath(executable), work, env, deadline, prompt, images, **options)
            text = answer(raw, route.harness)
            return Result(
                text,
                {
                    "run_id": secrets.token_hex(16),
                    "phase": phase,
                    "binding": binding,
                    "harness": route.harness,
                    "prompt_sha256": sha(prompt),
                    "text_sha256": sha(text),
                    "image_sha256": hashes,
                    **extra,
                },
            )
        except (
            OSError,
            subprocess.SubprocessError,
            LookupError,
            ValueError,
            TypeError,
            AttributeError,
            OverflowError,
            RecursionError,
        ):
            raise RuntimeBlocked("BLOCKED_RUNTIME") from None
