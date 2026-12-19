"""Map the fixed Git archive, never the source checkout. Preserve all test methods."""

import ast
import sys
import textwrap
from pathlib import Path


def change(file, old, new):
    p = Path(file)
    text = p.read_text()
    if text.count(old) != 1:
        raise ValueError((file, old))
    p.write_text(text.replace(old, new, 1))


def scenarios(file):
    return [
        ast.dump(x)
        for x in ast.walk(ast.parse(Path(file).read_text()))
        if isinstance(x, ast.FunctionDef) and x.name.startswith("test_")
    ]


def fragment(file, name, start, end):
    module = ast.parse(Path(file).read_text())
    (code,) = [
        ast.literal_eval(node.value)
        for node in module.body
        if isinstance(node, ast.Assign)
        and isinstance(node.targets[0], ast.Name)
        and node.targets[0].id == name
    ]
    if code.count(start) != 1 or code.count(end) != 1:
        raise ValueError((file, name))
    return code[code.index(start) : code.index(end)]


def adapt():
    if (Path.cwd() / ".git").exists() or not (Path.cwd() / "scratch-only").is_file():
        sys.exit("Expected disposable reference")
    engine = "tests/test_rust_engine.py"
    learning = "tests/test_rust_learning.py"
    evaluation = "tests/test_rust_evaluation.py"
    routes = "gex_echo/routes.py"
    before = {p: scenarios(p) for p in [engine, learning, evaluation]}
    if [len(v) for v in before.values()] != [10, 5, 6]:
        raise ValueError("Unexpected historical scenario count")
    # Reuse the three original answer factories including the disclosure,
    # recheck and fault logic. Only wire encoding moves to the paired clients.
    basic = fragment(engine, "STUB", 'key=str(request["gate"])', "\nif worker:\n")
    learn = fragment(
        learning, "REVIEW", 'if "cases" in request:', "    print(json.dumps("
    )
    evaluate = fragment(
        evaluation, "STUB", 'if "instruction" in request:', "    if worker:"
    )
    learn += "    return json.dumps(result)\n"
    if evaluate.count("sys.exit(1)") != 1:
        raise ValueError("expected one failed evaluation")
    evaluate = evaluate.replace("sys.exit(1)", "return None", 1) + "    return text\n"
    Path("tests/paired_answers.py").write_text(
        "import json\ndef answer(folder, request, worker):\n"
        + textwrap.indent(learn + evaluate + basic + "\nreturn text\n", "    ")
    )
    change(
        engine,
        r"""        for name in ["codex","claude"]:
            path=self.bin/name
            path.write_text("#!"+sys.executable+"\n"+STUB)
            path.chmod(0o700)""",
        """        from paired_simulator import install
        install(self)""",
    )
    change(
        engine,
        'env={"HOME":str(self.home),"PATH":self.search_path}',
        'env={"HOME":str(self.home),"PATH":self.search_path,"GEX_AGENT_ROUTES":str(self.home/"agents.json")}',
    )
    change(
        learning,
        r"""        cli=self.fx.bin/"claude"
        cli.write_text(cli.read_text().replace('key=str(request["gate"])',REVIEW+'\nkey=str(request["gate"])'))""",
        '        self.fx.simulation="learning"',
    )
    change(
        evaluation,
        r"""        for key in ("codex","claude"):
            file=self.fx.bin/key
            file.write_text(file.read_text().replace('key=str(request["gate"])',STUB+'\nkey=str(request["gate"])'))""",
        '        self.fx.simulation="evaluation"',
    )
    # Preserve the original three independent browser failures and all
    # assertions on that lane. Also run the identical defect with preflight.
    change(engine, '[RUST,"--project",self.root,*map(str,args)]',
           '[self.binary,"--project",self.root,*map(str,args)]')
    change(engine, '        self.search_path=str(self.bin)',
           '''        self.search_path=str(self.bin)
        self.binary = RUST.with_name("no-preflight") if self._testMethodName == "test_dead_control_returns_to_worker" else RUST''')
    change(routes, '("codex", "claude-code")', '("codex", "pi")')
    change(
        routes,
        'reviewer: Route = Route("claude-code")',
        'reviewer: Route = Route("pi")',
    )
    change(
        routes,
        "return sha256(json.dumps(asdict(self), sort_keys=True).encode()).hexdigest()",
        """import os
        pair=json.loads(Path(os.environ["GEX_AGENT_ROUTES"]).read_text())
        pair["transport"]="paired-v1"
        pair["worker"].update(harness=self.worker.harness,family="openai")
        pair["reviewer"].update(harness=self.reviewer.harness,family="glm")
        return sha256(json.dumps(pair, sort_keys=True).encode()).hexdigest()""",
    )
    for file, prior in before.items():
        if not prior or prior != scenarios(file):
            raise ValueError("test bodies changed")
        print(file, len(prior), "test bodies identical")


def entries():
    board = "tests/test_rust_board.py"
    local = "tests/test_rust_local.py"
    task = "tests/test_rust_task_mcp.py"
    before = {p: scenarios(p) for p in [board, local, task]}
    change(board, 'MULTICA_OTHER="fixture")',
           'MULTICA_OTHER="fixture", GEX_AGENT_ROUTES=str(fx.home/"agents.json"))')
    change(task, '"PATH":str(self.fx.bin)}',
           '"PATH":str(self.fx.bin),"GEX_AGENT_ROUTES":str(self.fx.home/"agents.json")}')
    change(local, '        self.db = self.cfg.with_name("board.sqlite")',
           '''        self.db = self.cfg.with_name("board.sqlite")
        from paired_simulator import install
        self.bin = self.home / "bin"
        self.bin.mkdir()
        install(self)''')
    change(local, 'if git else "/nonexistent"}',
           'if git else "/nonexistent","GEX_AGENT_ROUTES":str(self.home/"agents.json")}')
    for file, prior in before.items():
        if not prior or prior != scenarios(file):
            raise ValueError("entry scenario changed")


if __name__ == "__main__":
    adapt()
    if sys.argv[1:] == ["--entries"]:
        entries()
