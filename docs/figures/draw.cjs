// Run with Node.js from any directory. Dependencies and font notes in README.md.
const { writeFileSync } = require('node:fs')
const { join } = require('node:path')
const rough = require('roughjs')
const { Resvg } = require('@resvg/resvg-js')
const g = rough.generator()
const ink = '#213449', teal = '#09685f', blue = '#35579c', rust = '#974825'
const mint = '#dcf4e9', sky = '#e4edff', peach = '#ffe5cd', gold = '#ffdf84'
let parts, seed, en, height
function start(h) {
  height = h
  seed = 16
  parts = ['<rect width="100%" height="100%" fill="#fffdf6"/>',
    '<defs><pattern id="grid" x="0" y="0" width="24" height="24" patternUnits="userSpaceOnUse"><circle cx="12" cy="12" r="1.05" fill="#dce4e4"/></pattern></defs><rect width="100%" height="100%" fill="url(#grid)"/>']
}
function paint(obj) {
  for (const p of g.toPaths(obj)) {
    parts.push(`<path d="${p.d}" fill="${p.fill || 'none'}" stroke="${p.stroke || 'none'}" stroke-width="${p.strokeWidth}"/>`)
  }
}
function opts(stroke, fill, strokeWidth=2.1, roughness=1) {
  return { stroke, fill, fillStyle:'solid', strokeWidth, roughness, seed: ++seed * 133 }
}
function line(points, color=ink, width=2.1, noise=1.15) {
  paint(g.linearPath(points, opts(color, undefined, width, noise)))
}
function arrow(x,y,u,v,color=ink) {
  line([[x,y],[u,v]],color,2.5)
  const a = Math.atan2(v-y,u-x)
  const side = b => [u-16*Math.cos(a+b),v-16*Math.sin(a+b)]
  line([side(.48),[u,v],side(-.48)],color,2.8)
}
function ring(x,y,r,fill,color=ink) {
  paint(g.ellipse(x,y,2*r,2*r,opts(color,fill,2.2,.78)))
}
function box(x,y,w,h,fill='#fff',color=ink) {
  paint(g.rectangle(x,y,w,h,opts(color,fill,2.2,1.44)))
}
function label(x,y,zh,eng,size=24,color=ink,bold=false) {
  const face = en ? 'Comic Sans MS, DejaVu Sans' : 'LXGW Bright Code GB, AR PL UKai CN, Noto Sans CJK SC'
  const value = (en ? eng : zh).replaceAll('&','&amp;')
  parts.push(`<text x="${x}" y="${y}" font-size="${size}" font-family="${face}" fill="${color}" font-weight="${bold?700:400}" text-anchor="middle">${value}</text>`)
}
function title(n,zh,eng) {
  line([[33,51],[88,46]],gold,25)
  label(60,57,n,n,28,ink,true)
  label(510,58,zh,eng,33,ink,true)
}
function person(x,y) {
  ring(x,y-13,17,peach)
  paint(g.path(`M${x-31} ${y+29} q3 -26 31 -22 q28 -3 31 22 Z`,opts(ink,peach)))
  line([[x-12,y-19],[x-3,y-22],[x+7,y-27]])
}
function page(x,y) {
  box(x-23,y-27,43,55)
  for (let i=-15; i<=16; i+=15) {
    line([[x-15,y+i],[x-11,y+i+4],[x-6,y+i-4]],teal)
    line([[x,y+i],[x+12,y+i]])
  }
}
function lens(x,y) {
  ring(x-4,y-4,20,'white',blue)
  line([[x+10,y+11],[x+27,y+30]],blue,6)
  line([[x-14,y-4],[x-8,y+2],[x+4,y-12]],blue,2.8)
}
function save(name) {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="${height}" stroke-linecap="round" stroke-linejoin="round">${parts.join('')}</svg>`
  const raster = new Resvg(svg,{fitTo:{mode:'width',value:2000}})
  writeFileSync(join(__dirname, name+(en?'.en':'.zh')+'.png'),raster.render().asPng())
}
function pad(x,y) {
  page(x-7,y)
  paint(g.path(`M${x+4} ${y+23} l4 -13 l24 -31 l10 8 l-25 31 Z`,opts(ink,gold)))
  line([[x+8,y+11],[x+16,y+17]])
}
function folder(x,y) {
  paint(g.path(`M${x-36} ${y+25} v-49 h25 l8 9 h36 v40 Z`,opts(ink,gold)))
  box(x-26,y-9,48,29)
  paint(g.path(`M${x-35} ${y+25} l7 -29 h66 l-7 29 Z`,opts(ink,peach)))
}
function monitor(x,y) {
  box(x-34,y-27,68,47,'white')
  line([[x-32,y-14],[x+31,y-14]])
  line([[x-17,y+31],[x+16,y+31]])
  line([[x,y+21],[x,y+31]])
  line([[x-20,y-3],[x-6,y-3]],teal,4)
  paint(g.path(`M${x+2} ${y-7} l21 12 l-10 2 l-4 10 Z`,opts(ink,gold)))
}
function curve(d,c) {paint(g.path(d,opts(c,undefined,2.5,.85)))}
function cycle() {
  start(568)
  title('01','标准四关，谁来拍板？','Standard route · Who decides?')
  const xs=[95,293,502,715,909]
  const nodes=[
    [folder,'需求','Request','终端或看板','CLI or board',peach],
    [pad,'Codex CLI','Codex CLI','设计与自检','Draft & check',mint],
    [lens,'Pi','Pi','先定计划再核稿','Plan, then test',sky],
    [person,'本人拍板','Owner','到确认点时','At checkpoints','#fff2bf'],
    [page,'交付包','Delivery','第四关签发','G4 signed',mint]
  ]
  nodes.forEach(([draw,zh,eng,sub,subEn,bg],i)=>{
    const x=xs[i]
    ring(x,180,52,bg)
    draw(x,180)
    label(x,272,zh,eng,26,ink,true)
    label(x,304,sub,subEn,21)
    if(i)arrow(xs[i-1]+61,180,x-64,180)
  })
  curve('M500 119 C470 75 321 75 294 118',rust)
  line([[292,103],[294,118],[310,114]],rust,3)
  label(397,127,'不合格，返工','Revise',20,rust,true)
  curve('M715 324 L715 417 Q713 430 648 430 L230 430 Q211 428 211 404 L211 296',teal)
  line([[199,311],[211,296],[224,309]],teal,3)
  label(470,409,'通过进下一关，退回则改稿','Advance or revise as directed',20,teal,true)
  line([[502,323],[502,361]],blue)
  line([[502,361],[291,361]],blue)
  arrow(291,361,291,321,blue)
  label(395,346,'暂存，进下一关','Carry forward',19,blue,true)
  line([[60,466],[946,464]],ink,1.5)
  line([[66,515],[254,510]],gold,28)
  label(158,522,'Gex Echo','Gex Echo',29,ink,true)
  label(606,521,'主服务记录版本、调度验收，按确认节奏暂停','Tracks versions, runs reviews and pauses for decisions',en?23:25,ink,true)
  save('cycle')
}
function reviews() {
  start(517)
  title('02','标准四关，哪几次需要我确认？','Standard route · When do I sign off?')
  const x=[272,465,655,852]
  const captions=[[page,'需求分析','Discovery','问题与范围','Scope & flow'],[pad,'产品设计','Product design','功能与上下游','Features & flows'],[monitor,'交互设计','UX design','入口与原型','Entry & prototype'],[folder,'交付文件','Handoff','组装与复核','Build & verify']]
  x.forEach((v,i)=>{
    captions[i][0](v,128)
    label(v,198,captions[i][1],captions[i][2],24,ink,true)
    label(v,230,captions[i][3],captions[i][4],20)
    if(i)arrow(x[i-1]+58,130,v-55,130,teal)
  })
  for(const [i,n] of [4,2,1].entries()){
    const y=287+i*65
    label(105,y+8,n+(i?' 次':' 次 · 默认'),n+(i?' review'+(n===2?'s':''):' · default'),23,ink,true)
    line([[221,y],[911,y]],teal,2.3)
    x.forEach((v,k)=>{
      if((k+1)%(4/n)===0){
        ring(v,y,22,gold)
        line([[v-11,y],[v-2,y+9],[v+13,y-10]],ink,3.4)
      }else ring(v,y,8,'white',teal)
    })
  }
  label(500,485,'小圈先留稿，黄勾由本人确认整组。每关都独立验收。','Open dots carry work forward. Gold checks sign the group. Every gate gets reviewed.',en?20:23,teal,true)
  save('reviews')
}
function books(x,y){
  for(const [i,c] of [sky,gold,mint].entries()){
    box(x-32+i*21,y-27+i*3,17,56-i*3,c)
    line([[x-28+i*21,y+17],[x-20+i*21,y+17]])
  }
}
function bulb(x,y){
  paint(g.path(`M${x-9} ${y+15} c0 -11 -15 -12 -13 -29 c3 -28 45 -25 45 1 c0 15 -13 20 -14 28 Z`,opts(ink,gold)))
  for(const v of [21,27])line([[x-8,y+v],[x+8,y+v]])
  line([[x,y+11],[x,y-1],[x-7,y-8],[x,y-4],[x+7,y-9]])
  line([[x-31,y-24],[x-39,y-31]],rust)
  line([[x+31,y-24],[x+39,y-31]],rust)
}
function agent(x,y,review) {
  const color=review?blue:teal
  parts.push(`<g transform="translate(${x} ${y})">`)
  line([[0,-23],[0,-35]],color)
  ring(0,-38,4,gold,color)
  box(-35,-8,70,15,'white',color)
  paint(g.path('M-28 -11 Q-28 -21 -17 -21 H17 Q28 -21 28 -11 V13 Q28 23 17 23 H-17 Q-28 23 -28 13 Z',
    opts(color,review?sky:mint,2.5,.7)))
  for (const eye of [-10,10]) line([[eye,-6],[eye,0]],ink,4,.45)
  curve('M-7 10 Q0 15 7 10',color)
  if (review) {
    ring(23,12,13,'white',blue)
    line([[33,22],[45,36]],blue,5)
    line([[16,12],[21,17],[29,7]],teal,2.2,.48)
  } else {
    paint(g.path('M15 32 L19 19 L42 -9 L51 -1 L28 27 Z',opts(ink,gold,2,.55)))
    line([[19,19],[28,27]],ink,1.7,.5)
  }
  parts.push('</g>')
}
function checkpoint() {
  start(815)
  title('03','一关之内，验收端何时能看稿？','When can the reviewer see the draft?')
  const xs=[106,365,635,888]
  const actors=[['本人 / 入口','Owner / input',peach],['Rust 宿主','Rust host','#fff1bd'],['Codex CLI','Codex CLI',mint],['Pi 验收','Pi review',sky]]
  xs.forEach((x,i)=>{
    box(x-94,90,188,54,actors[i][2])
    label(x,126,...actors[i].slice(0,2),23,ink,true)
    for(let y=152;y<752;y+=19) line([[x,y],[x,y+9]],'#a2aeb3',1.5,.4)
  })
  const msg=(a,b,y,zh,eng,color=ink)=>{
    arrow(xs[a],y,xs[b],y,color)
    label((xs[a]+xs[b])/2,y-10,zh,eng,21,color)
  }
  msg(0,1,198,'提交需求','Submit brief')
  msg(1,2,252,'本关任务与依据','Brief & sources',teal)
  msg(2,1,307,'交稿、自检','Draft & checks',teal)
  msg(1,3,367,'R1 · 需求与已批依据，隐藏本版稿件','R1 · Request and evidence, no draft',blue)
  msg(3,1,421,'交回检查计划','Return independent plan',blue)
  line([[462,460],[788,455]],gold,26)
  label(625,466,'锁定计划，再开放稿件','Lock plan before disclosure',22,ink,true)
  msg(1,3,526,'R2 · 新会话核对计划、冻结稿和证据','R2 · New session, plan, draft and evidence',blue)
  msg(3,1,580,'逐项结论与引文','Findings with citations',blue)
  msg(1,0,637,'合格后交给本人','Show if passed',rust)
  msg(0,1,696,'本人回复通过','Approve version',rust)
  msg(1,2,746,'下一关（G1–G3）','Next gate (G1–G3)',teal)
  label(662,794,'第四关通过后改为校验并交付 ZIP','After G4, verify and deliver the ZIP instead.',21,ink,true)
  save('checkpoint')
}

function recovery() {
  start(658)
  title('04','遇到阻碍，下一步该谁做？','Who acts when work stalls?')
  const rows=[
    ['业务前提不清','Missing fact','本人补充事实','Owner clarifies','同关新版本','New draft',sky,blue],
    ['验收不合格或退回','Rejected draft','工作端按原因修订','Worker revises','重新独立验收','Review again',mint,teal],
    ['方案分歧需裁决','Design dispute','本人权衡代价与反例','Owner weighs options','按裁决处理','Act on decision',peach,rust],
    ['运行环境故障','Runtime failure','修复后回复「重试」','Repair, then retry','恢复暂停步骤','Resume step','#fff1bd',ink]
  ]
  ;[ ['遇到什么','Problem'],['谁来处理','Action'],['下一步','Outcome'] ].forEach((a,i)=>label([163,501,838][i],115,...a,22,ink,true))
  rows.forEach(([a,b,c,d,e,f,bg,color],i)=>{
    const y=180+113*i
    box(29,y-35,268,70,bg,color)
    label(163,y+8,a,b,23,color,true)
    arrow(311,y,357,y,color)
    label(501,y+8,c,d,22)
    line([[394,y+24],[606,y+22]],color,1.4)
    arrow(644,y,690,y,color)
    box(702,y-35,268,70,'white',color)
    label(836,y+8,e,f,23,color,true)
  })
  line([[113,612],[887,610]],gold,31,.8)
  label(500,619,'补充、返工和重试都不会代替本关批准','Clarifying, revising or retrying never counts as approval.',23,ink,true)
  save('recovery')
}
// The overview and the five detail drawings share colors, numbers and role icons.
const ochre='#8b481a', paper='#fffdf6', warm='#fff3cb'
function mark(x,y,n,c){
  ring(x,y,20,c,c)
  label(x,y+8,n,n,22,'#fff',true)
}
function arrowRow(x,y,end,z,e,c=ink){
  arrow(x,y,end,y,c)
  label((x+end)/2,y-12,z,e,20,c,true)
}
function badge(x,y,draw,bg) {
  ring(x,y,46,bg)
  draw(x,y)
}
function lock(x,y){
  paint(g.path(`M${x-16} ${y-5} v-12 c0 -26 32 -26 32 0 v12`,opts(ink,undefined,4,.5)))
  box(x-24,y-8,48,36,gold)
  ring(x,y+5,4,ink)
  line([[x,y+7],[x,y+16]],ink,4)
}
function stack(x,y){
  box(x-34,y-17,44,53,mint,teal)
  box(x-24,y-25,44,53,sky,blue)
  page(x+10,y-7)
}
function worker(x,y){ agent(x,y,false) }
function reviewer(x,y){ agent(x,y,true) }

function routing(){
  start(488)
  box(240,21,520,61,warm,ochre)
  label(500,61,'G0 · 判断范围、风险与依赖','G0 · Assess scope, risk and dependencies',en?22:26,ink,true)
  line([[500,85],[500,110],[174,110]],ink)
  line([[500,110],[826,110]],ink)
  const tracks=[
    [174,teal,mint,'局部小改 · 可选','Local · opt in',[
      ['F1 · 核对改动范围','F1 · Confirm scope'],
      ['F2 · 交付与验收','F2 · Deliver and verify'],
      ['可只确认交付','Sign off at delivery'],
      ['或两步都确认','or at both steps']]],
    [500,blue,sky,'标准四关 · 默认','Standard · default',[
      ['G1 · 查明真实需求','G1 · Discovery'],
      ['G2 · 详细产品设计','G2 · Product design'],
      ['G3 · 验证交互','G3 · Interaction tests'],
      ['G4 · 规格与交付','G4 · Handoff']]],
    [826,ochre,peach,'关联需求 · 本地终端','Linked · local CLI',[
      ['总体 G1 后确认拆分','Split after parent G1'],
      ['G2 后联验机制','Check links after G2'],
      ['G4 后联验交付','Test handoffs after G4'],
      ['确认整组业务结果','Approve overall outcome']]]
  ]
  for(const [x,color,bg,z,e,rows] of tracks){
    arrow(x,110,x,145,color)
    box(x-144,151,288,239,bg,color)
    label(x,190,z,e,en?23:25,color,true)
    line([[x-118,206],[x+118,206]],color,1.5)
    rows.forEach(([a,b],i)=>label(x,243+41*i,a,b,en?20:22,ink))
  }
  line([[174,393],[174,446],[500,446]],rust)
  arrow(500,446,500,397,rust)
  label(336,431,'快速路径被否决','Fast path vetoed',20,rust,true)
  label(729,451,'回到标准 G1 重新查证','Reassess at standard G1',22,rust,true)
  save('routing')
}

function system(){
  start(992)
  line([[306,47],[693,45]],gold,33)
  label(500,55,'终端或 Multica  ·  标准流程','Standard · CLI or Multica',28,ink,true)
  arrow(500,79,500,110)
  box(217,119,566,455,warm)
  label(500,162,'Gex Echo · Rust 宿主','Gex Echo · Rust host',29,ink,true)
  const icons=[page,pad,monitor,folder]
  const gates=[['需求分析','Discovery'],['产品设计','Design'],['交互原型','UX'],['规格交付','Handoff']]
  gates.forEach(([z,e],i)=>{
    const x=296+136*i
    icons[i](x,218)
    label(x,280,z,e,22,ink,true)
    if(i) arrow(x-86,218,x-49,218)
  })
  line([[243,300],[760,300]],ochre,1.5)
  label(500,331,'按角色提供快照，按版本记录证据与签认','Role-based snapshots and versioned approvals',en?20:21,ochre)
  parts.push('<g transform="translate(0 110)">')
  worker(322,309)
  reviewer(678,309)
  arrowRow(391,292,611,'锁定计划后核稿','After plan lock',teal)
  arrow(611,321,391,321,rust)
  label(500,350,'退回修改后复验','Revise & recheck',20,rust,true)
  label(322,383,'Codex CLI','Codex CLI',25,teal,true)
  label(327,423,'查证、设计与自检','Investigate and draft',20)
  mark(en?550:575,377,'2',blue)
  label(en?675:686,384,'Pi 独立验收','Pi review',en?20:24,blue,true)
  label(657,423,'先锁定检查计划，再看稿','Lock plan, then read',20)
  parts.push('</g>')
  badge(116,256,books,mint)
  mark(116,159,'1',teal)
  arrow(167,256,207,256,teal)
  label(116,353,'渐进式披露','Progressive',en?22:25,teal,true)
  if(en) label(116,382,'','disclosure',22,teal,true)
  label(116,425,'Wiki 与代码快照','Wiki and code',en?18:20)
  label(116,461,'按需展开技能','Skills on demand',en?19:20)
  badge(897,256,stack,sky)
  mark(897,159,'3',blue)
  arrow(795,256,840,256,blue)
  label(896,353,'跨关产物复用','Reuse across',en?22:24,blue,true)
  if(en) label(896,382,'','gates',22,blue,true)
  label(896,425,'用已审原件组装','Reviewed files',20)
  label(896,461,'PRD、原型和用例','PRD, prototype, tests',en?17:20)
  label(896,520,'末关签发后交付','Deliver after G4',en?18:20,blue,true)
  parts.push('<g transform="translate(0 110)">')
  arrow(611,472,562,524,blue)
  label(728,508,'每关验收，按组呈交','Review each gate',21,blue,true)
  person(501,526)
  arrow(440,524,390,473,teal)
  label(255,508,'通过后继续，退回则修订','Advance or revise',20,teal,true)
  label(500,594,'本人确认','Owner decides',25,ink,true)
  line([[390,583],[251,583]],ochre)
  arrow(251,583,251,635,ochre)
  line([[610,583],[745,583]],teal)
  arrow(745,583,745,635,teal)
  mark(en?105:136,676,'4',ochre)
  label(282,683,'业务决策记忆','Decision memory',26,ochre,true)
  label(260,726,'这次定下了什么？','What did we decide?',22,ochre,true)
  label(260,765,'本单沿用，只有选中的决定才跨单复用','Only selected decisions carry over',en?19:21)
  mark(en?587:633,676,'5',teal)
  label(774,683,'方法自进化','Method evolution',26,teal,true)
  label(748,726,'下次该多查什么？','What should we check next?',22,teal,true)
  label(748,765,'从错例提炼方法，复验后由本人批准','Learn from a miss, retest, get approval',en?19:21)
  line([[261,789],[261,823],[313,823]],ochre)
  arrow(313,823,346,823,ochre)
  line([[748,789],[748,823],[688,823]],teal)
  arrow(688,823,654,823,teal)
  line([[371,824],[630,821]],gold,27)
  label(501,831,'下一条需求按需取用','Ready for the next brief',en?20:23,ink,true)
  parts.push('</g>')
  // The dotted line carries selected decisions and released methods to later work.
  parts.push('<g stroke-dasharray="7 9">')
  curve('M500 954 Q500 970 475 970 H51 Q20 970 20 938 V80 Q20 46 58 46 H244',teal)
  parts.push('</g>')
  arrow(245,46,282,46,teal)
  save('system')
}
function section(n,z,e,c,h) {
  start(h)
  mark(52,46,n,c)
  label(513,57,z,e,en?29:31,c,true)
}
function at(x,y,draw,z,e,bg,c=ink){
  badge(x,y,draw,bg)
  label(x,y+87,z,e,en?22:24,c,true)
}
function context(){
  section('1','渐进式披露  ·  先看什么，再查什么？','Progressive disclosure  ·  What comes first?',teal,269)
  at(117,144,page,'目标与硬约束','Goal & constraints',mint)
  at(378,144,books,'L0 · 授权目录','L0 · Index',warm)
  at(624,144,lens,'L1 · 条件与例外','L1 · Conditions',sky)
  at(875,144,folder,'L2 · 原文与引用','L2 · Full text',mint)
  arrowRow(178,144,316,'按角色','By role',teal)
  arrowRow(439,144,561,'看摘要','Summary',teal)
  arrowRow(688,144,814,'查依据','Verify',teal)
  save('context')
}
function sequence(){
  section('2','独立验收  ·  候选稿何时可见？','Independent review  ·  When is the draft visible?',blue,320)
  at(104,149,reviewer,'R1 · 独立找反例','R1 · Plan checks',sky)
  at(367,149,lock,'锁定检查计划','Lock the plan',warm)
  at(628,149,stack,'开放本版稿件','Reveal the draft',sky)
  at(893,149,lens,'R2 · 逐项核证','R2 · Verify',mint)
  arrow(166,150,301,150,blue)
  arrow(430,150,565,150,blue)
  arrow(691,150,829,150,blue)
  line([[45,280],[455,280]],gold,20)
  label(251,287,'原始需求与已批依据','Request and approved context',21,ink,true)
  label(749,287,'新会话核稿，缺陷退回修订','New session to check the draft',21,blue,true)
  save('sequence')
}
function reuse(){
  section('3','跨关产物复用  ·  一份原件，多处引用','Reuse across gates  ·  One source, many uses',blue,318)
  const lanes=[
    ['需求范围 · 流程图','Scope & flow','PRD · 可编辑图源','PRD & editable diagrams'],
    ['产品设计 · 场景','Design & scenarios','业务规格 · 验收用例','Rules & acceptance tests'],
    ['页面动作 · 原型','Actions & prototype','功能地图 · 原型','Map & prototype']
  ]
  lanes.forEach(([a,b,c,d],i)=>{
    const y=109+i*76
    label(68,y+7,'G'+(i+1),'G'+(i+1),23,blue,true)
    label(228,y+7,a,b,22)
    arrow(367,y,431,160+22*i,teal)
    arrow(562,160+22*i,622,y,teal)
    label(800,y+7,c,d,22,ink,true)
  })
  badge(498,173,folder,warm)
  label(496,264,'G4 组装','G4 assembly',23,teal,true)
  save('reuse')
}
function memory(){
  section('4','业务决策记忆  ·  哪些决定能跨单？','Decision memory  ·  What carries over?',ochre,305)
  person(106,181)
  label(106,256,'本人批准','Owner approves',en?20:23,ink,true)
  line([[155,180],[274,180],[274,118],[345,118]],ink)
  arrow(345,118,396,118,teal)
  line([[274,180],[274,245],[338,245]],ink)
  arrow(338,245,396,245,ochre)
  page(444,118)
  books(444,245)
  label(701,113,'本单记忆  ·  全部有效决定','This task  ·  All approved decisions',en?21:24,teal,true)
  label(701,150,'后续关卡沿用','Carried into later gates',20)
  label(701,235,'项目记忆  ·  仅本人选中项','Project  ·  Explicit selections only',en?21:24,ochre,true)
  label(701,272,'保留来源和版本，变更时核对影响','Check dependencies on change',20)
  save('memory')
}
function learning(){
  section('5','方法自进化  ·  一次漏检怎样改进下一次检查？','Method evolution  ·  Learning from a missed case',teal,306)
  const steps=[
    [pad,'归因错例','Identify miss',peach],
    [bulb,'提出方法','Propose',warm],
    [lens,'独立复验','Retest',sky],
    [person,'本人批准','Approve',peach],
    [books,'新单使用','Next request',mint]
  ]
  steps.forEach(([draw,z,e,bg],i)=>{
    const x=97+i*201
    at(x,143,draw,z,e,bg)
    if(i)arrow(x-139,142,x-62,142,teal)
  })
  label(500,278,'复验不通过就重拟。已发布的方法可以回退。','Revise failed proposals. Published methods can roll back.',21,teal,true)
  save('learning')
}

for (en of [false,true]) {
  system()
  routing()
  context()
  sequence()
  reuse()
  memory()
  learning()
  // Operational references indexed in docs/figures/README.md.
  cycle()
  reviews()
  checkpoint()
  recovery()
}
