"""Strict JSON and fenced diagram helpers."""
import hashlib,json,re

def check(value):
    if not value:
        raise ValueError("SOURCE_UNAVAILABLE")


def decode(data):
    def unique(pairs):
        result = dict(pairs)
        check(len(result) == len(pairs))
        return result

    def invalid(_):
        raise ValueError("SOURCE_UNAVAILABLE")

    return json.loads(data, object_pairs_hook=unique, parse_constant=invalid)


def mermaid_sources(markdown):
    """Return the exact diagram bodies from fenced Markdown, in reading order."""
    return re.findall(r"(?ms)^```mermaid[ \t]*\r?\n(.*?)\r?\n```[ \t]*\r?$", markdown)


def sha(content):
    return hashlib.sha256(content).hexdigest()


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()
