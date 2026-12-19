"""Verify reviewer migration against disposable v0.0.9 tasks, never installed data."""
import json, sys, hashlib, sqlite3, subprocess, shutil
from pathlib import Path
from test_rust_engine import Engine
from contextlib import closing
new = Path(sys.argv[1])
case = sys.argv[2]
closed = case == 'closed'
gate = {'closed': 4, 'g2': 2, 'g3': 3}[case]
expected = 'CLOSED' if closed else 'PLAN'
fx = Engine()
try:
    fx.setUp()
    if case == 'g3':
        fx.model.ui = True
        fx.prepare()
    st = fx.start()
    assert st['state'] == 'HUMAN', st['state']
    st = fx.reply(st)
    assert st['state'] == 'HUMAN' and st['gate'] == 2, st['state']
    if case == 'g3':
        st = fx.reply(st)
        assert st['gate'] == 3 and st['state'] == 'PREVIEW_UNAVAILABLE', st['state']
    if closed:
        for _ in range(3):
            st = fx.reply(st)
        assert st['state'] == 'CLOSED'
    print('old', case, st['state'], flush=True)
    for name in ('claude', 'codex', 'pi'):
        f = fx.bin / name
        f.write_text('#!/bin/sh\n/usr/bin/touch "$HOME/called"\nexit 1\n')
        f.chmod(0o700)
    db = fx.cfg.parent / 'board.sqlite'
    db.chmod(0o600)

    def hashfile(f):
        return hashlib.sha256(f.read_bytes()).hexdigest()

    def signed(f):
        with closing(sqlite3.connect(f.as_uri() + '?mode=ro&immutable=1', uri=True)) as cx:
            return cx.execute('SELECT gen,seal,packet FROM attempt WHERE packet IS NOT NULL ORDER BY gen').fetchall()
    sign = signed(db)
    assert len(sign) == (4 if closed else gate - 1)
    routes = fx.home / 'agents.json'
    routes.write_text(json.dumps(dict(worker=dict(binary=str(fx.bin / 'codex'), socket=str(fx.home / 'w'), model='gpt-5.5', thinking='high'), reviewer=dict(binary=str(fx.bin / 'pi'), socket=str(fx.home / 'r'), model='workbuddy/glm-5.3-flash', thinking='off', timeout_secs=12, images=True))))
    routes.chmod(0o600)
    env = dict(HOME=str(fx.home), PATH=str(fx.bin), GEX_AGENT_ROUTES=str(routes))

    def cli(*args, error=False):
        p = subprocess.run([new, *args], cwd=fx.home, env=env, capture_output=True, text=True, timeout=12)
        assert p.returncode == int(error), (p.stderr, args[0])
        return p.stderr.strip() if error else json.loads(p.stdout)
    source = hashfile(db)
    scope = 'project/' + json.loads(fx.cfg.read_text())['project']['key']
    out = fx.home / 'new.sqlite'
    args = ('migrate-review', db, '--scope', scope, '--output', out, '--sha256')
    assert cli(*args, '0' * 64, error=True) == 'CHECKPOINT_MISMATCH'
    assert not out.exists()
    if case == 'g3':
        wrong = fx.home / 'identity.sqlite'
        shutil.copy(db, wrong)
        with closing(sqlite3.connect(wrong)) as cx:
            assert cx.execute('SELECT gate,state FROM attempt WHERE head=1').fetchall() == [(3, 'REVIEW')]
            cx.execute("UPDATE task SET paused='RUN_MISMATCH'")
            cx.execute("UPDATE event SET state='RUN_MISMATCH' WHERE seq=(SELECT max(seq) FROM event)")
            cx.commit()
        assert cli(args[0], wrong, *args[2:], hashfile(wrong), error=True) == 'PAUSED'
        assert not out.exists()
    receipt = cli(*args, source)
    pin = receipt['manifest']
    assert hashfile(out) == receipt['output'] and hashfile(db) == source and (signed(out) == sign)
    assert receipt['restarted'] == int(not closed)
    with closing(sqlite3.connect(out.as_uri() + '?mode=ro&immutable=1', uri=True)) as cx:
        assert cx.execute("SELECT phase FROM job WHERE status='OPEN'").fetchall() == ([] if closed else [('R1',)])
        if not closed:
            body = json.loads(cx.execute('SELECT body FROM attempt WHERE head=1').fetchone()[0])
            assert body['W']['candidate'] and body['reused_from'] and (not any((key in body for key in ('R1', 'R2', 'proof_R1', 'proof_R2'))))
    assert cli('inspect', out, '--manifest', '0' * 64, error=True) == 'CHECKPOINT_MISMATCH'
    assert cli('inspect', out, '--manifest', pin)['tasks'][0]['state'] == expected
    cli(*args, source, error=True)
    assert hashfile(out) == receipt['output']
    db.rename(fx.home / 'original')
    shutil.copy(out, db)
    assert cli('--project', fx.root, 'status', error=True) == 'CHECKPOINT_MISMATCH'
    env['GEX_REVIEW_MANIFESTS'] = json.dumps({scope: pin})
    for _ in range(2):
        status = cli('--project', fx.root, 'status')
        assert status['state'] == expected and status['gate'] == gate
    tasks = cli('--project', fx.root, 'evolution', 'list')['tasks']
    assert len(tasks) == 1
    usage = cli('--project', fx.root, 'evolution', 'usage', tasks[0]['task'])
    assert usage['totals']['calls'] == {'closed': 13, 'g2': 6, 'g3': 8}[case], usage['totals']
    assert cli('--project', fx.root, 'reply', st['card'], str(st['rev']), '通过', error=True)
    assert not (fx.home / 'called').exists()
    print('PASS', case, expected, len(sign), 'preserved signatures, stale reply blocked, pin checked, no clients')
finally:
    fx.doCleanups()
