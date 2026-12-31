'use strict';

// The palette, the single-key shortcuts and the help list all read this registry.
// `run` is always called inside exclusive(), like a click on the matching button.
const pageKeys={today:'g t',inbox:'g i',wait:'g w',forecast:'g f'};
function paletteCommands() {
  const list=[], shut=closed();
  const add=(group,id,title,run,{hint='',keys=''}={})=>list.push({id,group,title,hint,keys,run});
  for(const id of navGroups.flatMap(([,ids])=>ids)) {
    add('ページ','page-'+id,pages[id],()=>act('page',id),{keys:pageKeys[id]});
  }
  add('操作','new','新規登録',()=>act('new'));
  add('操作','line','今日の入力欄で登録',enterLine,{keys:'n'});
  add('操作','new-wait','相手待ちを登録',()=>act('new-wait',''));
  if(!shut) {
    add('操作','preview-day','仮計画を見る',()=>act('preview-day'));
    if(data.brief.plan_changed) add('操作','plan','変更後の計画を確認',()=>act('plan',data.date));
    else if(!data.day?.plan_confirmed_at) add('操作','plan','計画を確定',()=>act('plan',data.date));
  }
  if(closable()) add('操作','closure','終業前の確認',()=>act('closure',data.date));
  add('操作','replan','時間配分を見直す',()=>act('replan'));
  add('操作','calendar','勤務枠と予定を確認',()=>act('calendar',data.date));
  add('操作','refresh','最新の状態に更新',()=>act('refresh'));
  add('操作','help','キーボード操作の一覧',keysHelp,{keys:'?'});
  for(const t of data.tasks.filter(isOpen)) {
    // Same conditions as the buttons on the row in taskItem.
    const ready=!shut&&!isBlocked(t)&&!data.capacity.dependency_notes[t.id]&&!data.brief.jobs[t.id];
    const startable=ready&&t.state==='planned'&&data.capacity.calendar_status!=='off'&&
      !data.resumes.items.some(r=>r.id===t.id);
    const addTask=(action,label)=>{
      const id=action+'-'+t.id;
      add('今日の仕事',id,`「${t.title}」${label}`,()=>onToday(id,()=>act(action,t.id)),{hint:taskMeta(t)});
    };
    if(startable) addTask('start','を開始');
    if(ready) addTask('done','を完了');
    addTask('edit-task','の操作');
  }
  // Work outside today is changed on its own page, so these only lead there.
  const addRow=(group,x,at,hint)=>add(group,'row-'+x.id,`「${x.title}」を表示`,()=>showRow(at,x.id),{hint});
  for(const c of active()) add('相手待ち','promise-'+c.id,`「${c.request}」の確認`,()=>act('promise',c.id),{hint:c.counterparty});
  for(const c of data.candidates) addRow('受信箱の候補',c,'inbox','');
  for(const t of data.backlog) addRow('未計画の仕事',t,'inbox',taskMeta(t));
  const listed=new Set([...data.tasks,...data.backlog].map(t=>t.id));
  for(const t of data.portfolio.tasks) {
    if(isOpen(t)&&!listed.has(t.id)) addRow('ほかの日の仕事',t,'forecast',forecastDayLabel(t.plan_date));
  }
  return list;
}
async function showRow(at,id) {
  await showPage(at);
  const row=[...document.querySelectorAll('#body [data-row]')].find(x=>x.dataset.row===id);
  if(!row) throw Error('仕事の状態が変わりました。一覧を確認してください。');
  const fold=row.closest('details');
  if(fold) fold.open=true;
  row.focus({preventScroll:true});
  row.scrollIntoView({block:'center'});
}
async function onToday(id,run) {
  if(page!=='today') {
    await showPage('today');
    if(!paletteCommands().some(c=>c.id===id)) throw Error('仕事の状態が変わりました。一覧を確認してください。');
  }
  return run();
}
async function enterLine() {
  if(page!=='today') await act('page','today');
  if(!$('today-line')) return act('new');
  focusLine();
  $('today-line').scrollIntoView({block:'nearest'});
}
const keyCaps = keys => keys.split(' ').map(k=>`<kbd>${e(k.length>1?k:k.toUpperCase())}</kbd>`).join('');
function keysHelp() {
  const rows=[['Ctrl K','検索・操作を開く'],...paletteCommands().filter(c=>c.keys)
    .map(c=>[c.keys,c.group==='ページ'?c.title+'へ移動':c.title])];
  dialog('キーボード操作',`<dl class="key-list">${rows.map(([keys,text])=>
    `<div><dt>${e(text)}</dt><dd>${keyCaps(keys)}</dd></div>`).join('')}</dl>
    <p class="muted">2つ並んだ英字は続けて押します。文字の入力中は動きません。</p>`,'',null);
}

const palette=$('palette'), paletteInput=$('palette-input'), paletteList=$('palette-list');
const paletteLimit=40;
const foldText = text => text.normalize('NFKC').toLowerCase();
let paletteFound=[], paletteAt=0, paletteOpener=null, paletteClickAt=-Infinity;
function renderPalette() {
  const query=foldText(paletteInput.value.trim());
  const all=paletteCommands().filter(c=>foldText(c.title+' '+c.hint).includes(query));
  paletteFound=all.slice(0,paletteLimit);
  paletteList.innerHTML=[...new Set(paletteFound.map(c=>c.group))].map((group,n)=>
    `<div role="group" aria-labelledby="palette-group-${n}"><small id="palette-group-${n}">${group}</small>
      ${paletteFound.map((c,i)=>c.group!==group?'':`<div role="option" id="palette-option-${i}" data-at="${i}">
        <span>${e(c.title)}</span>${c.hint?`<small>${e(c.hint)}</small>`:''}${c.keys?`<span class="key-caps">${keyCaps(c.keys)}</span>`:''}</div>`).join('')}</div>`).join('');
  $('palette-note').textContent=!all.length?'一致する操作はありません。':
    all.length>paletteLimit?`ほか ${all.length-paletteLimit}件。文字を入力して絞り込めます。`:'';
  markOption(0);
}
function markOption(at) {
  paletteAt=at;
  paletteList.querySelectorAll('[role=option]').forEach((o,i)=>o.setAttribute('aria-selected',i===at));
  if(paletteFound.length) paletteInput.setAttribute('aria-activedescendant','palette-option-'+at);
  else paletteInput.removeAttribute('aria-activedescendant');
}
function moveOption(step) {
  const count=paletteFound.length;
  if(!count) return;
  markOption((paletteAt+step+count)%count);
  // The first option scrolls its group heading into view as well.
  if(paletteAt===0) paletteList.scrollTop=0;
  else $('palette-option-'+paletteAt).scrollIntoView({block:'nearest'});
}
function openPalette() {
  if(!data||document.querySelector('dialog[open]')) return;
  paletteOpener=document.activeElement;
  paletteInput.value='';
  palette.showModal();
  renderPalette();
  paletteList.scrollTop=0;
  paletteInput.focus();
}
function runOption(at) {
  const id=paletteFound[at]?.id;
  if(!id||busy) return;
  // The page can refresh itself while the palette is open.
  const command=paletteCommands().find(c=>c.id===id);
  if(!command) return renderPalette();
  palette.close();
  exclusive(command.run);
}
palette.addEventListener('close',()=>{
  // This event comes a frame late. By then the palette may be open again, and the opener belongs to that opening.
  if(palette.open) return;
  // The browser returns focus itself unless a refresh has replaced the element.
  const old=paletteOpener;
  paletteOpener=null;
  if(!old||old.isConnected||document.querySelector('dialog[open]')) return;
  const same=old.id?$(old.id):[...document.querySelectorAll('button[data-do]')]
    .find(b=>b.dataset.do===old.dataset.do&&b.dataset.id===old.dataset.id);
  // A command may already have moved focus.
  const now=document.activeElement;
  if(now===document.body||palette.contains(now)) same?.focus({preventScroll:true});
});
palette.addEventListener('keydown',event=>{
  if(event.isComposing||event.keyCode===229) return;
  const step={ArrowDown:1,ArrowUp:-1}[event.key];
  if(!step&&event.key!=='Enter') return;
  event.preventDefault();
  if(step) moveOption(step);
  else if(!event.repeat) runOption(paletteAt);
});
paletteInput.addEventListener('input',()=>{
  renderPalette();
  paletteList.scrollTop=0;
});
paletteList.addEventListener('mousedown',event=>event.preventDefault());
paletteList.addEventListener('mousemove',event=>{
  const option=event.target.closest('[role=option]');
  if(option&&Number(option.dataset.at)!==paletteAt) markOption(Number(option.dataset.at));
});
palette.addEventListener('click',event=>{
  if(event.target===palette) return palette.close();
  const option=event.target.closest('[role=option]');
  if(!option) return;
  paletteClickAt=event.timeStamp;
  runOption(Number(option.dataset.at));
});
// The second half of a double click must not press what the palette was covering.
for(const type of ['mousedown','click']) document.addEventListener(type,event=>{
  if(event.detail<2||event.timeStamp-paletteClickAt>600) return;
  event.preventDefault();
  event.stopPropagation();
},true);
$('palette-open').addEventListener('click',openPalette);
window.addEventListener('popstate',()=>palette.close());

let goPressedAt=-Infinity;
document.addEventListener('keydown',event=>{
  if(event.isComposing||event.keyCode===229) return;
  const key=event.key.toLowerCase();
  if((event.ctrlKey||event.metaKey)&&!event.altKey&&!event.shiftKey&&key==='k') {
    event.preventDefault();
    if(event.repeat) return;
    return palette.open?palette.close():openPalette();
  }
  // A held Enter that ran a command must not go on to press the button that regains focus.
  if(event.repeat&&key==='enter'&&event.target.closest('button')) event.preventDefault();
  if(event.ctrlKey||event.metaKey||event.altKey||event.repeat||key==='shift'||!data||busy||
    event.target.isContentEditable||event.target.closest('input,textarea,select')||document.querySelector('dialog[open]')) return;
  const afterGo=event.timeStamp-goPressedAt<1000;
  goPressedAt=key==='g'?event.timeStamp:-Infinity;
  const all=paletteCommands().filter(c=>c.keys);
  const command=afterGo&&all.find(c=>c.keys==='g '+key)||all.find(c=>c.keys===key);
  if(!command) return;
  event.preventDefault();
  exclusive(command.run);
});
