
const invoke=window.__TAURI__.core.invoke;
const $=id=>document.getElementById(id);
function setStatus(t){$('status').textContent=t||''}
function show(r){const out=[r.stdout,r.stderr].filter(Boolean).join('\n');$('output').textContent=out||('退出码 exit code: '+r.exit_code);setStatus('完成，退出码 '+r.exit_code+(r.exit_code===0?' ✅':'（非 0 请看下方说明）'))}
async function run(args){setStatus('运行中…');try{const r=await invoke('run_cli',{args});show(r);return r}catch(e){setStatus('出错：'+e);$('output').textContent=String(e);return null}}
let lang='zh';$('langBtn').onclick=()=>{lang=lang==='zh'?'en':'zh';document.documentElement.lang=lang==='zh'?'zh-CN':'en';document.querySelectorAll('[data-en]').forEach(el=>{if(!el.dataset.zh)el.dataset.zh=el.textContent;el.textContent=lang==='zh'?el.dataset.zh:el.dataset.en});$('langBtn').textContent=lang==='zh'?'English':'中文'};
if(window.__TAURI__.event){window.__TAURI__.event.listen("ingestvet"+'://drag-state',e=>{const z=$('dropZone');if(z)z.classList.toggle('over',!!e.payload)});window.__TAURI__.event.listen("ingestvet"+'://file-dropped',e=>{if(window.onDrop)window.onDrop(e.payload)})}

let chosen=null;
function choose(p){chosen=p;$('chosen').textContent=p}
window.onDrop=paths=>choose(paths[0]);
$('pickBtn').onclick=async()=>{const p=await invoke('pick_file',{title:'选要打包体检的文件',extensions:['xlsx','csv','tsv','psv','db','sqlite','sqlite3','json','jsonl','ndjson','txt','md','log','pdf']});if(p)choose(p)};
$('checkBtn').onclick=()=>{if(!chosen)return setStatus('先拖一个文件进来，或点选文件');run(['check',chosen,'--lang',lang])};
$('packBtn').onclick=()=>{if(!chosen)return setStatus('先拖一个文件进来，或点选文件');
 const out=chosen+'.ingestvet-bundle';const args=['pack',chosen,'--out',out,'--lang',lang];
 if($('includeHidden').checked)args.push('--include-hidden');if($('force').checked)args.push('--force');
 run(args).then(r=>{if(r)setStatus('打包目录：'+out+'（退出码 '+r.exit_code+'）')})};
