"""Exercise owner-bound separation with process crashes on a synthetic board."""
import re
import sys
from uuid import uuid4


import json
import subprocess
import time
from test_rust_compat import RUST


def native_intake(w, stack, existing=False):
    agent = w.config["channels"]["multica"]["agent"] if existing else str(uuid4())
    w.config["channels"]["multica"]["agent"] = agent
    if not existing:
        w.state["card"].update(assignee_type="agent", assignee_id=agent)
    else:
        assert w.state["children"][w.issue]["assignee_id"]==agent
    w.save()
    folder = w.home / ".multica"
    folder.mkdir(exist_ok=existing)
    (folder/"daemon_task_context.json").write_text(json.dumps(dict(
        managed_by="multica-daemon-task", agent_id=agent, issue_id=w.issue)))
    env = dict(w.env, MULTICA_TOKEN="fixture", MULTICA_WORKSPACE_ID=w.ws)
    proc = stack.enter_context(subprocess.Popen([RUST, "--output-format", "stream-json"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=w.home, env=env, text=True))
    stack.callback(lambda: proc.terminate() if proc.poll() is None else None)
    proc.stdin.write('{"type":"user"}\n')
    proc.stdin.flush()
    for _ in range(150):
        if (w.folder/"inbox"/(w.issue+".ready")).exists():
            return proc
        assert proc.poll() is None
        time.sleep(.05)
    raise AssertionError("ticket did not arrive")


def verify_board_split(w, stop, intake, items):
    content = w.state["comments"][-1]["content"]
    if intake != "separate":
        assert "确认分单" not in content
        return
    command = re.search(r"确认分单 [a-f0-9]{12}", content).group()
    assert all(item in content for item in items)
    for fields in (dict(author_id=str(uuid4())), dict(revision=2), dict(parent_id=None)):
        w.comment(command, **fields)
    w.comment(command+"x")
    assert w.cli() == stop
    client = w.home / ".local/bin/multica"
    client.rename(client.with_name("single"))
    client.write_text("#!"+sys.executable+"\n"+CLIENT)
    client.chmod(0o700)
    w.state.update(events=[], children={}, fail=True)
    w.comment(command)
    body = w.state["card"]["description"]
    w.state["card"]["description"] += " changed"
    w.save()
    w.cli(error="SOURCE_CHANGED")
    assert not w.state["events"]
    w.state["card"]["description"] = body
    w.save()
    w.cli(error="MULTICA_CLI_ISSUE_UPDATE")
    assert len(w.state["children"]) == 2 and w.state["card"]["status"]=="in_review"
    assert [c["status"] for c in w.state["children"].values()] == ["todo","backlog"]
    # Remove the original confirmation while one card is already active.
    proof = w.state["comments"][-1]
    proof["revision"] = 2
    w.comment("通过")
    w.cli(error="MULTICA_SPLIT_PENDING")
    w.state["comments"][-2]["revision"] = 1
    w.state["comments"].pop()
    second = list(w.state["children"].values())[1]
    second["description"] = "changed"
    w.save()
    w.cli(error="MULTICA_SPLIT_CHANGED")
    list(w.state["children"].values())[1]["description"] = items[1]
    w.save()
    assert w.cli()["state"] == "CANCELLED"
    assert w.state["card"]["status"] == "cancelled"
    assert all(c["status"]=="todo" for c in w.state["children"].values())
    if "assignee_id" in w.state["card"]:
        assert all(c["assignee_id"]==w.state["card"]["assignee_id"] for c in w.state["children"].values())
        print("PASS native assignment after group readback", flush=True)
    check_events(w.state["events"], items)
    assert w.state["rejected_read"] == 1
    print("PASS verified split after lost create and activation, stale material rejected", flush=True)


CLIENT = r"""
import os,json,sys
from pathlib import Path
from uuid import uuid4
p=Path.home()/"remote.json"
s=json.loads(p.read_text())
args=sys.argv[7:]
cards=s["children"]
def val(name): return args[args.index("--"+name)+1]
def finish(row, fail=False):
    p.write_text(json.dumps(s))
    if fail: sys.exit(1)
    print(json.dumps(row))
    sys.exit(0)
if args[:2]==["issue","create"]:
    assert val("status")=="backlog" and val("project")==s["board"]["id"]
    assert "--assignee-id" not in args
    key=str(uuid4())
    row=cards[key]=dict(id=key,number=len(cards)+3,title=val("title"),description=sys.stdin.read(),
        creator_type="member",creator_id=s["login"],project_id=val("project"),
        workspace_id=s["board"]["workspace_id"],status="backlog")
    s["events"].append(["create",key,row["description"]])
    finish(row,len(cards)==2)
if args[:2]==["issue","list"]:
    assert "--include-closed" in args
    finish(dict(issues=list(cards.values()),has_more=False))
if args[:2] in (["issue","get"],["issue","update"]) and args[2] in cards:
    key=args[2]
    row=cards[key]
    if args[1]=="get":
        if row["description"]=="changed":
            s["rejected_read"]=s.get("rejected_read",0)+1
        else:
            s["events"].append(["get",key,row["description"]])
        finish(row)
    assert val("status")=="todo" and row["status"]=="backlog"
    if "assignee_id" in s["card"]:
        assert val("assignee-id")==s["card"]["assignee_id"]
        row.update(assignee_type="agent",assignee_id=val("assignee-id"))
    row.update(title=val("title"),status="todo")
    s["events"].append(["activate",key,row["description"]])
    fail=s.pop("fail",False)
    finish(row,fail)
single=str(Path(__file__).with_name("single"))
os.execv(single,[single,*sys.argv[1:]])
"""


def check_events(events, items):
    expected = list(items)
    if len(expected) != len(set(expected)):
        raise AssertionError('items must be distinct original quotes')
    expected_set = set(expected)
    quote_to_id = {}
    id_to_quote = {}
    created = set()
    activated = set()
    read_before_activate = set()
    activate_seen = False

    for event in events:
        if not isinstance(event, (list, tuple)) or len(event) != 3:
            raise AssertionError('event must be [operation, id, quote]')
        op, card_id, quote = event
        if op not in ('create', 'get', 'activate'):
            raise AssertionError('unknown operation: %r' % (op,))
        if quote not in expected_set:
            raise AssertionError('event quote is not an expected item: %r' % (quote,))

        if quote in quote_to_id:
            if quote_to_id[quote] != card_id:
                raise AssertionError('quote mapped to multiple ids: %r' % (quote,))
        else:
            if card_id in id_to_quote:
                raise AssertionError('id mapped to multiple quotes: %r' % (card_id,))
            quote_to_id[quote] = card_id
            id_to_quote[card_id] = quote

        if op == 'create':
            if quote in created:
                raise AssertionError('duplicate create for quote: %r' % (quote,))
            created.add(quote)
        elif op == 'get':
            if not activate_seen and quote in created:
                read_before_activate.add(quote)
        else:
            if quote in activated:
                raise AssertionError('duplicate activate for quote: %r' % (quote,))
            activated.add(quote)
            activate_seen = True

    for quote in expected:
        if quote not in quote_to_id:
            raise AssertionError('missing events for item: %r' % (quote,))
        if quote not in created:
            raise AssertionError('missing create for item: %r' % (quote,))
        if quote not in activated:
            raise AssertionError('missing activate for item: %r' % (quote,))
        if quote not in read_before_activate:
            raise AssertionError('item not read back before any activate: %r' % (quote,))

    if len(set(quote_to_id.values())) != len(expected):
        raise AssertionError('ids and quotes are not one-to-one')

    return None
