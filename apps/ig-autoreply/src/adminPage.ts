export const ADMIN_HTML = `<!doctype html>
<html lang="es"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="robots" content="noindex"><title>Respuestas automáticas</title>
<style>
:root{--bg:#0f1115;--card:#181b22;--card2:#12151b;--line:#2a2f3a;--tx:#e8eaf0;--mut:#9aa3b2;--ac:#6aa9ff;--ok:#4cc38a;--bad:#ff6b6b;--warn:#f0b35a;--r:12px;color-scheme:dark}
*{box-sizing:border-box}[hidden]{display:none!important}html{-webkit-text-size-adjust:100%}
body{margin:0;background:var(--bg);color:var(--tx);font:clamp(14px,1.2vw + 11px,16px)/1.45 system-ui,sans-serif;padding:max(12px,env(safe-area-inset-top)) max(12px,env(safe-area-inset-right)) max(12px,env(safe-area-inset-bottom)) max(12px,env(safe-area-inset-left))}
main{max-width:1100px;margin:0 auto;display:grid;gap:clamp(12px,2vw,22px)}
.app{display:grid;gap:clamp(12px,2vw,22px)}
h1{font-size:clamp(1.25rem,3vw,1.75rem);margin:0}h2{font-size:1.05rem;margin:0}
header,.head{display:flex;flex-wrap:wrap;gap:.5rem 1rem;align-items:center;justify-content:space-between}
.card{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:clamp(12px,2vw,18px);min-width:0;display:grid;gap:12px}
.row{display:flex;flex-wrap:wrap;gap:.5rem;align-items:center}
.mut{color:var(--mut)}.err{color:var(--bad)}.small{font-size:.85em}
.badge{font-size:.75em;padding:.15em .6em;border-radius:99px;border:1px solid var(--line);color:var(--mut);white-space:nowrap}
.badge.on,.badge.ok{color:var(--ok);border-color:var(--ok)}.badge.off,.badge.bad{color:var(--bad);border-color:var(--bad)}.badge.warn{color:var(--warn);border-color:var(--warn)}
button,input,textarea,select{font:inherit;color:inherit}
button{background:var(--ac);color:#06101f;border:0;border-radius:8px;padding:.55em 1em;min-height:44px;cursor:pointer;font-weight:600}
button:disabled{opacity:.55;cursor:default}
button.sec{background:transparent;color:var(--tx);border:1px solid var(--line)}button.del{background:transparent;color:var(--bad);border:1px solid var(--bad)}
button.sm{min-height:36px;padding:.3em .8em;font-size:.9em}
input[type=text],input[type=search],input[type=password],input[type=datetime-local],textarea,select{width:100%;background:#0c0e12;border:1px solid var(--line);border-radius:8px;padding:.6em .75em;min-height:44px}
textarea{resize:vertical;min-height:7em}
label{display:grid;gap:.3rem;font-weight:600;font-size:.9em}label small{font-weight:400;color:var(--mut)}
label.chk{display:flex;align-items:center;gap:.6rem;min-height:44px}label.chk input{width:22px;height:22px}
.tools{display:grid;gap:10px;grid-template-columns:minmax(0,1fr) minmax(0,200px)}
@media(max-width:520px){.tools{grid-template-columns:1fr}}
.reels{display:grid;gap:8px}
.reel{display:grid;grid-template-columns:56px minmax(0,1fr) auto;gap:6px 12px;align-items:center;padding:10px;border:1px solid var(--line);border-radius:10px;background:var(--card2)}
.reel img,.reel .ph{width:56px;height:72px;object-fit:cover;border-radius:6px;background:#222;display:block}
.reel .cap{overflow:hidden;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow-wrap:anywhere;font-size:.92em}
.reel .meta{display:flex;flex-wrap:wrap;gap:6px;align-items:center;margin-top:4px}
.reel .acts{display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end}
@media(max-width:620px){.reel{grid-template-columns:56px minmax(0,1fr)}.reel .acts{grid-column:1/-1;justify-content:stretch}.reel .acts button{flex:1 1 0}}
.chips{display:flex;flex-wrap:wrap;gap:8px}
.chip{border:1px solid var(--line);border-radius:10px;padding:.4em .8em;background:var(--card2);font-size:.9em}.chip b{font-size:1.15em;margin-right:.3em}
.bar{height:6px;background:var(--line);border-radius:99px;overflow:hidden}.bar i{display:block;height:100%;width:0;background:var(--ac);transition:width .2s}
.cm{display:grid;gap:4px;padding:10px 12px;border:1px solid var(--line);border-radius:10px;background:var(--card2)}
.cm.pend{border-left:3px solid var(--warn)}.cm.done{opacity:.7}
.cm .t{overflow-wrap:anywhere}
.list{display:grid;gap:8px;margin:0;padding:0;list-style:none}
.act li{display:grid;grid-template-columns:auto 1fr;gap:.2rem .75rem;padding:.4rem 0;border-top:1px solid var(--line);overflow-wrap:anywhere}.act li:first-child{border-top:0}
.act .list{max-height:14rem;overflow-y:auto;overscroll-behavior:contain;padding-right:.4rem}
dialog{max-width:100vw;margin:auto;border:1px solid var(--line);border-radius:var(--r);background:var(--card);color:var(--tx);padding:0;width:min(680px,100vw);max-height:100dvh;overflow:auto}
dialog::backdrop{background:#000a}.f{display:grid;gap:12px;padding:clamp(14px,3vw,22px)}
@media(max-width:600px){dialog{width:100vw;height:100dvh;max-height:none;border-radius:0;border:0}.stack button{flex:1 1 100%}}
fieldset.box{border:1px solid var(--line);border-radius:8px;padding:12px;display:grid;gap:12px;margin:0;min-width:0}fieldset.box legend{padding:0 .4rem;color:var(--mut);font-size:.85em}
#login{max-width:420px;margin:12vh auto}
</style></head><body><main>
<section id="login" class="card"><h1>Respuestas automáticas</h1><p class="mut">Introduce tu clave de administración.</p>
<form id="lf" class="f" style="padding:0"><label>Clave<input type="password" id="key" autocomplete="current-password" required></label><button>Entrar</button><p id="lerr" class="err" role="alert"></p></form></section>

<div id="app" hidden class="app">
<header><h1>Respuestas automáticas</h1><div class="row"><span id="tok" class="badge"></span><button class="sec sm" id="reload">Actualizar</button><button class="sec sm" id="out">Salir</button></div></header>

<section class="card"><div class="head"><div><h2>Regla por defecto</h2><div class="mut small">Se aplica a los reels sin regla propia.</div></div><div class="row"><span id="defb" class="badge"></span><button id="defe" class="sm">Editar</button></div></div></section>

<section class="card">
<div class="head"><h2>Tus publicaciones</h2><span id="mcount" class="mut small"></span></div>
<div class="tools"><input type="search" id="q" placeholder="Buscar por texto o ID…" aria-label="Buscar publicaciones"><select id="flt" aria-label="Filtrar"><option value="all">Todas</option><option value="rule">Con regla propia</option><option value="sent">Con envíos</option></select></div>
<p id="merr" class="err"></p>
<div id="media" class="reels"></div>
<div class="row"><button id="more" class="sec">Cargar más</button><button id="all" class="sec">Cargar todas</button></div>
</section>

<section class="card">
<div class="head"><h2>Comentarios sin respuesta</h2></div>
<p class="mut small" style="margin:0">Compara los comentarios reales con los respondidos, incluidos los que Meta nunca notificó. Solo se puede responder dentro de los 7 días. También puedes revisar un reel concreto con su botón «Comentarios».</p>
<div class="tools" style="grid-template-columns:minmax(0,260px) auto;align-items:end">
<label>Contar solo desde<input type="datetime-local" id="since"></label>
<div class="row"><button id="scan">Revisar los reels cargados</button><button id="stop" class="sec" hidden>Parar</button></div></div>
<small class="mut">Los comentarios anteriores a esa fecha se ignoran (entonces respondía otra herramienta). Vacío = desde el primer envío del Worker.</small>
<div class="bar" id="bar" hidden><i></i></div>
<div id="scanst" class="mut small"></div>
<div id="chips" class="chips"></div>
<div id="missed" class="list"></div>
</section>

<section class="card act"><h2>Actividad reciente</h2><ul id="recent" class="list"></ul></section>
</div>

<dialog id="dlg"><form id="rf" class="f" method="dialog">
<h2 id="dt"></h2>
<label class="chk"><input type="checkbox" id="en"> Activa</label>
<label>Nombre (opcional)<input type="text" id="lab" maxlength="80"></label>
<label>Palabras clave<small>Separadas por comas. Basta con que el comentario contenga una.</small><input type="text" id="kw" placeholder="link, enlace"></label>
<label>Tipo de respuesta<small>Con botón: primero un mensaje con un botón y, al pulsarlo, otro con el enlace (como ManyChat). Directo: un solo mensaje con el enlace.</small><select id="mode"><option value="button">Con botón (como ManyChat)</option><option value="direct">Mensaje directo con el enlace</option></select></label>
<fieldset id="btnbox" class="box"><legend>Mensajes con botón</legend>
<label>1. Mensaje inicial<small>Se envía al comentar, con el botón debajo. Máx. 640 caracteres.</small><textarea id="intro" maxlength="640"></textarea></label>
<label>Texto del botón<small>Máx. 20 caracteres.</small><input type="text" id="bt" maxlength="20"></label>
<label>2. Mensaje con el enlace<small>Se envía cuando pulsan el botón. Máx. 640 caracteres.</small><textarea id="lt" maxlength="640"></textarea></label>
<label>Texto del botón de descarga<small>Máx. 20 caracteres.</small><input type="text" id="lbt" maxlength="20"></label>
<label>Enlace de descarga<input type="text" id="lu" inputmode="url" placeholder="https://"></label>
</fieldset>
<fieldset id="dirbox" class="box"><legend>Mensaje directo</legend>
<label>Mensaje privado<small>Un solo mensaje; incluye el enlace en el texto. Máx. 1000 caracteres.</small><textarea id="dm" maxlength="1000"></textarea></label>
</fieldset>
<label>Respuestas públicas<small>Una por línea; se rotan.</small><textarea id="pr"></textarea></label>
<label class="chk"><input type="checkbox" id="nopub"> No responder en público</label>
<p id="ferr" class="err" role="alert"></p>
<div class="row stack"><button type="submit">Guardar</button><button type="button" class="sec" id="cancel">Cancelar</button><button type="button" class="del" id="rm">Quitar regla</button></div>
</form></dialog>

<dialog id="cdlg"><div class="f">
<div class="head"><h2 id="ct" style="overflow-wrap:anywhere"></h2><button class="sec sm" id="cclose">Cerrar</button></div>
<div id="cst" class="mut small"></div><div id="clist" class="list"></div>
</div></dialog>
</main><script>
const E=i=>document.getElementById(i);
let key=sessionStorage.getItem('k')||'',S=null,cur=null,inh={},scanning=false,stopFlag=false;
const M={items:[],next:null,loading:false,err:null};
function h(t,a,...c){const e=document.createElement(t);for(const k in a||{})k==='class'?e.className=a[k]:k==='on'?Object.assign(e,a[k]):e.setAttribute(k,a[k]);for(const x of c.flat())if(x!=null)e.append(x);return e}
async function api(p,o={}){const r=await fetch(p,{...o,headers:{'X-Stats-Secret':key,'Content-Type':'application/json'}});if(r.status===401)throw new Error('401');if(!r.ok)throw new Error(await r.text());return r.json()}
const fmt=t=>new Date(t).toLocaleString();
const rule=id=>S.rules.find(r=>r.media_id===id);
const stat=id=>S.stats.find(s=>s.media_id===id)||{sent:0,clicks:0,failed:0};
async function load(){try{S=await api('/admin/api/state')}catch(e){if(e.message==='401'){sessionStorage.removeItem('k');key='';E('login').hidden=false;E('app').hidden=true;E('lerr').textContent='Clave incorrecta';return}throw e}
E('login').hidden=true;E('app').hidden=false;renderTop();if(!M.items.length&&!M.loading)await loadMedia();else renderMedia();renderRecent()}
function renderTop(){const d=rule('*');E('defb').textContent=d?(d.enabled?'Personalizada':'Desactivada'):'Integrada';E('defb').className='badge '+(d?(d.enabled?'on':'off'):'');
E('tok').textContent=S.token_refresh_error?'Token: error al renovar':S.token_refreshed_at?'Token renovado '+fmt(+S.token_refreshed_at):'Token sin renovar aún';E('tok').className='badge'+(S.token_refresh_error?' off':'')}
function renderRecent(){const l=E('recent');l.replaceChildren();if(!S.recent.length)l.append(h('li',{class:'mut'},'Sin actividad todavía.'));
for(const s of S.recent)l.append(h('li',null,h('span',{class:s.ok?'':'err'},s.ok?'✓':'✗'),h('span',null,fmt(s.sent_at)+' · reel '+s.media_id,s.error?h('div',{class:s.ok?'mut small':'err'},s.error):null)))}
async function loadMedia(){if(M.loading)return;M.loading=true;E('more').disabled=true;try{const r=await api('/admin/api/media'+(M.next?'?after='+encodeURIComponent(M.next):''));M.items.push(...r.media);M.next=r.next;M.err=r.error}catch(e){M.err=e.message}finally{M.loading=false}renderMedia()}
async function loadAll(){E('all').disabled=true;while(M.next&&M.items.length<400&&!M.err)await loadMedia();renderMedia()}
function matches(x){const q=E('q').value.trim().toLowerCase();const f=E('flt').value;if(q&&!((x.caption||'').toLowerCase().includes(q)||x.id.includes(q)))return false;if(f==='rule'&&!rule(x.id))return false;if(f==='sent'&&!stat(x.id).sent)return false;return true}
function renderMedia(){const box=E('media');box.replaceChildren();const items=M.items.filter(matches);
E('mcount').textContent=items.length===M.items.length?M.items.length+' cargadas':items.length+' de '+M.items.length+' cargadas';
E('merr').textContent=M.err?'No se pudieron cargar las publicaciones: '+M.err:'';
if(!items.length&&!M.loading)box.append(h('div',{class:'mut'},M.items.length?'Ninguna coincide con el filtro.':'No hay publicaciones.'));
for(const x of items){const st=stat(x.id),r=rule(x.id);
const b=r?(r.enabled?['Regla propia','badge on']:['Desactivado','badge off']):['Regla por defecto','badge'];
const img=x.thumbnail_url||x.media_url;
box.append(h('article',{class:'reel'},img?h('img',{src:img,alt:'',loading:'lazy'}):h('div',{class:'ph'}),
h('div',null,h('div',{class:'cap'},x.caption||'(sin texto)'),h('div',{class:'meta'},h('span',{class:b[1]},b[0]),h('span',{class:'badge'},(x.media_product_type||x.media_type||'').toLowerCase()),h('span',{class:'mut small'},st.sent+' enviados'+(st.clicks?' · '+st.clicks+' enlaces':'')+(st.failed?' · '+st.failed+' fallidos':'')))),
h('div',{class:'acts'},h('button',{class:'sm',on:{onclick:()=>edit(x.id,x.caption)}},r?'Editar regla':'Configurar'),h('button',{class:'sm sec',on:{onclick:()=>openComments(x)}},'Comentarios'))))}
for(const r of S.rules)if(r.media_id!=='*'&&!M.items.some(x=>x.id===r.media_id)&&!E('q').value&&E('flt').value!=='sent')box.append(h('article',{class:'reel'},h('div',{class:'ph'}),h('div',null,h('div',{class:'cap'},r.label||('Reel '+r.media_id)),h('div',{class:'meta'},h('span',{class:'badge'},'Fuera de las cargadas'))),h('div',{class:'acts'},h('button',{class:'sm',on:{onclick:()=>edit(r.media_id)}},'Editar regla'))));
E('more').hidden=!M.next;E('all').hidden=!M.next;E('more').disabled=false;E('all').disabled=false}
E('q').oninput=renderMedia;E('flt').onchange=renderMedia;E('more').onclick=loadMedia;E('all').onclick=loadAll;

/* editor de reglas */
const FIELDS=[['intro','intro_text'],['bt','button_text'],['lt','link_text'],['lbt','link_button_text'],['lu','link_url'],['dm','dm_text'],['kw','keywords']];
function inherited(id,key){const base=key==='keywords'?'link':S.defaults[key];if(id==='*')return base;const d=rule('*');return (d&&d[key])||base}
function vis(){const b=E('mode').value==='button';E('btnbox').hidden=!b;E('dirbox').hidden=b}
function edit(id,cap){cur=id;const r=rule(id);E('dt').textContent=id==='*'?'Regla por defecto':'Regla del reel';E('en').checked=r?r.enabled:true;E('lab').value=r?.label||(id==='*'?'':(cap||'').slice(0,80));
inh={};for(const [el,key] of FIELDS){inh[key]=inherited(id,key);E(el).value=r?.[key]||inh[key]}
const dm=id==='*'?S.defaults.mode:(rule('*')?.mode||S.defaults.mode);inh.mode=dm;E('mode').value=r?.mode||dm;
const pr=r?.public_replies;const ipr=id==='*'?S.defaults.public_replies:(rule('*')?.public_replies||S.defaults.public_replies);inh.pr=ipr;
E('pr').value=(Array.isArray(pr)&&pr.length?pr:Array.isArray(pr)?[]:ipr).join('\\n');E('nopub').checked=Array.isArray(pr)&&pr.length===0;E('pr').disabled=E('nopub').checked;vis();E('rm').hidden=!r;E('ferr').textContent='';E('dlg').showModal()}
E('mode').onchange=vis;E('nopub').onchange=()=>{E('pr').disabled=E('nopub').checked};
E('defe').onclick=()=>edit('*');E('cancel').onclick=()=>E('dlg').close();
E('rf').onsubmit=async e=>{e.preventDefault();const body={enabled:E('en').checked,label:E('lab').value};
for(const [el,key] of FIELDS){const v=E(el).value.trim();body[key]=(v===''||v===inh[key])?null:v}
body.mode=E('mode').value===inh.mode?null:E('mode').value;
const lines=E('pr').value.split('\\n').map(x=>x.trim()).filter(Boolean);
body.public_replies=E('nopub').checked?[]:(lines.join('\\n')===inh.pr.join('\\n')?null:lines.length?lines:null);
try{await api('/admin/api/rules/'+encodeURIComponent(cur),{method:'PUT',body:JSON.stringify(body)});E('dlg').close();await load()}catch(x){E('ferr').textContent=x.message}};
E('rm').onclick=async()=>{if(!confirm('¿Quitar esta regla?'))return;await api('/admin/api/rules/'+encodeURIComponent(cur),{method:'DELETE'});E('dlg').close();await load()};

/* comentarios */
function commentItem(c,mediaId,withReel){
const pend=c.status==='none'||c.status==='failed';
const label={ok:['Respondido','badge ok'],external:['Respondido por otra herramienta','badge warn'],failed:['Falló el envío','badge bad'],none:['Sin respuesta','badge bad']}[c.status];
const chip=h('span',{class:label[1]},c.old&&pend?'Anterior a la fecha de corte':label[0]);
const row=h('div',{class:'cm '+(pend&&!c.old?'pend':'done')},h('div',{class:'row'},h('b',null,'@'+c.username),h('span',{class:'mut small'},fmt(c.timestamp)+(withReel?' · reel '+mediaId:'')),chip),h('div',{class:'t'},c.text));
if(pend){const bt=h('button',{class:'sm',on:{onclick:async()=>{if(!confirm('¿Responder a @'+c.username+'? Si otra herramienta ya le escribió, recibirá un segundo mensaje.'))return;bt.disabled=true;bt.textContent='Enviando…';try{const r=await api('/admin/api/missed/reply',{method:'POST',body:JSON.stringify({comment_id:c.id,media_id:mediaId})});bt.textContent=r.status==='ok'?'Enviado ✓':'Falló';chip.textContent=r.status==='ok'?'Respondido':'Falló el envío';chip.className=r.status==='ok'?'badge ok':'badge bad'}catch(e){bt.textContent='Error';chip.textContent=e.message;bt.disabled=false}}}},'Responder ahora');if(c.expired){bt.disabled=true;bt.textContent='Caducado (más de 7 días)'}row.append(h('div',{class:'row'},bt))}
return row}
async function openComments(x){E('ct').textContent=(x.caption||('Reel '+x.id)).slice(0,90);E('cst').textContent='Cargando comentarios…';E('clist').replaceChildren();E('cdlg').showModal();
try{const r=await api('/admin/api/missed?media_id='+x.id);if(r.error){E('cst').textContent='No se pudieron leer los comentarios: '+r.error;return}
const sorted=[...r.comments].sort((a,b)=>(a.status==='ok'||a.status==='external')-(b.status==='ok'||b.status==='external'));
const pend=r.comments.filter(c=>(c.status==='none'||c.status==='failed')&&!c.old).length;
const st=r.stats?' · Instagram devolvió '+r.stats.total+' comentarios ('+r.stats.own+' tuyos, '+r.stats.nomatch+' sin la palabra clave'+(r.stats.hasMore?', hay más sin leer':'')+')':'';
E('cst').textContent=(r.comments.length?r.comments.length+' con la palabra clave · '+pend+' pendientes':'Ningún comentario con la palabra clave en este reel.')+st;
for(const c of sorted)E('clist').append(commentItem(c,x.id,false));
if(r.stats&&r.stats.others.length){E('clist').append(h('div',{class:'mut small'},'Descartados (sin la palabra clave o tuyos):'));for(const o of r.stats.others)E('clist').append(h('div',{class:'cm done'},h('b',null,'@'+o.username),h('div',{class:'t'},o.text)))}}catch(e){E('cst').textContent=e.message}}
E('cclose').onclick=()=>E('cdlg').close();

/* revisión global */
function toLocal(ms){if(!ms)return '';const d=new Date(ms);d.setMinutes(d.getMinutes()-d.getTimezoneOffset());return d.toISOString().slice(0,16)}
E('since').onchange=async()=>{const v=E('since').value;await api('/admin/api/settings',{method:'POST',body:JSON.stringify({since:v?new Date(v).getTime():null})})};
E('stop').onclick=()=>{stopFlag=true};
async function scan(){if(scanning)return;scanning=true;stopFlag=false;E('scan').disabled=true;E('stop').hidden=false;E('bar').hidden=false;
const out=[];let done=0,errs=0,since=0;const ids=M.items.map(x=>x.id);const fill=()=>{E('bar').firstChild.style.width=(ids.length?100*done/ids.length:0)+'%';E('scanst').textContent='Revisando '+done+' de '+ids.length+' reels…'};fill();
let i=0;async function worker(){while(i<ids.length&&!stopFlag){const id=ids[i++];try{const r=await api('/admin/api/missed?media_id='+id);since=r.since;if(r.error)errs++;for(const c of r.comments)out.push({...c,media:id})}catch(e){errs++}done++;fill()}}
await Promise.all([worker(),worker(),worker(),worker()]);
scanning=false;E('scan').disabled=false;E('stop').hidden=true;E('bar').hidden=true;
if(since&&!E('since').value)E('since').value=toLocal(since);
const mine=out.filter(c=>!c.old),hid=out.length-mine.length;const pend=mine.filter(c=>c.status==='none'||c.status==='failed');const ext=mine.filter(c=>c.status==='external').length,ok=mine.filter(c=>c.status==='ok').length;
E('scanst').textContent=(stopFlag?'Parado. ':'')+done+' de '+ids.length+' reels revisados'+(errs?' · '+errs+' con error al leer':'')+(M.next?' · hay más reels sin cargar (usa «Cargar todas»)':'');
const chips=E('chips');chips.replaceChildren();
for(const [n,t] of [[pend.length,'pendientes'],[ok,'respondidos'],[ext,'por otra herramienta'],[hid,'anteriores a la fecha']])chips.append(h('div',{class:'chip'},h('b',null,String(n)),t));
const l=E('missed');l.replaceChildren();if(!pend.length)l.append(h('div',{class:'mut'},out.length?'✓ No hay comentarios pendientes desde la fecha de corte.':'No hay comentarios con la palabra clave.'));
const show=n=>{for(const c of pend.slice(l.querySelectorAll('.cm').length,n))l.append(commentItem(c,c.media,true));const mb=E('moreMissed');if(mb)mb.remove();if(pend.length>n){const b=h('button',{class:'sec',id:'moreMissed',on:{onclick:()=>show(n+50)}},'Mostrar más ('+(pend.length-n)+' restantes)');l.after(b)}};show(50)}
E('scan').onclick=scan;
E('lf').onsubmit=async e=>{e.preventDefault();key=E('key').value;sessionStorage.setItem('k',key);E('lerr').textContent='';try{await load()}catch(x){E('lerr').textContent=x.message}};
E('reload').onclick=async()=>{M.items=[];M.next=null;await load()};E('out').onclick=()=>{sessionStorage.removeItem('k');location.reload()};
if(key)load().catch(x=>{E('lerr').textContent=x.message});
</script></body></html>`;
