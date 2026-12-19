import json
from typing import NamedTuple


class ToolCall(NamedTuple):
    name: str
    arguments: dict
    namespace: str | None = None


def emit_response(handler, model: str, sequence: int, answer: dict | ToolCall | str):
    rid = f"resp_{sequence}"
    msg_id = f"msg_{sequence}"
    text = answer if isinstance(answer, str) else json.dumps(answer, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    seq = 1

    def send(event_type, obj):
        nonlocal seq
        obj["type"] = event_type
        obj["sequence_number"] = seq
        seq += 1
        data = json.dumps(obj, sort_keys=True, separators=(",", ":"))
        handler.wfile.write(f"event: {event_type}\ndata: {data}\n\n".encode())

    handler.send_response(200)
    handler.send_header("Content-Type", "text/event-stream")
    handler.send_header("Cache-Control", "no-cache")
    handler.send_header("Connection", "close")
    handler.end_headers()

    created = {
        "id": rid,
        "object": "response",
        "created_at": 0,
        "status": "in_progress",
        "model": model,
        "output": [],
    }
    send("response.created", {"response": created})

    if isinstance(answer, ToolCall):
        item_done = dict(type="function_call", id=f"fc_{sequence}", call_id=f"call_{sequence}",
                         name=answer.name, arguments="", status="in_progress")
        if answer.namespace:
            item_done["namespace"] = answer.namespace
        send("response.output_item.added", dict(output_index=0, item=item_done))
        args = json.dumps(answer.arguments, ensure_ascii=False)
        send("response.function_call_arguments.delta", dict(item_id=item_done["id"], output_index=0, delta=args))
        item_done.update(status="completed", arguments=args)
        send("response.function_call_arguments.done", dict(item_id=item_done["id"], output_index=0, arguments=args))
    else:
        item_added = {
            "id": msg_id,
            "type": "message",
            "role": "assistant",
            "status": "in_progress",
            "content": [],
        }
        send("response.output_item.added", {"output_index": 0, "item": item_added})

        part_added = {"type": "output_text", "text": "", "annotations": []}
        send(
            "response.content_part.added",
            {"item_id": msg_id, "output_index": 0, "content_index": 0, "part": part_added},
        )

        send(
            "response.output_text.delta",
            {"item_id": msg_id, "output_index": 0, "content_index": 0, "delta": text},
        )
        send(
            "response.output_text.done",
            {"item_id": msg_id, "output_index": 0, "content_index": 0, "text": text},
        )

        part_done = {"type": "output_text", "text": text, "annotations": []}
        send(
            "response.content_part.done",
            {"item_id": msg_id, "output_index": 0, "content_index": 0, "part": part_done},
        )

        item_done = {
            "id": msg_id,
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [part_done],
        }
    send("response.output_item.done", {"output_index": 0, "item": item_done})

    usage = {
        "input_tokens": 20,
        "input_tokens_details": {"cached_tokens": 0},
        "output_tokens": 5,
        "output_tokens_details": {"reasoning_tokens": 0},
        "total_tokens": 25,
    }
    completed = {
        "id": rid,
        "object": "response",
        "created_at": 0,
        "status": "completed",
        "model": model,
        "output": [item_done],
        "usage": usage,
    }
    send("response.completed", {"response": completed})

    handler.wfile.flush()
    handler.close_connection = True


def check_doctor(run, config, save):
    import copy

    valid = copy.deepcopy(config)
    sockets = (valid["worker"]["socket"], valid["reviewer"]["socket"])
    sentinel = "FAKE_SENTINEL"

    def clean(out, err):
        for text in (out, err):
            assert sentinel not in text
            assert all(s not in text for s in sockets)

    def execute(cfg, expected=None):
        save(copy.deepcopy(cfg))
        rc, out, err = run()
        clean(out, err)
        if expected is None:
            assert rc == 0
            data = json.loads(out)
            assert data.get("codex") is True and data.get("pi") is True
            assert data.get("image_verified") is False and "claude" not in data
        else:
            assert rc != 0 and expected in err, (rc, out, err)
        return rc, out, err

    try:
        execute(valid)
        extended = copy.deepcopy(valid)
        extended["reviewer"]["timeout_secs"] = 900
        execute(extended)
        cases = [
            (("reviewer", "model"), "gpt-5.5", "PI_MODEL_MISMATCH"),
            (("reviewer", "socket"), valid["worker"]["socket"], "ROUTE_PATH"),
            (("reviewer", "binary"), "/missing-file-509", "PI_BINARY"),
            (("reviewer", "images"), False, "PI_IMAGE_UNAVAILABLE"),
            (("reviewer", "timeout_secs"), 901, "PI_TIMEOUT"),
            (("token",), sentinel, "ROUTE_CONFIG"),
        ]
        for path, value, code in cases:
            cfg = copy.deepcopy(valid)
            target = cfg
            for key in path[:-1]:
                target = target[key]
            target[path[-1]] = value
            execute(cfg, code)
    finally:
        save(copy.deepcopy(valid))
