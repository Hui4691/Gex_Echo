"""Synthetic protocol events for an isolated simulator."""

from copy import deepcopy


def _identifier(value, name):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{name} must be a nonblank string")
    return value


def events(request, model, effort, answer, *, response_id):
    """Return a fresh, ordered list of JSON-safe event dictionaries."""
    if not isinstance(request, dict):
        raise TypeError("request must be a dict")

    request_id = _identifier(request.get("id"), "request id")
    response_id = _identifier(response_id, "response_id")

    images = request.get("images", [])
    if not isinstance(images, list):
        raise TypeError("request images must be a list")

    user = {
        "role": "user",
        "content": [
            {"type": "text", "text": request["message"]},
            *deepcopy(images),
        ],
    }
    assistant = {
        "role": "assistant",
        "provider": "gex",
        "model": model,
        "api": "openai-responses",
        "thinkingLevel": effort,
        "stopReason": "stop",
        "responseId": response_id,
        "content": [{"type": "text", "text": answer}],
        "usage": {"input": 7, "output": 6, "cacheRead": 2, "cacheWrite": 0},
    }

    return [
        {
            "type": "response",
            "id": request_id,
            "command": "prompt",
            "data": {"disposition": "started"},
            "success": True,
        },
        {"type": "agent_start"},
        {"type": "turn_start"},
        {"type": "message_end", "message": deepcopy(user)},
        {"type": "message_end", "message": deepcopy(assistant)},
        {
            "type": "turn_end",
            "message": deepcopy(assistant),
            "toolResults": [],
        },
        {
            "type": "agent_end",
            "messages": [deepcopy(user), deepcopy(assistant)],
            "willRetry": False,
        },
        {"type": "agent_settled", "aborted": False},
    ]
