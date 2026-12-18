"""No model. Drive installed Pi through a loopback Responses fixture."""
import os, socketserver, shutil, http.server, json, subprocess, sys, tempfile, threading, time
from pathlib import Path
dumps=lambda x:json.dumps(x,ensure_ascii=False)
class Handler(http.server.BaseHTTPRequestHandler):
 def log_message(self,*a):pass
 def do_POST(self):
  b=self.rfile.read(int(self.headers['Content-Length']))
  if self.headers.get('Content-Encoding')=='zstd':
   import compression.zstd as zstd
   b=zstd.decompress(b)
  o=json.loads(b); reqs.append(o); idx=len(reqs)
  ts=o.get('tools',[]); names=[]
  for t in ts:
   if 'tools' in t:names.extend([t.get('name','')+'.'+k.get('name','') for k in t['tools']])
   else:names.append(t.get('name',t['type']))
  self.send_response(200);self.send_header('Content-Type','text/event-stream');self.end_headers()
  seq=0
  def send(typ,**kw):
   nonlocal seq
   seq+=1
   self.wfile.write(('event: '+typ+'\ndata: '+dumps(dict(type=typ,sequence_number=seq,**kw))+'\n\n').encode())
  resp=dict(id='resp_'+str(idx),object='response',created_at=1,status='in_progress',output=[],model=o['model'])
  send('response.created',response=resp)
  item=dict(type='message',id='msg_01',role='assistant',status='in_progress',content=[])
  send('response.output_item.added',output_index=0,item=item)
  part=dict(type='output_text',text='',annotations=[])
  send('response.content_part.added',item_id=item['id'],output_index=0,content_index=0,part=part)
  part['text']=dumps(answers[idx-1])
  send('response.output_text.delta',item_id=item['id'],output_index=0,content_index=0,delta=part['text'])
  item.update(content=[part],status='completed')
  send('response.output_item.done',output_index=0,item=item)
  resp.update(status='completed',output=[item],usage=dict(input_tokens=20,output_tokens=5,total_tokens=25,input_tokens_details={'cached_tokens':0},output_tokens_details={'reasoning_tokens':0}))
  send('response.completed',response=resp)
tmpdir=tempfile.TemporaryDirectory()
endpoint=tmpdir.name+'/gateway'
server=socketserver.UnixStreamServer(endpoint, Handler)
threading.Thread(target=server.serve_forever,daemon=True).start()

fixture=json.loads(Path('crates/gex-cli/tests/fixtures/booking.json').read_text())
for mode in sys.argv[1:] or ['P0']:
 with tempfile.TemporaryDirectory() as tmp:
  root=Path(tmp)
  cfg=root/'.gex'
  cfg.mkdir()
  (root/'booking.ts').write_text('function booking() {}')
  policy=cfg/'research.json'
  policy.write_text(dumps(dict(wiki=[],code=['booking.ts'],skills=True)))
  policy.chmod(0o600)
  reqs=[]
  read=dict(verdict="SEARCH",queries=["booking"],kind="code",purpose="查预约")
  answers=[read,fixture['claude'][0],read,fixture['claude'][1]]
  if mode=='invalid': answers[0]={'verdict':'PASS','candidate':{}}
  draft=fixture['codex'][0]
  draft['candidate']['summary']='W_CANARY'
  args=dict(endpoint=endpoint,pi=os.path.realpath(shutil.which('pi')),codex=os.path.realpath(shutil.which('codex')),mode=mode,draft=draft,need='访客提交预约，值班员需要避免重复占用。')
  start=time.monotonic()
  p=subprocess.run([os.environ['LAB']],env={'HOME':tmpdir.name,'PATH':'/usr/bin:/bin'},cwd=root,input=dumps(args),capture_output=True,text=True,timeout=60)
  stages=list(map(json.loads,p.stdout.splitlines()))
  print(mode,p.returncode,p.stderr[:1100],[(s['state'],s['detail']) for s in stages],len(reqs),flush=True)
  if mode=='invalid':
   assert len(reqs)==1 and stages[-1]['state']=='BLOCKED_RUNTIME' and stages[-1]['detail']
   continue
  assert [s['state'] for s in stages]==['PLAN','REVIEW','HUMAN']
  assert p.returncode==0 and len(reqs)==4 and all(not r.get('tools') for r in reqs)
  assert 'W_CANARY' not in dumps(reqs[:2]) and 'W_CANARY' in dumps(reqs[2:])
  assert all('function booking' in dumps(reqs[i]) for i in (1,3))
  for stage in stages[1:]:
   proof=stage['trial']
   assert len(proof['previous'])==1
   for run in proof['previous']+[proof]:
    assert run['meter']['input_tokens']==20 and run['meter']['cost_usd'] is None
  print(dumps(dict(mode=mode,synthetic=True,ms=round(1000*(time.monotonic()-start)),
   prompt_bytes=sum(s['trial']['meter']['prompt_bytes']+s['trial']['previous'][0]['meter']['prompt_bytes'] for s in stages[1:]),
   wire_bytes=sum(len(dumps(r).encode()) for r in reqs))))
