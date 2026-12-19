// Fixture-free UI smoke checks. This script is trusted. Prototype HTML is data only.
const active = (await listTaskSpaces()).find(s => s.name === '产品原型主路径验证')
if (active && active.ownership !== 'agent') throw Error('space is not agent owned')
const task = await taskSpace(active?.id ?? '产品原型主路径验证')
const page = task.page('p1')
const fs = await import('node:fs/promises')
const { html, actions, binding, measures } = JSON.parse(await fs.readFile(dir+'/input.json', 'utf8'))
const shell = 'data:text/html;charset=utf-8,%3Ctitle%3EPM%20preview%3C%2Ftitle%3E%3Cbody%3E%3C%2Fbody%3E'
if (await page.url() === 'about:blank') await page.goto(shell)
if (await page.url() !== shell) throw Error('unexpected test container')
await page.cdp('Network.enable')
await page.cdp('Network.setBlockedURLs', {urls:['http://*','https://*','ws://*','wss://*','file://*']})
await page.cdp('Network.emulateNetworkConditions', {
  offline:true, latency:0, downloadThroughput:-1, uploadThroughput:-1
})
if (binding.operation==='preview.draft@1') await page.cdp('Runtime.enable')
await page.trace({limit:500, redact:true})
const policy = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'"
let contextId
async function reset() {
  // A fresh document also resets top-level let bindings, listeners and timers.
  if (contextId !== undefined) {
    await page.goto('about:blank')
    await page.goto(shell)
  }
  const {frameTree} = await page.cdp('Page.getFrameTree')
  const frameId = frameTree.frame.id
  await page.cdp('Page.setDocumentContent', {
    frameId, html:'<!doctype html><meta http-equiv="Content-Security-Policy" content="'+policy+'">'+html
  })
  const world = await page.cdp('Page.createIsolatedWorld', {
    frameId, worldName:'pm-board-observer'
  })
  contextId = world.executionContextId
}
function measure(selector, extended) {
  if (window.origin !== 'null' || navigator.onLine || document.querySelector('iframe'))
    throw Error('unexpected document')
  const visible = el => el.checkVisibility({opacityProperty:true, visibilityProperty:true}) &&
    el.getBoundingClientRect().width > 0 && el.getBoundingClientRect().height > 0
  const text = document.body.innerText.trim().replace(/\s+/g,' ').slice(0, 4096)
  const selected = Array.from(document.querySelectorAll(
    'select,input:checked,[aria-pressed=true],[aria-selected=true],[aria-expanded=true]'
  )).filter(visible).map(el =>
    [el.tagName,el.id,el.getAttribute('aria-label'),el.value,el.innerText?.trim().slice(0,60)]
  ).slice(0,32)
  const nodes = [...document.querySelectorAll(selector)]
  const el = nodes[0]
  const label = nodes.length===1 && visible(el) && !el.disabled ?
    (el.innerText || el.getAttribute('aria-label') || el.title || el.value || '').trim().slice(0,100) : ''
  const value=el?.getAttribute('data-pm-value') ?? ''
  if (extended) {
    const active=document.activeElement
    const focus=active?.getAttribute('data-pm')
    if (focus) selected.push(['focus',focus.slice(0,100)])
    for (const node of document.querySelectorAll('input[data-pm],textarea[data-pm]')) {
      if (selected.length>=48) break
      if (!visible(node) || !node.value || node.type==='password') continue
      selected.push(['field',node.dataset.pm.slice(0,100),node.type==='file' ?
        node.files[0]?.name : node.value.slice(0,128)])
    }
  }
  return {state: {text,selected}, label, value:value.slice(0,129), type:el?.type}
}
async function inspect(selector) {
  if (await page.url()!==shell) throw Error('unexpected navigation')
  const {result, exceptionDetails} = await page.cdp('Runtime.evaluate', {
    contextId, expression:'('+measure.toString()+')('+JSON.stringify(selector)+','+extended+')', returnByValue:true
  })
  if (exceptionDetails) throw Error('observation failed')
  return result.value
}
const extended = actions.some(s=>s.includes('@'))
async function perform(action,selector,sample,scenario) {
  const opt={label:'验证场景 '+scenario}
  switch(action) {
    case 'fill':
      if (!['text','search','email','tel','url','textarea','number'].includes(sample.type) ||
          !sample.value || sample.value.length>128) return false
      await page.fill(selector,sample.value)
      break
    case 'enter': case 'escape':
      await page.press(selector,action==='enter'?'Enter':'Escape')
      break
    case 'hover': await page.hover(selector); break
    case 'file': {
      if(sample.type!=='file') return false
      // Only the host creates the synthetic image. No path comes from HTML.
      const file=dir+'/sample.png'
      await fs.writeFile(file,Buffer.from('iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAiUlEQVR4nLXNuQ2AMBAEQPdBU8R0Sw20Q0AA4jHne3elyaft60zVpmWjB9TjCnjHE5COT8A4+gB+CAH2kAPgMQxQhxZADiOoH3ZQPFxB5fAG6SMQ5I5YkDjCQfTIBKEjGfiPfOA8SoHnqAbmAQj0AxMoBywYHchAPMDB/8AH3UEJ3gcruA9icB4Hs3q2qwHymvgAAAAASUVORK5CYII=','base64'))
      await page.setInputFiles(selector,[file])
      break
    }
    default: await page.click(selector,opt)
  }
  return true
}
function effect(state) {
  return JSON.stringify([state.text,state.selected.filter(row=>row[0]!=='focus')])
}
// Only bounded counts and indexes leave the isolated observation world.
// Hidden controls and offscreen vertical content are not evidence of clipping.
function geometry() {
  if (window.origin!=='null'||navigator.onLine||document.querySelector('iframe')) throw Error('unexpected document')
  const width=document.documentElement.clientWidth
  const controls=document.querySelectorAll('[data-pm]')
  const labels=document.querySelectorAll('svg text')
  const clips=[], covered=[], boxes=[]
  let overlaps=0, broken=0
  function rect(el) {
    if (!el.checkVisibility({opacityProperty:true,visibilityProperty:true})) return
    const r=el.getBoundingClientRect()
    if (r.width>0 && r.height>0) return r
  }
  for(let i=0;i<Math.min(controls.length,128);i++){
    const el=controls[i], r=rect(el)
    if(!r) continue
    if(r.left< -1 || r.right>width+1 ||
       (['hidden','clip'].includes(getComputedStyle(el).overflowX) && el.scrollWidth>el.clientWidth+1))
      clips.push(i)
    const x=r.left+r.width/2, y=r.top+r.height/2
    if(!el.disabled && x>=0 && x<width && y>=0 && y<innerHeight &&
       !el.contains(document.elementFromPoint(x,y))) covered.push(i)
  }
  for(let i=0;i<Math.min(labels.length,128);i++){
    const r=rect(labels[i])
    if(!r) continue
    for(const b of boxes) if(Math.min(b.right,r.right)-Math.max(b.left,r.left)>1 &&
        Math.min(b.bottom,r.bottom)-Math.max(b.top,r.top)>1) overlaps++
    boxes.push(r)
  }
  const links=document.querySelectorAll('a[href^="#"]')
  for(let i=0;i<Math.min(links.length,128);i++){
    const key=links[i].getAttribute('href').slice(1)
    if(key && !document.getElementById(key)) broken++
  }
  return {width,overflow:Math.max(0,document.documentElement.scrollWidth-width),
    clips:clips.slice(0,6),covered:covered.slice(0,6),overlaps,broken,
    partial:[controls,labels,links].some(x=>x.length>128)||clips.length>6||covered.length>6}
}
const layout={}
async function recordGeometry(stage) {
  if (await page.url()!==shell) throw Error('unexpected navigation')
  const {result,exceptionDetails}=await page.cdp('Runtime.evaluate',{
    contextId, expression:'('+geometry.toString()+')()',returnByValue:true})
  if(exceptionDetails||!result.value?.width) throw Error('layout failed')
  layout[stage]=result.value
}
// Read visible outcome text, never the expected value or a hidden data attribute.
function outcomes(keys){
  const nodes=Array.from(document.querySelectorAll('[data-pm-result]'))
  return keys.map(id=>{
    const group=nodes.filter(el=>el.dataset.pmResult===id)
    if(group.length!==1) return [id,null]
    const el=group[0],r=el.getBoundingClientRect()
    if(!el.checkVisibility({opacityProperty:true,visibilityProperty:true})||
       !r.width||!r.height||typeof el.innerText!=='string') return [id,null]
    const value=el.innerText.trim()
    return [id,value.length>0 && value.length<=240 ? value : null]
  })
}
const observed=[]
const clicks=[]
let scenario
for (const step of actions) {
  const match = /^(?:(S[1-9]\d*):(?:(fill|enter|escape|hover|file)@)?([a-z0-9-]+)|(step-[1-8]))$/.exec(step)
  if (!match) throw Error('invalid step')
  const key = match[1] ?? 'main'
  if (scenario !== key) {
    await reset()
    if (!scenario) await recordGeometry("initial")
    scenario = key
  }
  const selector = '[data-pm="'+(match[3] ?? match[4])+'"]'
  let sample
  for (let i=0;i<20;i++){
    sample = await inspect(selector)
    if(sample.label) break
    await page.waitForTimeout(100)
  }
  const {label, state:before}=sample
  let after=before
  if (label && await perform(match[2],selector,sample,scenario)) {
    for (let i=0;i<20;i++){
      await page.waitForTimeout(120)
      after=(await inspect(selector)).state
      if(effect(before)!==effect(after)) break
      after=before
    }
  }
  clicks.push({step,label,before,after})
  if(measures && !actions[clicks.length]?.startsWith(key+':')){
    const ids=Object.keys(measures).filter(id=>measures[id].case===key)
    if(ids.length) {
      const {result,exceptionDetails}=await page.cdp('Runtime.evaluate',{
        contextId,expression:'('+outcomes.toString()+')('+JSON.stringify(ids)+')',returnByValue:true})
      if(exceptionDetails) throw Error('outcome failed')
      observed.push(...result.value)
    }
  }
  if(!label || JSON.stringify(before)===JSON.stringify(after)) break
}
await page.screenshot({path:dir+'/screen.png'})
await recordGeometry('terminal')
try {
  await page.cdp('Emulation.setDeviceMetricsOverride',{width:768,height:960,deviceScaleFactor:1,mobile:false})
  await reset()
  await recordGeometry('narrow')
} finally {
  await page.cdp('Emulation.clearDeviceMetricsOverride')
}
if (await page.url()!==shell) throw Error('unexpected navigation')
const raw = await page.trace({limit:500,redact:true})
if (raw.schema!=='ego-browser.trace.v1'||raw.count!==raw.shown) throw Error('incomplete trace')
const network = raw.items.filter(e=>e.method==='Network.requestWillBeSent' && e.url!==shell &&
    !/^(about:blank$|about:srcdoc$|data:image\/|blob:null\/)/.test(e.url)).map(e=>e.requestId)
const report={space:task.spaceId,binding,clicks,network,layout,observed}
if (binding.operation==='preview.draft@1') {
  // Never echo arbitrary console text or URLs into the next model prompt.
  report.diagnostics={
    exceptions:raw.items.filter(e=>e.method==='Runtime.exceptionThrown').length,
    errors:raw.items.filter(e=>e.method==='Runtime.consoleAPICalled' && e.type==='error').length
  }
}
await fs.writeFile(dir+'/report',JSON.stringify(report))
console.log({space:task.spaceId,observed:clicks.length,network:network.length})
