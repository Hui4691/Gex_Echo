"""Follow a lead to a separate query, optionally through to the backend."""

import re


def prepare(root, files, mode):
    (root / "booking.ts").write_text("// 分类入口\nfunction booking() {}")
    (root / "labels.ts").write_text("// 标签检索\nfunction byLabel() {}")
    files.append("labels.ts")
    if mode == "trace":
        (root / "labels.ts").write_text('get("/api/tags/tree") // 标签检索')
        for name, body in [
            ("api.ts", 'const prefix = "/api/tags"'),
            ("alternate.ts", 'post("/api/tags/tree")'),
            ("Tags.java", '@RequestMapping("/api/tags")\n@GetMapping("/tree")'),
        ]:
            (root / name).write_text(body)
            files.append(name)


def leads():
    valid = dict(term="分类", target="标签", source="C1", destination="C2")
    return [
        dict(valid, target="不存在"),
        dict(valid, destination="C3"),
        valid,
        valid,
    ]


def follow(index, output):
    if index == 1:
        return dict(queries=["分类"], purpose="核对分类入口")
    if index == 2:
        assert [hit["id"] for hit in output["hits"]] == ["C1"]
        hint, = output["suggestions"]
        assert hint["relation"] == "candidate" and hint["term"] == "分类"
        assert hint["target"] == "标签"
        assert hint["from"]["id"] == "C1" and hint["to"]["id"] == "C2"
        assert hint["to"]["line"] == 1
        return dict(queries=[hint["target"]], purpose="独立核对提示的入口")
    if index == 3:
        assert [hit["id"] for hit in output["hits"]] == ["C2"]
        assert "suggestions" not in output


class Trace:
    def __init__(self, mode):
        self.mode = mode
        self.searches = {"terms": 2, "trace": 5}.get(mode, 0)

    def position(self, index):
        if not self.searches or index == 1:
            return index
        return max(2, index - self.searches + 1)

    def next_tool(self, index, output):
        if not self.searches or index > self.searches + 1:
            return None
        search = "mcp__gex__search_code"
        if index <= 3:
            query = follow(index, output)
            if query:
                return search, query
        if self.mode != "trace":
            return None
        if index == 3:
            path = re.search(r'get\("([^"]+)"', output["hits"][0]["text"])[1]
            self.query = [path.rsplit("/", 1)[0]]
            return search, dict(queries=self.query, purpose="追查接口前缀")
        if index == 4:
            assert [h["id"] for h in output["hits"]] == ["C3", "C4"]
            assert output["outcome"] == "MORE"
            return search, dict(queries=self.query, purpose="继续找服务端声明", cursor=output["cursor"])
        if index == 5:
            assert output["outcome"] == "END"
            server, = output["hits"]
            assert server["id"] == "C5"
            return "mcp__gex__read_source", dict(
                items=[dict(id=k, start=1, end=n) for k, n in (("C2", 1), ("C4", 1), (server["id"], 2))],
                purpose="区分同路径不同方法，另查网关和权限",
            )
        if index == 6:
            client, other, server = output["hits"]
            assert 'get("/api/tags/tree")' in client["text"]
            assert 'post("/api/tags/tree")' in other["text"]
            assert server["text"].splitlines() == ['@RequestMapping("/api/tags")', '@GetMapping("/tree")']
            assert all("excerpt" not in row for row in output["hits"])
        return None


def verify(stages, requests, trace):
    cut = trace.searches + 2
    assert len(requests) == cut + 3
    assert [s["state"] for s in stages] == ["PLAN", "REVIEW", "HUMAN"]
    assert all(x not in str(requests[0]) for x in ("term_leads", "标签检索", "suggestions"))
    assert "W_CANARY" not in str(requests[:cut])
    assert "W_CANARY" in str(requests[cut:])
    proof = stages[1]["trial"]
    reads = proof["disclosures"]
    assert len(reads) == trace.searches
    first, second = reads[:2]
    assert [r["id"] for r in first["sources"]] == ["C1"]
    assert [r["id"] for r in second["sources"]] == ["C2"]
    assert proof["evidence_refs"] == [reads[-1]["ref"]]
    assert all(b["previous"] == a["ref"] for a, b in zip(reads, reads[1:]))
    if trace.mode == "trace":
        assert [r["tool"] for r in reads] == ["search_code"] * 4 + ["read_source"]
        assert [s["id"] for s in reads[-1]["sources"]] == ["C2", "C4", "C5"]
        print("PASS paged interface trace")
    else:
        print("PASS independent term searches")
