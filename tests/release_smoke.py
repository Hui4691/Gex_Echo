"""Check an extracted Linux archive. Only the outer test driver uses Python."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from gex_echo.tests import test_reservation as sample

# Two compiled fixture clients consume the same ordered W, R1 and R2 responses
# already tested at protocol level. They are never built into the application.
STUB = r'''
use std::{env, fs, io::{self, Read, Write}};
fn main(){
    if env::args().nth(1).as_deref()==Some("mcp"){return}
    let mut payload=Vec::new();
    io::stdin().read_to_end(&mut payload).unwrap();
    assert!(!payload.is_empty());
    let exe=env::current_exe().unwrap();
    let client=exe.file_name().unwrap().to_str().unwrap();
    let dir=exe.parent().unwrap().parent().unwrap().join("responses");
    let cursor=dir.join(client);
    let index=fs::read_to_string(&cursor).unwrap().parse::<usize>().unwrap();
    let reply=fs::read(dir.join(format!("{client}-{index}"))).unwrap();
    fs::write(cursor,(index+1).to_string()).unwrap();
    io::stdout().write_all(&reply).unwrap();
}
'''


def prepare(home):
    bindir = home/"clients"
    bindir.mkdir()
    (home/"client.rs").write_text(STUB)
    subprocess.run(["rustc","client.rs","-o","clients/codex"],cwd=home,check=True)
    shutil.copy2(bindir/"codex",bindir/"claude")
    responses=home/"responses"
    responses.mkdir()
    model=sample.Simulated()
    counts={"codex":0,"claude":0}
    for gate in range(1,5):
        for phase in (["W","R1","RESTATE","R2"] if gate==4 else ["W","R1","R2"]):
            if phase=="RESTATE":
                text=json.dumps(dict(verdict="RESTATE",behavior=sample.RULE,open_questions=[]))
            else:
                text=model.run(phase,json.dumps(dict(gate=gate)),"fixture",30).text
                result=json.loads(text)
                result["risk"]["count"]=4
                text=json.dumps(result)
            if phase=="W":
                client="codex"
                payload=[dict(type="item.completed",item=dict(type="agent_message",text=text)),dict(type="turn.completed")]
            else:
                client="claude"
                payload=[dict(type="result",subtype="success",num_turns=1,is_error=False,result=text)]
            (responses/f"{client}-{counts[client]}").write_text("".join(json.dumps(row)+"\n" for row in payload))
            counts[client]+=1
    for client in counts:
        (responses/client).write_text("0")
    return bindir


def verify(archive,root):
    with tarfile.open(archive) as tar:
        tar.extractall(root,filter="data")
    install=next(root.glob("gex-echo-community-*"))
    binary=install/"bin/gex-rs"
    if not binary.is_file() or list(install.rglob("*.py")):
        raise ValueError("Unexpected runtime files")
    project=root/"example"
    project.mkdir()
    home=root/"empty-home"
    home.mkdir()
    clients=prepare(root)
    env={"HOME":str(home),"PATH":os.pathsep.join([str(clients),str(binary.parent)])}
    for name in ("python","python3"):
        if shutil.which(name,path=env["PATH"]):
            raise ValueError("Python visible on runtime PATH")

    def run(*args):
        return subprocess.check_output([binary,*map(str,args)],env=env,cwd=project,timeout=90)

    start=time.monotonic()
    run("init")
    run("new","预约","--body",sample.NEED)
    state=json.loads(run("run"))
    for gate in range(1,5):
        if (state["state"],state["gate"])!=("HUMAN",gate):
            raise ValueError((gate,state["state"],state.get("detail")))
        if json.loads(run("status"))!=state:
            raise ValueError("Status changed after restart")
        state=json.loads(run("reply",state["card"],state["rev"],"通过"))
    if state["state"]!="CLOSED":
        raise ValueError("Did not complete all four gates")
    path,=Path(state["folder"]).glob("*.zip")
    digest=hashlib.sha256(path.read_bytes()).hexdigest()
    result=json.loads(run("verify","--archive",path,"--sha256",digest,"--render"))
    if result["gates"]!=4 or result["approvals"]!=4:
        raise ValueError("Missing approvals")
    print("Verified four fixture approvals, restart, archive and rendering in %.2f s"%(time.monotonic()-start))


if __name__=="__main__":
    with tempfile.TemporaryDirectory() as temp:
        verify(Path(sys.argv[1]),Path(temp).resolve())
