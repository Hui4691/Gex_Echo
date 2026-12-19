"""End-to-end synthetic booking with real browser and local CLI transports.
The receiving process gets no source project, route configuration or HOME.
"""
import hashlib
import json
import subprocess
import sys
import tempfile
import zipfile
from contextlib import ExitStack
from pathlib import Path

from paired_cli import inspect_request, pair


class Recovery:
    def configure(self, servers):
        w = servers["worker"].answers
        r = servers["reviewer"].answers
        servers["reviewer"].inspect = self.inspect
        design = w[1]["candidate"]["files"]
        design["sequence.md"] = (
            "访客提交时，服务端在确认前检查占用并原子登记。\n"
            "```mermaid\nsequenceDiagram\n  Client->>Server: book\n"
            "  alt available\n    Server-->>Client: success\n"
            "  else occupied\n    Server-->>Client: conflict\n  end\n```"
        )
        design["scenarios.md"] += (
            "\n| S2 | B1 | 访客 | 时段空闲 | 提交 | 预约成功 | 仅首单有效 | 返回列表 |"
            "\n| S3 | B1 | 访客 | 上午已有预约 | 冲突后改选下午并提交 | 下午预约成功 | 上午首单保留 | 返回列表 |"
        )
        w[1]["invariants"] = {"I1": {
            "rule": "B1", "case": "S1", "object": "预约", "scope": "上午",
            "condition": "已有预约", "at": "提交后", "state": "有效", "expected": 1, "result": 1,
        }}
        files = w[2]["candidate"]["files"]
        files["map.md"] = files["map.md"].split("\nS1:")[0].replace(
            "| S1 |", "| S1、S2、S3 |"
        ) + "\nS1: am send\nS2: pm send back\nS3: am send pm send back"
        files["controls.md"] = (
            "## P1\n顶部为上午和下午时段，下方展示选择及提交结果。"
            "访客提交时，服务端在确认前检查占用并原子登记。"
            "冲突时保留首单，允许改选空闲时段，成功后返回列表。\n[B1] 同一时段只接受首个预约"
        )
        files["prototype.html"] = """<html><body id="room">
<button data-pm="am" onclick="choose('上午')">上午</button>
<button data-pm="pm" onclick="choose('下午')">下午</button>
<button data-pm="send" onclick="book()">确认预约</button>
<button data-pm="back" onclick="listSlots()">返回列表</button>
<p id="message">请选择时段</p>上午有效预约 <span data-pm-result="I1">1</span>
<script>
const orders=['上午'], out=document.querySelector('#message')
let slot
function choose(value){slot=value;out.textContent='已选择'+value}
function book(){
 if(!slot) return
 if(orders.includes(slot)) out.textContent=slot+'已占用，请改选'
 else {orders.push(slot);out.textContent=slot+'预约成功'}
 document.querySelector('span').textContent=orders.filter(x=>x==='上午').length
}
function listSlots(){slot=null;out.textContent='已预约：'+orders.join('、')}
</script></body></html>"""
        w[3]["candidate"].update(guide=True, cases={
            "S1": "上午已有首单，再提交上午。", "S2": "提交空闲的下午。",
            "S3": "先提交上午，按提示改选下午，确认后返回列表。",
        })
        for n in (3, 5, 8):
            r[n]["measured"] = {"I1": {"value": 1, "basis": "S1 上午首单保留"}}
        for n, reviewer in ((2, 3), (4, 5), (6, 8)):
            r[n]["plan"][0].update(step="提交已占时段与空闲时段，再在冲突后改选",
                                   expected="只拒绝冲突单，首单保留，改选空闲时段可成功")
            r[reviewer]["observations"][0]["actual"] = "上午首单保留，重复提交被拒，空闲时段可预约，冲突后能改选"
        r[7]["behavior"] = "同一时段只接受首个预约。访客提交时在确认前检查，冲突可改选，空闲可成功。"
        r[8]["observations"][0]["scenarios"].extend([
            {"id": "S2", "actual": "空闲时段成功"},
            {"id": "S3", "actual": "改选下午成功，上午仍保留首单"},
        ])

    def inspect(self, role, index, request):
        payload = inspect_request(role, index, request)
        if index == 5:
            trace = payload["interaction"]
            assert trace["observed"] == [["I1", "1"]]
            assert trace["external_requests"] == 0
            steps = trace["clicks"]
            expected = [
                ("S1:am", "已选择上午"), ("S1:send", "上午已占用，请改选"),
                ("S2:pm", "已选择下午"), ("S2:send", "下午预约成功"),
                ("S2:back", "已预约：上午、下午"),
                ("S3:am", "已选择上午"), ("S3:send", "上午已占用，请改选"),
                ("S3:pm", "已选择下午"), ("S3:send", "下午预约成功"),
                ("S3:back", "已预约：上午、下午"),
            ]
            for step, (name, text) in zip(steps, expected, strict=True):
                assert step["step"] == name and text in step["after"]["text"], step
            self.prototype = payload["candidate"]["files"]["prototype.html"]
            print("G3 verified conflict, success and recovery", trace["trace"], flush=True)
        elif index == 7:
            self.blind = payload["files"]
            assert self.blind["prototype.html"] == self.prototype
        elif index == 8:
            assert payload["candidate"]["files"] == self.blind
            assert "冲突可改选" in payload["restatement"]["behavior"]


def handoff(binary):
    specimen = Recovery()
    with tempfile.TemporaryDirectory() as folder, ExitStack() as stack:
        status = pair(Path(folder), binary, stack, configure=specimen.configure)
        (package,) = Path(status["folder"]).glob("*.zip")
        raw = package.read_bytes()
        digest = hashlib.sha256(raw).hexdigest()
    assert not package.exists()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        archive = root / "delivery.zip"
        archive.write_bytes(raw)
        with zipfile.ZipFile(archive) as bundle:
            assert set(bundle.namelist()) == set(specimen.blind) | {"manifest.json"}
            for name, body in specimen.blind.items():
                assert bundle.read(name) == body.encode()
            meta = json.loads(bundle.read("manifest.json"))
            assert set(meta["cases"]) == {"S1", "S2", "S3"}
            assert {"guide.md", "prd.md", "acceptance.md"} <= set(meta["files"])
        args = [binary, "verify", "--render", "--archive", archive, "--sha256", digest]
        settings = dict(env={"HOME": directory, "PATH": ""}, cwd=root, capture_output=True, timeout=20)
        report = json.loads(subprocess.run(args, check=True, **settings).stdout)
        assert report["approvals"] == 4 and report["archive_sha256"] == digest
        assert report["rendered_diagrams"] >= 2 and not report["identity_attested"]
        archive.write_bytes(raw[:-1])
        denied = subprocess.run(args, **settings)
        assert denied.returncode and b"ARCHIVE_CHANGED" in denied.stderr
        assert list(root.iterdir()) == [archive]
        print("G4 blind files equal exported bytes, clean verify, changed ZIP rejected", digest)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    handoff(Path(sys.argv[1]).resolve(strict=True))
