import re
from pathlib import Path
from ...flow import require,Blocked
INVALID="PREVIEW_UNAVAILABLE"
HERE=Path(__file__).resolve().parent

def validate_candidate(candidate):
    files = candidate.get("files") if isinstance(candidate, dict) else None
    require(
        type(files) is dict
        and set(files) == {"prototype.html", "map.md", "controls.md"},
        "AMBIGUOUS_ENTRY",
    )
    page = files["prototype.html"]
    require(
        type(page) is str
        and 0 < len(page.encode()) <= 128 * 1024
        and re.search(r"<html\b", page, re.IGNORECASE)
        and re.search(r"<script\b", page, re.IGNORECASE),
        "HTML_ENTRY_REQUIRED",
    )
    # Exempt only metadata declarations. Other attributes, additional meta
    # directives and resource URLs on the same line still undergo the checks.
    searchable = re.sub(
        r"""(?<=\s)(?:xmlns\s*=\s*(["'])http://www\.w3\.org/2000/svg\1|http-equiv\s*=\s*(["'])content-security-policy\2(?=\s|/?>))""",
        lambda m: " " * len(m[0]),
        page,
        flags=re.IGNORECASE,
    )
    # Do not echo user content or URLs into diagnostics. The preview driver
    # also applies its own policy and network restrictions.
    rules = [
        (
            r"<(?:iframe|object|embed|base|link|frame|portal)\b|<meta\b[^>]*http-equiv",
            "嵌套页面、外链或重定向",
        ),
        (r"<script\b[^>]*\bsrc\s*=", "外部脚本，需内联"),
        (
            r"""<[a-z]\w*\b[^>]*?\s(?:src|href|action|srcset)\s*=(?!\s*["']?(?:data:image/|blob:|#))""",
            "资源地址，静态图使用内嵌数据，上传预览在脚本中给图片元素赋本地文件地址",
        ),
        (r"(?:https?|wss?|file|ftp)://|@import\b", "远程、文件地址或样式导入"),
        (
            r"\b(?:location|window\.open|fetch|XMLHttpRequest|WebSocket|EventSource|sendBeacon|RTCPeerConnection|Worker|serviceWorker|localStorage|sessionStorage|indexedDB|eval)\b",
            "导航、联网、持久化或动态执行",
        ),
    ]
    for pattern, reason in rules:
        found = re.search(pattern, searchable, re.IGNORECASE)
        if found:
            offset = found.start()
            line = page.count("\n", 0, offset) + 1
            column = offset - page.rfind("\n", 0, offset)
            raise Blocked(
                f"OFFLINE_HTML_ONLY prototype.html 第{line}行第{column}列，{reason}"
            )
