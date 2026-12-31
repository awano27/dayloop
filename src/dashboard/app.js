'use strict';
const $ = id => document.getElementById(id);
const key = location.hash.slice(1) || sessionStorage.getItem('session');
if (key) sessionStorage.setItem('session', key);
const escapeHTML = x => String(x ?? '').replace(/[&<>"']/g, c =>
  ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const e = escapeHTML;
const paths = {
  rules: 'M4 5h7l3 3h6v12H4zM8 12h8M8 16h5',
  today: 'M4 5h16v16H4z M4 10h16M8 3v4m8-4v4M8 15l3 3 5-5',
  forecast: 'M3 20h18M5 16l5-6 4 3 6-9m-6 0h6v6',
  report: 'M5 3h10l4 4v14H5zM14 3v5h5M9 12h6M9 16h4',
  decisions: 'M4 4v5h5M4 9a9 9 0 1 1 0 7M12 7v5l3 2',
  jobs: 'M12 3v4M9 3h6M5 7h14v13H5zM2 12v4m20-4v4M9 12v1m6-1v1m-6 4h6',
  inbox: 'M3 13l4-9h10l4 9v7H3z M3 13h5l2 3h4l2-3h5',
  wait: 'M12 3a9 9 0 1 0 0 18 9 9 0 1 0 0-18M12 7v5l4 2',
  retro: 'M4 20h16M6 16v-5m6 5V4m6 12V8',
  settings: 'M3 7h5m4 0h9M3 17h9m4 0h5M8 4h4v6H8zM12 14h4v6h-4z',
  refresh: 'M20 10A8 8 0 1 0 19 16M20 4v6h-6',
  check: 'M6 12.5l4 4 8-9',
};
const icon = name => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${paths[name]}"/></svg>`;
const btn = (action, text, id='', kind='') => `<button type="button" data-do="${e(action)}" data-id="${e(id)}" class="${kind}">${e(text)}</button>`;
const badge = (text, warn=false) => `<span class="badge${warn?' warn':''}">${e(text)}</span>`;
const empty = message => `<div class="empty">${e(message)}</div>`;
const pages = {today:'今日',inbox:'受信箱',wait:'相手待ち',forecast:'見通し',report:'報告',retro:'振り返り',decisions:'判断履歴',jobs:'AI依頼',rules:'学習履歴',settings:'設定'};
const states = {done:'完了',not_done:'未完了',waiting:'相手待ち継続',carried:'持ち越し',planned:'予定',in_progress:'進行中',dropped:'取り下げ',backlog:'未計画'};
const isOpen = t => ['planned','in_progress'].includes(t.state);
const isActive = c => ['waiting','replied'].includes(c.status);
const fmt = iso => new Date(iso).toLocaleString('ja-JP',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',hour12:false});
const dayGap = date => Math.round((new Date(date+'T12:00:00')-new Date(data.date+'T12:00:00'))/86400000);
function dueText(date) {
  const gap=dayGap(date);
  if(gap<0) return `期限超過 ${shortDay(date)}`;
  return gap===0?'本日期限':gap===1?'明日期限':`期限 ${shortDay(date)}`;
}
const dateLabel = date => new Date(date+'T12:00:00').toLocaleDateString('ja-JP',{year:'numeric',month:'long',day:'numeric',weekday:'short'});
const localInput = date => new Date(date.getTime()-date.getTimezoneOffset()*60000).toISOString().slice(0,16);
const newId = () => crypto.randomUUID();
const navGroups = [['毎日',['today','inbox','wait','forecast']],['記録',['report','retro','decisions']],['AI・設定',['jobs','rules','settings']]];
const isPage = id => Object.hasOwn(pages,id);
let data, page=isPage(history.state?.page)?history.state.page:'today', busy=false, refreshing=false, toastTimer, submitDialog, reviewDate;
let opener, pressed, dialogBack, afterCloseFocus;
const controlOf = el => ({data:{...el?.dataset},text:el?.textContent});
history.replaceState({page},'','/');
function goTo(id) {
  if(id!==page) history.pushState({page:id},'','/');
  page=id;
}
window.addEventListener('popstate',event=>{
  const id=isPage(event.state?.page)?event.state.page:'today';
  if($('editor').open) {
    history.pushState({page},'','/');
    return cancelDialog();
  }
  page=id;
  showPage(id).catch(issue);
});
async function showPage(id) {
  registration=null; latestReply=null;
  releaseRows();
  goTo(id);
  await refresh();
  window.scrollTo(0,0);
}
// Text the user typed into this dialog. Entry forms keep their own drafts.
let typedFields=new Set(), discardWarned=false;
const unsavedText = () => [...typedFields].some(f=>f.isConnected&&f.value.trim());
function cancelDialog() {
  if(busy) return;
  const kept=entryFrame||dialogBack?.keepsInput;
  if(!kept&&unsavedText()&&!discardWarned) {
    discardWarned=true;
    $('warning').textContent='入力した内容はまだ保存されていません。破棄する場合は、もう一度閉じてください。';
    $('warning').scrollIntoView({block:'nearest'});
    return;
  }
  if(dialogBack) return exclusive(dialogBack);
  $('editor').close();
}
$('editor').addEventListener('cancel',event=>{ event.preventDefault(); cancelDialog(); });
$('editor').addEventListener('close',()=>{
  if($('editor').open) return;
  dialogBack=null;
  const target=afterCloseFocus;
  afterCloseFocus=null;
  if(target?.isConnected) {
    target.focus({preventScroll:true});
    target.scrollIntoView({block:'nearest'});
    return;
  }
  // This event comes a frame late. Focus that has already gone somewhere else stays there.
  const now=document.activeElement;
  if(now!==document.body&&!$('editor').contains(now)) return;
  const controls=[...document.querySelectorAll('button[data-do]')].filter(b=>!b.closest('dialog'));
  // The time strip repeats actions that rows and panels also offer, so the same data set wins over the same action.
  const {data:was,text}=opener||controlOf(), keys=Object.keys(was);
  const twin=b=>Object.keys(b.dataset).length===keys.length&&keys.every(key=>b.dataset[key]===was[key]);
  const alike=b=>b.dataset.do===was.do&&b.dataset.id===was.id;
  const prior=controls.find(b=>twin(b)&&b.textContent===text)||controls.find(twin)||controls.find(b=>alike(b)&&!b.closest('.timeline'))||controls.find(alike);
  (prior||document.querySelector('nav [aria-current]'))?.focus({preventScroll:true});
});
const active = () => data.commitments.filter(isActive).sort((a,b)=>new Date(a.next_check)-new Date(b.next_check));
const planningNow = () => new Date(data.demo?data.planning_at:data.now);
const isDue = c => c.next_check && new Date(c.next_check) <= planningNow();
const due = () => active().filter(isDue);
const isBlocked = t => data.blocked_task_ids.includes(t.id);
const closed = () => !!data.day?.closed_at;
const task = id => [...data.tasks,...data.backlog,...data.portfolio.tasks].find(t=>t.id===id);
const promise = id => data.commitments.find(c=>c.id===id);
const recent = () => Object.values(Object.fromEntries(data.source_sync.map(r=>[r.source,r])));
const errorText = msg => ({carry_blocked:'持ち越し上限です。分割・期限変更・取り下げを選んでください。'}[msg] || msg);
async function api(action,args={}) {
  const res=await fetch('/api',{method:'POST',cache:'no-store',credentials:'omit',
    headers:{'Content-Type':'application/json','X-Dayloop-Key':key},body:JSON.stringify({action,args})});
  if(res.status===403) throw Error('セッションが無効です。Dayloopを開き直してください。');
  const obj=await res.json();
  if(!res.ok || obj.error) throw Error(errorText(obj.error || '処理に失敗しました'));
  return obj;
}
// No reply came, or it came cut off. Whether the server handled the request is not known.
const unanswered = err => err instanceof TypeError||err instanceof SyntaxError;
function notify(text,error=false,undo='') {
  $('status').innerHTML=`<span>${e(text)}</span>${undo}`; $('status').className=error?'error':'';
  $('status').hidden=false;
  toastTime=error||undo?9000:3600;
  hideToastLater();
}
let toastTime;
function hideToastLater() {
  clearTimeout(toastTimer);
  toastTimer=setTimeout(()=>{
    if($('status').matches(':hover,:focus-within')) return hideToastLater();
    toastTimer=0;
    showOutdated();
  },toastTime);
}
// Why the page cannot bring the day up to date, or '' while reading the day works.
// The notice for it stays, and comes back after any other notice, until a read works again.
let outdated='';
function setOutdated(why) {
  if(why===outdated) return;
  outdated=why;
  showOutdated();
}
function showOutdated() {
  if(toastTimer) return;
  $('status').hidden=!outdated;
  if(outdated) { $('status').innerHTML=`<span>${e(outdated)}</span>`; $('status').className='error'; }
}
function dialog(title,fields,accept,callback,back=null) {
  entryFrame=null;
  typedFields=new Set(); discardWarned=false;
  dialogBack=back;
  $('dialog-title').textContent=title;
  $('fields').innerHTML=fields; $('warning').textContent='';
  $('submit').textContent=accept; $('submit').hidden=!accept;
  delete $('submit').dataset.disabled;
  $('submit').disabled=busy;
  submitDialog=callback;
  if(!$('editor').open) {
    // A refresh on the way here can have replaced the button that was pressed.
    const from=document.activeElement;
    opener=from&&from!==document.body?controlOf(from):pressed;
    $('editor').showModal();
  }
  $('editor').scrollTop=0;
  const initial=$('fields').querySelector('[data-initial-focus]')||
    $('fields').querySelector('input:not([type=checkbox]),textarea,select');
  initial?.focus({preventScroll:true});
}
function ask(title,text,ok,callback) {
  dialog(title,`<p>${e(text)}</p>`,ok,callback);
}
function issue(err) {
  if($('editor').open) {
    $('warning').textContent=err.message;
    $('warning').scrollIntoView({block:'nearest'});
  }
  else notify(err.message,true);
}
async function exclusive(fn,from=document.activeElement) {
  if (busy) return;
  if(!$('editor').open) pressed=controlOf(from);
  busy=true; document.body.setAttribute('aria-busy','true'); $('submit').disabled=true;
  try { await fn(); } catch(err) { issue(err); }
  finally {
    busy=false;
    document.body.removeAttribute('aria-busy');
    if($('submit')) $('submit').disabled=$('submit').dataset.disabled==='true';
  }
}
$('form').addEventListener('input',event=>{
  $('warning').textContent='';
  discardWarned=false;
  if(event.target.matches('textarea:not([data-kept]),input:not([type]),input[type=text]')) typedFields.add(event.target);
});
let composingField=null;
$('form').addEventListener('compositionstart',event=>{composingField=event.target;});
$('form').addEventListener('compositionend',()=>{composingField=null;});
$('form').addEventListener('focusout',()=>{composingField=null;});
$('form').addEventListener('keydown',event=>{
  if(event.key==='Enter'&&(event.repeat||event.isComposing||event.keyCode===229||event.target===composingField)) event.preventDefault();
});
$('submit').addEventListener('click',event=>{if(event.detail>1) event.preventDefault();});
$('form').addEventListener('submit',event=>{
  event.preventDefault();
  if(submitDialog) exclusive(()=>submitDialog(Object.fromEntries(new FormData($('form')))));
});
async function change(action,args,message,onSaved,undo='') {
  let result;
  try { result=await api(action,args); }
  catch(err) {
    if(action!=='undo_entry'&&args.op_id?.startsWith('entry-')) {
      if(unanswered(err)) {
        throw Object.assign(Error('保存結果を確認できません。別の入力に切り替えず、同じ内容でもう一度登録してください。重複して登録されません。'),{unknown:true});
      }
      if(err.message.startsWith('同じ操作ID')) {
        throw Error('変更前の内容で登録済みです。入力を破棄して画面を更新し、一覧の「操作」から直してください。');
      }
    }
    throw err;
  }
  registration=null;
  latestReply=null;
  onSaved?.(result);
  try { await refresh(); }
  catch(err) {
    $('editor').close();
    throw Error(message+'。画面の更新に失敗しました。再登録せず更新してください。');
  }
  if(registration) {
    if($('editor').open) afterCloseFocus=$('registration-result');
    else $('registration-result')?.focus();
  }
  if(latestReply) afterCloseFocus=$('reply-result');
  $('editor').close();
  notify(result.journal_warning || message, !!result.journal_warning, undo);
  return result;
}
let serial=0, drawn=false;
async function refresh(auto=false) {
  const n=++serial, action=auto?'snapshot':'refresh';
  let result;
  try {
    // Reading the day changes nothing on the server, so a read that got no answer is sent once more.
    // Windows now and then refuses a connection that the browser opens, and that request never leaves the browser.
    result=await api(action).catch(err=>unanswered(err)?api(action):Promise.reject(err));
  } catch(err) {
    // The newest read decides what the page says about itself.
    if(n===serial) setOutdated(unanswered(err)?'接続が終了しました。Dayloopを開き直してください。':err.message);
    if(auto) return;
    throw err;
  }
  if(n!==serial) return;
  setOutdated('');
  if(auto && (busy || $('editor').open)) return;
  data=result;
  if(registration?.commitment&&!active().some(c=>c.id===registration.commitment.id)) registration=null;
  $('date').textContent=dateLabel(data.date);
  $('heading').textContent=page==='today'?'今日の仕事':pages[page];
  const counts={inbox:data.candidates.length,wait:due().length+updates().length,
    jobs:Object.values(data.brief.jobs).filter(j=>jobForReview(j)||['returned','failed'].includes(j.state)).length};
  const navHTML=navGroups.map(([name,ids])=>`<div role="group" aria-label="${name}"><small aria-hidden="true">${name}</small>${ids.map(k=>
    `<button data-do="page" data-id="${k}" ${page===k?'aria-current="page"':''}>${icon(k)}${pages[k]}${counts[k]?`<b>${counts[k]}</b>`:''}</button>`).join('')}</div>`).join('');
  $('connection').innerHTML=`<span class="dot"></span>${data.demo?'デモモード':data.privacy.ai_endpoint?'AI 支援あり':data.privacy.sources.length?'業務連携あり':'ローカルのみ'}`;
  document.title=`${pages[page]} — Dayloop`;
  let body;
  if(page==='retro') {
    const date=reviewDate||data.date;
    const week=await api('retro_week',{date});
    const insights=await insightsPanel(week.to<data.date?week.to:data.date);
    body=retroPage(week,insights);
  }
  else if(page==='forecast') body=await forecastPage();
  else if(page==='report') body=await reportPage();
  else if(page==='decisions') body=await decisionsPage();
  else if(page==='jobs') body=await jobsPage();
  else if(page==='rules') body=rulesPage(await api('learned_rules'));
  else if(page==='settings') body=settingsPage(await api('history'));
  else body={today:todayPage,inbox:inboxPage,wait:waitPage}[page]();
  if(lineComposing&&$('today-line')) {
    // Replacing the field would drop the conversion in progress.
    await new Promise(done=>$('today-line').addEventListener('compositionend',()=>setTimeout(done),{once:true}));
    if(auto&&(busy||$('editor').open)) return;
  }
  if(n===serial) {
    const line=document.activeElement?.id==='today-line'?document.activeElement:null;
    const caret=line&&[line.selectionStart,line.selectionEnd];
    $('nav').innerHTML=navHTML;
    $('body').innerHTML=(page==='today'?'':registrationPanel()+replyPanel(true))+body;
    drawn=true;
    if($('today-line')) $('today-line').value=todayLine;
    bindTodayEntry();
    keepRowHeights();
    placeTimeline();
    if(caret&&$('today-line')) {
      $('today-line').focus({preventScroll:true});
      $('today-line').setSelectionRange(...caret);
    }
  }
}
const updates = () => data.questions.filter(q=>q.kind==='commitment_update');
const taskMeta = t => [t.estimate_min?`${t.estimate_min}分`:'見積なし',
  t.due?dueText(t.due):'',
  data.portfolio.requested_at[t.id]?'回答希望 '+fmt(data.portfolio.requested_at[t.id]):'',
  t.carried_count?`持ち越し ${t.carried_count}回`:'', t.state_reason].filter(Boolean).join('　');
// The promise opens from here because the 相手待ち panel leaves out what a row already shows.
function waitLine(link) {
  const missing=link.missing_items?.length?`（未回答 ${link.missing_items.join('、')}）`:'';
  return `<button type="button" class="wait-line" data-do="promise" data-id="${e(link.id)}">相手待ち　${e(link.counterparty)} / ${e(link.request)}${e(missing)}${link.next_check?` ・ ${isDue(link)?'確認時刻を過ぎています':'確認'} ${e(fmt(link.next_check))}`:''}&nbsp;›</button>`;
}
function taskItem(t,clockAbove=false) {
  const open=isOpen(t), waiting=open && isBlocked(t);
  const job=data.brief.jobs[t.id];
  const paused=data.resumes.items.some(r=>r.id===t.id);
  const dependent=data.capacity.dependency_notes[t.id];
  const links=waiting?data.blockers[t.id]||[]:[];
  const ready=open&&!waiting&&!dependent&&!job;
  const startable=ready&&!paused&&t.state==='planned'&&data.capacity.calendar_status!=='off';
  const answered=data.brief.checks[t.id]?.answered;
  return `<div class="item task ${t.state==='done'?'done':''}" data-task="${e(t.id)}">
    ${ready?`<button type="button" class="check" data-do="done" data-id="${e(t.id)}" aria-label="「${e(t.title)}」を完了にする" title="完了にする">${icon('check')}</button>`:
      `<span class="check${open?' held':''}" aria-hidden="true">${t.state==='done'?icon('check'):open?icon(job?'jobs':'wait'):''}</span>`}
    <div class="title"><strong>${e(t.title)}</strong><small class="${open && t.due && t.due<data.date?'danger':''}">${e(taskMeta(t))}</small>
      ${links.map(waitLine).join('')}${open&&dependent?`<small class="wait-line">${e(dependent)}</small>`:''}</div>
    ${job?btn('jobs-open','AI依頼 ・ '+jobStates[job.state],job.id,'plain'):links.length||startable&&!answered?'':badge(waiting?'相手待ち':dependent?'先行作業あり':paused?'中断中':answered?'日中確認済み':states[t.state],waiting||!!dependent)}
    ${startable?btn('start','開始',t.id):''}
    ${links.length===1?btn('reply','返答あり',links[0].id):links.length?btn('page','返答を確認','wait'):''}
    ${open&&t.state==='in_progress'&&!waiting&&!dependent&&!clockAbove?clockButton(t):''}
    ${open?btn('edit-task','操作',t.id):
      (replyDrafts.has(t.id)?btn('reply-open','返信案を開く',t.id):'')+
      (t.state==='done'&&!closed()?btn('reopen','元に戻す',t.id,'plain'):'')}</div>`;
}
function focus(t) {
  if(t&&t.id===registration?.task?.id&&t.state==='planned') return '';
  if(!t) {
    if(!closed() && (data.capacity.calendar_status==='off'||data.capacity.reserved_min&&data.capacity.overflow.length)) {
      const off=data.capacity.calendar_status==='off';
      return `<section class="focus"><div class="eyebrow">勤務枠を確認</div>
        <h2>${off?'今日は休業日です':'仮確保を守ると入らない仕事があります'}</h2>
        <p>提出に影響する予定と、残りの仕事を確認してください。</p>
        ${btn(off?'calendar':'replan',off?'勤務枠を確認':'時間配分を見直す',data.date,'primary')}</section>`;
    }
    const title=closed()?'今日の仕事を終了しました':data.waiting_count?'今は相手の返答を待っています':
      data.tasks.length?'今日の予定をすべて確認しました':'最初の仕事を登録しましょう';
    const hint=data.waiting_count?`相手待ち ${data.waiting_count}件。確認時刻をチェックできます。`:
      closed()?'新しい仕事は未計画に登録できます。':'仕事の名前と、かかりそうな時間を入力します。';
    return `<section class="focus"><div class="eyebrow">今日の状況</div><h2>${title}</h2>
      <p>${data.tasks.length&&!data.waiting_count&&!closed()?'追加の仕事がなければ、今日を終了できます。':hint}</p>
      ${data.waiting_count?btn('page','相手待ちを確認','wait','primary'):btn('new','仕事を登録','','primary')}</section>`;
  }
  const started=t.state==='in_progress';
  const slot=data.capacity.slots.find(x=>x.id===t.id);
  const timing=slot?`　${slot.start}〜${slot.end}`:data.capacity.overflow.includes(t.id)?'　空き時間に収まりません':'';
  const q=data.brief.decision;
  return `<section class="focus"><div class="eyebrow">${periodTitle[data.brief.period]} ・ ${started?'進行中の仕事':'次に取り組む仕事'}</div>
    <h2>${e(t.title)}</h2><p>${e(taskMeta(t)+timing)}<br>${e(q?.reason)}${e(q?.consequence)}</p><div class="row">
    ${started?clockButton(t):btn('start','▷　開始する',t.id,'primary')}
    ${btn('done','✓　完了',t.id,started?'primary':'')}${btn('new-wait','相手待ち',t.id)}</div></section>`;
}
function promiseItem(c) {
  return `<div class="item"><div class="title"><strong>${e(c.request)}</strong>
    <small>${e(c.counterparty)}　確認 ${e(fmt(c.next_check))}</small>
    ${c.status==='waiting'&&c.missing_items?.length?`<small class="danger unresolved">未回答　${e(c.missing_items.join('、'))}</small>`:''}</div>
    ${c.status==='replied'?badge('返答あり'):isDue(c)?badge('確認時刻',true):''}
    ${btn('promise','確認',c.id)}</div>`;
}
function capacityPanel(c) {
  const warning=c.shortage_min?`見積分だけで ${c.shortage_min}分不足`:
    c.overflow.length?`連続した空き枠に収まらない仕事 ${c.overflow.length}件`:'';
  const reliable=knownCalendar(c.calendar_status)&&!c.invalid_events;
  const balance=reliable&&!c.unestimated.length&&!c.overflow.length&&!c.uncertain.length&&!c.booking_alerts.length?
    ` ・ 残り ${Math.max(0,c.free_min-c.reserved_min-c.estimated_min)}分`:' ・ 残り未判定';
  return `<p>${reliable?'作業枠':'参考枠'} ${c.free_min-c.reserved_min}分 ・ 見積 ${c.estimated_min}分${balance}</p>
    ${c.reserved_min?`<small>待ち時間の後の作業や予約に ${c.reserved_min}分を確保済み</small>`:''}
    <small>${c.start===c.end?'本日の勤務時間は終了':e(c.start)+'〜'+e(c.end)+' ・ 予定 '+c.busy_min+'分'} ・ 未見積 ${c.unestimated.length}件</small>
    ${warning?`<p>${badge(warning,true)}</p>`:''}
    ${c.booking_alerts.concat(c.uncertain).map(s=>`<p class="danger">${e(s)}</p>`).join('')}
    ${c.invalid_events?`<p class="danger">時刻が不明な予定 ${c.invalid_events}件を除外</p>`:''}
    <div class="row">${btn('replan','時間配分を見直す','','plain')}${btn('page','来週まで見る','forecast','plain')}</div>`;
}
function replanDialog() {
  const p=data.capacity;
  const list=(ids,label)=>ids.map(id=>`<div class="item"><div class="title"><strong>${e(task(id)?.title)}</strong><small>${label}</small></div>${btn('estimate',task(id)?.estimate_min?'見積を変更':'見積を追加',id)}${btn('edit-task','調整する',id)}</div>`).join('');
  dialog('残り時間の使い方',`<p>空き ${p.free_min}分 ・ うち仮確保 ${p.reserved_min}分</p>
    <p class="muted">${knownCalendar(p.calendar_status)?'勤務枠と予定を反映しました。':'取得済みの範囲での参考値です。予定を確認してください。'}着手中の仕事は残りの分数に見積を直せます。</p>
    ${p.reservations.map(s=>`<div class="item"><time>${e(s.start)}〜${e(s.end)}</time><div class="title">${e(s.title)}</div>${badge('仮確保',true)}</div>`).join('')}
    ${p.booking_holds.map(s=>`<div class="item"><time>${e(s.start)}〜${e(s.end)}</time><div class="title">${e(s.title)}</div>${badge('予約の余白')}</div>`).join('')}
    ${p.booking_alerts.concat(p.uncertain).map(s=>`<p class="danger">${e(s)}</p>`).join('')}
    ${p.slots.map(s=>`<div class="item"><time>${e(s.start)}〜${e(s.end)}</time><div class="title">${e(s.title)}</div>${btn('estimate','見積を変更',s.id)}</div>`).join('')}
    ${list(p.overflow,'要調整 ・ 持ち越しや分割を検討') + list(p.unestimated,'見積がありません')}
    <small>選んで記録するまで予定は変わりません。</small>`,'',null);
}
const opened=new Map();
// Rows stay where they are while the user ticks them off, until the page is shown again.
let rowOrder=[];
const heldDone=new Map();
function holdRows(id) {
  const rows=[...document.querySelectorAll('[data-task]')].filter(row=>!row.closest('details'));
  rowOrder=rows.map(row=>row.dataset.task);
  const row=rows.find(r=>r.dataset.task===id);
  if(row) heldDone.set(id,row.offsetHeight);
}
function keepRowHeights() {
  for(const row of document.querySelectorAll('.item.task.done')) {
    if(heldDone.has(row.dataset.task)) row.style.minHeight=heldDone.get(row.dataset.task)+'px';
  }
}
function releaseRows() {
  rowOrder=[]; heldDone.clear();
}
function byHeldRow(a,b) {
  const place=t=>rowOrder.includes(t.id)?rowOrder.indexOf(t.id):rowOrder.length;
  return place(a)-place(b);
}
function doneTasks(ts) {
  if(!ts.length) return '';
  return `<details id="done-tasks" ${opened.get('done-tasks')?'open':''}><summary>完了　${ts.length}件</summary>${ts.map(t=>taskItem(t)).join('')}</details>`;
}
// Narrow windows fold these panels, so the brief must say whatever needs attention.
function foldPanel(id,title,brief,action,body,attention=false) {
  const kept=opened.get(id);
  // A panel folded while all was well opens again once something needs attention.
  const open=kept&&(kept.attention||!attention)?kept.open:attention;
  return `<section id="${id}" class="fold ${open?'open':''}" ${attention?'data-attention':''}><div class="spread"><h2>${title}</h2>
    <button type="button" class="fold-toggle" aria-expanded="${open}" aria-controls="${id}-body"><span class="sr-only">${title}　</span>${e(brief)}</button>${action}</div>
    <div id="${id}-body" class="fold-body">${body}</div></section>`;
}
document.addEventListener('toggle',event=>{
  if(event.target.id==='done-tasks') opened.set('done-tasks',event.target.open);
},true);
document.addEventListener('click',event=>{
  const button=event.target.closest('.fold-toggle');
  if(!button) return;
  const panel=button.closest('.fold'), open=panel.classList.toggle('open');
  button.setAttribute('aria-expanded',open);
  opened.set(panel.id,{open,attention:panel.hasAttribute('data-attention')});
});
function todayPage() {
  const ts=data.tasks;
  const finished=ts.filter(t=>t.state==='done'&&!replyDrafts.has(t.id)&&(closed()||!heldDone.has(t.id)));
  const listed=ts.filter(t=>!finished.includes(t)).sort(byHeldRow);
  const onRows=new Set(ts.filter(isOpen).flatMap(t=>(data.blockers[t.id]||[]).map(link=>link.id)));
  const waits=active().filter(c=>!onRows.has(c.id));
  const cap=data.capacity, tight=!!(cap.shortage_min||cap.overflow.length||cap.booking_alerts.length||cap.uncertain.length||cap.invalid_events);
  const syncTrouble=recent().some(s=>s.status!=='success');
  const lateWaits=waits.filter(isDue).length;
  const calendarCount=data.events.length+data.calendar.busy.length;
  const first=!closed()&&!ts.length&&!data.brief.decision&&!data.submission_checks.length&&data.capacity.calendar_status!=='off';
  // Nothing has ever been registered, so panels that could only show zero stay away.
  const blank=first&&!data.has_tasks&&!data.commitments.length&&!data.candidates.length&&
    !data.portfolio.deliveries.length&&!data.source_sync.length;
  const lead=closed()&&data.submission_checks.length?'':first?todayEntry(true):leadingDecision();
  const current=data.next_task, clockAbove=current?.state==='in_progress'&&lead.includes(clockButton(current))?current.id:null;
  const checks=due().length+updates().length;
  const eventTime=stamp=>{
    const d=new Date(stamp);
    if(Number.isNaN(d.getTime())) return stamp;
    const local=localInput(d);
    return local.slice(0,10)===data.date?local.slice(11,16):fmt(stamp);
  };
  const events=data.events.map(x=>`<div class="item"><time>${e(eventTime(x.start))}〜${e(eventTime(x.end))}</time><div class="title"><strong>${e(x.subject)}</strong><small>${e(x.location||'')}</small></div></div>`).join('');
  const verifying=data.brief.decision?.kind==='verify'?data.brief.decision.id:null;
  const showChecks=!closed()&&data.submission_checks.some(d=>d.follow_up||(d.id!==verifying&&new Date(d.deadline)<planningNow()));
  return `<div class="layout"><div class="column">
    ${closed()&&data.submission_checks.length?submissionPanel(data.submission_checks,true):''}
    ${registrationPanel()}
    ${latestReply?replyPanel():''}
    ${lead}
    ${latestReply?'':replyPanel()}
    ${showChecks?submissionPanel(data.submission_checks):''}
    ${resumePanel()}
    ${impactEntry()}
    ${previousList()}
    ${checks?`<div class="alert spread">確認する依頼 ${due().length}件・変更提案 ${updates().length}件${btn('page','内容を見る','wait','plain')}</div>`:''}
    ${blank?'':`<section><div class="spread"><h2>今日のタスク　${ts.length}</h2>${btn('page','未計画を見る','inbox','plain')}</div>
      ${first?'':todayEntry(false)}
      ${listed.map(t=>taskItem(t,t.id===clockAbove)).join('')||empty(ts.length?'残っている仕事はありません。':'まだタスクがありません。')}
      ${doneTasks(finished)}
    </section>${deliveryPanel()}`}</div>
    <div class="column">
    ${dayRail()}
    ${data.demo?demoGuide():!data.initialized?`<div class="alert spread">外部連携はオフです。このまま手入力で使えます。${btn('page','利用方法を選ぶ','settings','plain')}</div>`:''}
    ${foldPanel('progress-panel','今日の時間',timeBrief(cap)+(tight?' ・ 要調整':''),'',dayTimeline()+capacityPanel(cap),tight)}
    ${blank?'':foldPanel('wait-panel','相手待ち',(onRows.size?waits.length?`ほか ${waits.length}件`:'ほかになし':`${waits.length}件`)+(lateWaits?` ・ 確認時刻 ${lateWaits}件`:''),btn('page','一覧','wait','plain'),`
      ${onRows.size?`<small>${onRows.size}件は「今日のタスク」の行に表示しています。</small>`:''}
      ${waits.slice(0,3).map(promiseItem).join('')||(onRows.size?'':empty('次に確認する約束はありません。'))}
      <p>${btn('new-wait','＋ 約束を追加','','plain')}</p>`,lateWaits>0)}
    ${foldPanel('calendar-panel','カレンダー',data.calendar.off?'休業日':knownCalendar(data.calendar.status)?`予定 ${calendarCount}件`:calendarLabels[data.calendar.status],'',
      calendarPanel(data.calendar,events),['failed','partial'].includes(data.calendar.status))}
    ${blank?'':foldPanel('inbox-panel','受信箱',`候補 ${data.candidates.length}件${syncTrouble?' ・ 取込を確認':''}`,btn('page','開く','inbox','plain'),
      `<p>新しい候補 ${data.candidates.length}件</p>${syncStatus()}`,syncTrouble)}
    </div></div>`;
}
function syncStatus() {
  const labels={success:'成功',partial:'一部取得',failed:'取得失敗',unavailable:'利用不可'};
  return recent().map(s=>`<p class="muted">${e(s.source)}　${badge(labels[s.status]||s.status,s.status!=='success')}　${e(fmt(s.at))}</p>`).join('')||empty('取込の記録はありません。');
}
function inboxPage() {
  const candidates=data.candidates.map(c=>`<div class="item" data-row="${e(c.id)}" tabindex="-1"><div class="title"><strong>${e(c.title)}</strong>
    <small>${e(deliveryOrigin(c))} ・ ${c.age_days}日経過</small></div>${candidateDelivery(c)}${closed()?'':btn('compare-candidate','影響を試算',c.id)+btn('accept','今日に追加',c.id)}${btn('backlog','未計画へ',c.id)}${btn('reject','却下',c.id)}</div>`);
  const backlog=data.backlog.map(t=>`<div class="item" data-row="${e(t.id)}" tabindex="-1"><div class="title"><strong>${e(t.title)}</strong><small>${e(taskMeta(t))}</small></div>
    ${isBlocked(t)?badge('相手待ち',true):closed()?'':btn('schedule',t.carried_from?'再開する':'今日に追加',t.id)}</div>`);
  return `<section><h2>新しい候補　${candidates.length}</h2>${candidates.join('')||empty('確認待ちの候補はありません。')}</section>
    <section><h2>未計画　${backlog.length}</h2>${backlog.join('')||empty('未計画の仕事はありません。')}</section>
    <section><div class="spread"><h2>取込状況</h2>${data.demo?'':btn('sync','取込元を確認')}</div>${syncStatus()}
    <small>一部取得や失敗の場合は、元のサービスで新着や返答を確認してください。</small></section>`;
}
function waitPage() {
  const restart=data.backlog.filter(t=>t.carried_from&&!isBlocked(t));
  return `${updates().length?`<section><h2>変更提案</h2>${updates().map(q=>`<div class="item"><div class="title"><strong>${e(q.title)}</strong><small>${q.update?.kind==='reply'?'返答候補 ・ ':''}${e(q.update?.evidence)}</small></div>${btn('update','提案を確認',q.target_id)}</div>`).join('')}</section>`:''}
    ${restart.length?`<section><h2>再開できる仕事</h2>${restart.map(t=>`<div class="item"><div class="title">${e(t.title)}</div>${closed()?badge('未計画'):btn('schedule','今日に追加',t.id)}</div>`).join('')}</section>`:''}
    <section><div class="spread"><h2>確認時刻の近い順　${active().length}件</h2>${btn('new-wait','＋ 約束を追加')}</div>
    ${active().map(promiseItem).join('')||empty('相手待ちの約束はありません。')}</section>
    <section><h2>決着・取消</h2>${data.commitments.filter(c=>!isActive(c)).map(c=>`<div class="item"><div class="title">${e(c.request)} / ${e(c.counterparty)}</div>${badge(c.status==='settled'?'決着':'取消')}</div>`).join('')||empty('履歴はまだありません。')}</section>`;
}

const stat = (name,amount) => `<div class="stat"><small>${e(name)}</small><strong>${e(amount)}</strong></div>`;
let weeklyView;
function retroPage(r,insights) {
  weeklyView=r;
  const t=r.totals, last=r.previous.totals;
  const span=minutes=>minutes==null?'—':minutes<60?minutes+'分':Math.floor(minutes/60)+'時間'+(minutes%60?minutes%60+'分':'');
  const pct=value=>value==null?'—':value+'%';
  const rows=[
    ['予定全体の完了率',v=>pct(v.plan_completion_pct)],
    ['確定分の完了率',v=>pct(v.done_rate_pct)],
    ['持ち越し',v=>v.carried+'件'],
    ['期限超過',v=>v.overdue+'件'],
    ['相手待ち継続',v=>v.waiting+'件'],
    ['確認時刻の到来',v=>v.commitments.due_checks+'件'],
    ['集計時点の未確認',v=>v.commitments.outstanding_checks+'件'],
    ['初回返答までの平均',v=>span(v.commitments.average_reply_min)],
    ['初回返答',v=>v.commitments.first_replies+'件'],
    ['自動判断の適用',v=>(v.learning.reuse+v.learning.jev)+'件'],
    ['自動判断の修正率',v=>pct(v.learning.correction_pct)],
    ['評価済みの誤り率',v=>pct(v.learning.error_pct)],
    ['本人による評価',v=>v.learning.reviewed+'件']
  ];
  return `<section class="period"><div class="spread">${btn('week','‹ 前週',r.from+'|-7')}<h2>${e(r.from)} 〜 ${e(r.to)}</h2>${btn('week','翌週 ›',r.from+'|7')}</div></section>
    <div class="stats">${stat('予定',t.planned+'件')}${stat('完了',t.done+'件')}${stat('持ち越し',t.carried+'件')}${stat('予定全体の完了率',pct(t.plan_completion_pct))}</div>
    ${insights}
    <div class="layout review"><section><h2>前週との比較</h2>
    <small>比較する前週　${e(r.previous.from)} 〜 ${e(r.previous.to)}</small>
    <table><thead><tr><th scope="col">指標</th><th scope="col">選択週</th><th scope="col">前週</th></tr></thead>
    <tbody>${rows.map(([label,get])=>`<tr><th scope="row">${label}</th><td>${e(get(t))}</td><td>${e(get(last))}</td></tr>`).join('')}</tbody></table>
    <details><summary>集計の見方</summary><p>予定全体の完了率は完了数を全予定数で割ります。確定分の分母は完了・未完了・持ち越し・取り下げの合計です。期限超過は、期限日を過ぎた時点でも終わっていなかった予定を日ごとに数えます。</p>
    <p>未確認は週末または現時点で確認時刻を過ぎた約束です。返答時間は登録から最初の確定済み返答までです。</p>
    <p>修正率は自動適用のうち、同じルールの次の記録が本人による別の判断だった割合です。誤り率は本人が評価した分に限ります。対象がない場合は「—」と表示します。</p></details></section>
    <div class="column"><section><h2>次の週に試すこと</h2>
    ${r.actions.map(a=>`<div class="item"><p>${e(a)}</p></div>`).join('')||empty('記録が増えると提案が表示されます。')}
    ${t.commitments.outstanding_checks?btn('page','相手待ちを見る','wait','plain'):''}
    ${t.learning.incorrect?btn('page','学習履歴を見る','rules','plain'):''}
    </section>
    <section><div class="spread"><h2>振り返りメモ</h2>${btn('note',r.note?'編集':'メモを書く')}</div>
    ${r.note?`<p class="note">${e(r.note)}</p>`:empty('来週も続けたいことを残せます。')}</section>
    <section><h2>日ごとの記録</h2>${r.by_day.map(d=>`<div class="item"><strong>${e(d.date)}</strong><span>完了 ${d.done} / ${d.count}件</span><progress aria-label="${e(d.date)} 完了割合" max="${d.count}" value="${d.done}"></progress></div>`).join('')||empty('この週はまだ記録がありません。')}</section>
    ${r.repeat_offenders.length?`<section><h2>繰り返し持ち越した仕事</h2>${r.repeat_offenders.map(t=>`<div class="item"><div class="title">${e(t.title)}</div>${badge(t.carried_count+'回')}</div>`).join('')}</section>`:''}
    </div></div>`;
}
const sources={outlook:'Outlook デスクトップ',graph:'Microsoft Graph メール・予定',teams:'Teams チャット',github:'GitHub',jira:'Jira',devops:'Azure DevOps','web-mail':'Web Outlook','web-gmail':'Web Gmail','web-teams':'Web Teams','web-boards':'Web Boards'};
function settingsPage(history) {
  const p=data.privacy, pause=data.paused_until && new Date(data.paused_until)>new Date(data.now);
  if(data.demo) return `<section><h2>デモモード</h2><p>一時フォルダのサンプルだけで動いています。通常の利用はこの画面を終了して dayloop.exe を開いてください。</p>${btn('quit','画面を終了')}</section>`;
  return `<div class="layout"><div class="column">
    <section><h2>利用方法を選ぶ</h2>
    <p>${e(data.notice)}</p>
    <p class="muted">チェックを外して保存すると、外部連携を停止します。取込とAIの利用は別々に選べます。</p>
    <fieldset><legend>業務サービスからの取込</legend>
      ${Object.entries(sources).map(([key,label])=>`<label><input type="checkbox" name="source" value="${key}" ${p.sources.includes(key)?'checked':''}>${label}</label>`).join('')}
    </fieldset>
    <fieldset><legend>AI 支援</legend>
      <label><input type="checkbox" id="ai" ${p.ai_endpoint?'checked':''} ${data.endpoint?'':'disabled'}>Jev に件名などを送る</label>
      <small>送信先　${e(data.endpoint||'config.toml で無効')}</small>
      <label><input type="checkbox" id="bodyShare" ${p.body?'checked':''} ${p.ai_endpoint?'':'disabled'}>本文の送信も許可する</label>
    </fieldset>
    <div class="row">${btn('local','ローカルのみで使う')}${btn('save','変更を確認','','primary')}</div>
    </section></div><div class="column">
    <section><h2>約束の通知</h2><p>通知方法　${e(data.notify)}</p>
    <p class="muted">配布版の Reminders.cmd を開くと、起動中に毎分チェックします。dayloop serve でも通知します。休止しても確認日時は変わりません。</p>
    ${pause?`<p>${e(fmt(data.paused_until))} まで休止中</p>`:''}
    ${btn('snooze',pause?'通知を再開':'1時間休止',pause?'0':'60')}</section>
    <section><h2>AI 送信履歴</h2>${history.map(item=>`<div class="item"><div class="title"><strong>${e(item.kind)} ・ ${e(item.outcome)}</strong><small>${e(fmt(item.at))}　${e(item.destination)}</small></div></div>`).join('')||empty('送信の記録はありません。')}</section>
    <section><h2>MCP で使う</h2><p class="muted">JSON 形式に対応するクライアントの設定例です。追加する前に保存先を確認してください。</p>
      <details><summary>設定例を表示</summary><textarea rows="8" aria-label="MCP 設定例" readonly>${e(JSON.stringify(data.mcp,null,2))}</textarea></details>
    </section>
    <section><h2>画面の終了</h2><p class="muted">このPCだけで使用できます。30分操作しないと自動で終了します。</p>${btn('quit','画面を終了')}</section>
    </div></div>`;
}
function saveSettings(local) {
  const settings={sources:local?[]:[...document.querySelectorAll('input[name=source]:checked')].map(x=>x.value),
    ai_endpoint:!local&&$('ai').checked?data.endpoint:null,body:!local&&$('ai').checked&&$('bodyShare').checked};
  const names=settings.sources.map(s=>sources[s]).join('、')||'なし';
  dialog('連携と送信範囲を確認',`<p>連携先　${e(names)}</p><p>AI 送信先　${e(settings.ai_endpoint||'なし')}</p><p>本文送信　${settings.body?'許可':'無効'}</p>
    <p class="muted">${e(data.notice)}</p>`,'この内容で保存',()=>change('permissions',{confirmed:true,settings},'設定を保存しました'));
}
const input = (name,label,props='')=>`<label>${e(label)}<input name="${name}" ${props}></label>`;
const evidence = input('evidence','確認した内容・根拠','required maxlength="500"');
function newTask(draft={},flow=newFlow(draft),parent=null) {
  const op_id=flow.id;
  const timing=draft.timing_note||'';
  dialog(draft.kind?'仕事の下書きを確認':'仕事を登録',input('title','仕事の名前',`required maxlength="250" placeholder="例　仕様書をレビューする" value="${e(draft.title)}"`)+
    `<div class="cols">${input('min','見積（分）',`type="number" min="1" max="10080" placeholder="30" value="${e(draft.estimate_min)}"`)}${input('due','仕事の期限日',`type="date" value="${e(draft.due)}"`)}</div>
    ${draft.original?`<small id="entry-original">原文　${e(draft.original)}</small>`:''}
    ${timing?`<p class="alert" id="entry-note">${e(timing)}</p>`:''}
    ${input('requested_at',timing&&!draft.requested_at?'依頼者の回答希望（要確認・必須）':'依頼者の回答希望（任意）',`type="datetime-local" value="${e(draft.requested_at)}" ${timing&&!draft.requested_at?'required':''}`)}
    ${allowanceOption()}
    <div class="row">${btn('quick','文章から入力','','plain')}${btn('new-wait','相手待ちを登録','','plain')}</div>
    ${deliverySelect()}<div id="delivery-hints" aria-live="polite"></div>
    <label><input type="checkbox" name="backlog" ${closed()?'checked disabled':draft.backlog?'checked':''}>未計画に入れる</label>
    ${closed()?'':btn('compare','今日引き受ける影響を試算')}`,
    '登録する',f=>{
      const args={title:f.title,estimate_min:f.min?Number(f.min):null,due:f.due||null,requested_at:f.requested_at||null,
        backlog:closed()||!!f.backlog,date:data.date,op_id,confirmed:true};
      if(!f.delivery_id) return change('work_entry',args,'仕事を登録しました',r=>registered(flow,r));
      const d=deliveryById(f.delivery_id);
      const revision=Number($('form').elements.delivery_id.selectedOptions[0].dataset.revision);
      return change('work_link',{...args,id:d.id,expected_revision:revision,
        evidence:'手入力で選択　'+f.title},'提出に仕事を追加しました',r=>registered(flow,r));
    });
  bindEntry('task',flow,parent,draft);
  const field=$('form').elements.namedItem('title'), hints=$('delivery-hints');
  $('form').elements.requested_at.oninput=()=>{
    if($('entry-note')) $('entry-note').hidden=true;
  };
  watchAllowance();
  if(draft.delivery_id && $('form').elements.delivery_id) $('form').elements.delivery_id.value=draft.delivery_id;
  if(!openDeliveries().length) return;
  let pending;
  field.oninput=()=>{
    clearTimeout(pending);
    const title=field.value.trim();
    hints.replaceChildren();
    if(!title) return;
    pending=setTimeout(async()=>{
      try {
        const found=await api('work_suggest',{title});
        if(!field.isConnected||title!==field.value.trim()) return;
        hints.innerHTML=found.suggestions.map(h=>`<p><small>${e(h.reason)}</small><br>${btn('choose-delivery','候補　'+deliveryTitle(deliveryById(h.delivery_id))+' ・ '+deliveryShort(h.delivery_id),h.delivery_id,'plain')}</p>`).join('');
      } catch { hints.textContent='候補を取得できませんでした。提出を一覧から選べます。'; }
    },200);
  };
  field.oninput();
}
function quickDialog(parent) {
  const flow=parent?.flow||newFlow({});
  dialog('文章から入力',`<label>仕事または相手待ち<textarea name="text" maxlength="1000" required placeholder="明日までに週次報告を作る 30分">${e(parent?.raw||parent?.draft.original||flow.fromLine)}</textarea></label>
    <p class="muted">例　田中さんに設計書のレビューを依頼した。水曜15時に確認</p>
    <small>このPCで読み取ります。次の画面で修正できます。</small>`,'下書きを確認',async f=>{
    const draft=await api('parse_entry',{text:f.text});
    if($('form').elements.text.value===f.text) confirmParsed(draft,suspendEntry());
  });
  bindEntry('quick',flow,parent);
}
function newWait(id,draft={},flow=newFlow(draft),parent=null) {
  const linked=id?task(id):null, op_id=flow.id;
  const next=new Date(); next.setDate(next.getDate()+1); next.setHours(15,0,0,0);
  const linkOptions=[...data.tasks.filter(isOpen),...data.backlog].map(t=>`<option value="${e(t.id)}" ${t.id===id?'selected':''}>${e(t.title)}</option>`).join('');
  dialog(draft.kind?'相手待ちの下書きを確認':'相手待ちを登録',input('who','相手',`required maxlength="120" placeholder="例　田中さん" value="${e(draft.counterparty)}"`)+
    input('request','依頼した内容',`required maxlength="250" value="${e(draft.request||linked?.title)}"`)+
    input('next','次に確認する日時',`required type="datetime-local" value="${localInput(draft.next_check?new Date(draft.next_check):next)}"`)+
    input('due','返答期限（任意）',`type="datetime-local" value="${draft.reply_due?localInput(new Date(draft.reply_due)):''}"`)+
    `<label>返答まで着手できない仕事<select name="link"><option value="">関連付けなし</option>${linkOptions}</select></label>`+requirementsFields()+evidence,
    '登録する',f=>{
      const items=readRequirements(), ids=f.link?[f.link]:[];
      return change('commitment_register',{op_id,source:'manual',counterparty:f.who,request:f.request,
        next_check:new Date(f.next).toISOString(),reply_due:f.due?new Date(f.due).toISOString():null,evidence:f.evidence,
        ...(items.length?{requirements:items}:{related_task_ids:ids,blocked_task_ids:ids})},'相手待ちを登録しました',r=>registered(flow,r));
    });
  if(!id) bindEntry('wait',flow,parent,draft);
  bindRequirements();
  if(draft.evidence) $('form').elements.evidence.value=draft.evidence;
}
const monitorLabels={running:'稼働中',unknown:'稼働未確認',paused:'休止中',disabled:'無効'};
function reminderNotice(state,id,reserved=false) {
  const r=state.requests[id]||{};
  const explanation={
    unknown:'通知処理の起動を確認できません。',
    running:'直近2分以内に通知処理を確認しました。配信時にも起動が必要です。',
    paused:'通知を '+fmt(state.paused_until)+' まで休止中です。休止中は通知されません。',
    disabled:'通知が無効のため配信されません。'
  };
  return `<strong>通知処理　${monitorLabels[state.state]}</strong>
    <small>最終確認　${state.checked_at?e(fmt(state.checked_at)):'記録なし'}${state.method==='file'?' ・ ファイル通知':''}</small>
    ${r.until?`<p>再通知の希望　${e(fmt(r.until))}以降（配信未確認）</p>`:r.delivered_at?`<p>前回の通知処理　${e(fmt(r.delivered_at))}</p>`:''}
    <p>${reserved?'再通知の希望を保存しました。':''}${e(explanation[state.state])}</p>
    ${data.demo?'<small>デモは通常の台帳と別です。通知の確認は実際の時計を使います。デモから通常の通知は起動しません。</small>':
      state.state==='unknown'?`<small>同じ台帳で Reminders.cmd または <code>dayloop remind --watch</code> を起動します。画面だけでは通知されません。</small>`:''}
    <small>返答期限・次回確認は変わりません。${btn('next-check','次回確認日時を変更',id,'plain')}</small>`;
}
let monitor;
function showMonitor(node,state,reserved=false) {
  if(node.dataset.stale) return;
  if(!state) {
    node.textContent='通知処理の稼働を確認できません。次回確認日時は下の欄から変更できます。';
    node.previousNotice=null;
    return;
  }
  const c=promise(node.dataset.id);
  const at=new Date(state.now).getTime();
  const active=new Date(c.next_check).getTime()<=at;
  const offered=active&&at+30*60000<Number(node.dataset.limit);
  const pending=state.requests[c.id]?.until;
  node.hidden=!active;
  const html=reminderNotice(state,c.id,reserved)+
    (offered&&(!pending||new Date(pending).getTime()<=at)?btn('later','30分後に再通知を希望',c.id):'');
  if(node.previousNotice!==html) {
    const focus=document.activeElement;
    const rect=focus.getBoundingClientRect(), box=$('editor').getBoundingClientRect();
    const typing=focus.matches('input,textarea,select')&&rect.bottom>box.top&&rect.top<box.bottom;
    node.innerHTML=html;
    node.previousNotice=html;
    if(typing) focus.scrollIntoView({block:'nearest'});
  }
  monitor=state;
}
async function updateMonitor(node) {
  const prior=monitor;
  try {
    const state=await api('reminder_status');
    if(!busy&&monitor===prior&&node.isConnected&&$('editor').open) showMonitor(node,state);
  } catch {
    if(!busy&&node.isConnected&&monitor===prior) {
      node.replaceChildren('通知処理の稼働を確認できません。画面を更新してください。');
      node.previousNotice=null;
    }
  }
}
async function reserveReminder(c) {
  const node=$('reminder-notice');
  let result;
  try {
    result=await api('reserve_reminder',{id:c.id,expected_revision:c.revision,
      expected_next_check:c.next_check,expected_notice:monitor.requests[c.id]||null});
  } catch(err) {
    node.dataset.stale='true';
    node.replaceChildren(err.message+' 予約結果は依頼を開き直して確認してください。');
    node.focus();
    node.scrollIntoView({block:'nearest'});
    return;
  }
  showMonitor(node,result.monitor,true);
  node.focus();
  node.scrollIntoView({block:'nearest'});
}
async function promiseDialog(c,closeDate) {
  if(!c||!isActive(c)) return notify('この依頼は確認済みです。相手待ちの一覧を更新してください。');
  const op_id=newId();
  const limit=data.capacity.deadlines.filter(d=>d.latest&&d.commitment_ids.includes(c.id)).map(d=>d.latest).sort()[0];
  const now=data.demo?planningNow().getTime():Date.now();
  const end=limit?new Date(data.date+'T'+limit).getTime():Infinity;
  const earliest=(Math.floor(now/60000)+1)*60000;
  const target=limit?Math.max(end-10*60000,earliest):Math.max(now+30*60000,new Date(c.next_check).getTime());
  const next=target<end?localInput(new Date(target)):'';
  const originalDue=c.reply_due?localInput(new Date(c.reply_due)):'';
  monitor=await api('reminder_status').catch(()=>null);
  dialog(c.request,`<p>${e(c.counterparty)}　${badge(c.status==='replied'?'返答あり':'相手待ち')}</p>
    <p>返答期限　${c.reply_due?e(fmt(c.reply_due)):'未定'}　次回確認　${c.next_check?e(fmt(c.next_check)):'未定'}</p>
    <div id="reminder-notice" class="notice" role="status" tabindex="-1" data-id="${e(c.id)}" data-limit="${end}"></div>
    <p class="muted">登録の根拠　${e(c.evidence)}</p>
    ${requirementDetails(c)}
    ${btn('delivery-for-request','この依頼から提出を登録',c.id,'plain')}
    ${c.status==='replied'?`<p>返答　${e(c.reply?.content)}</p>`:''}
    <div class="row">
    ${c.status==='waiting'?btn('reply','返答あり',c.id)+btn('draft','催促文の下書き',c.id):''}</div>
    <label>処理<select id="decision" name="action"><option value="defer">次回の確認日時を指定</option>${pendingRequirements(c).length?'<option value="cancel">依頼を取り消す（残った待ちを解除）</option>':'<option value="settle">決着を記録（仕事は完了しません）</option>'}</select></label>
    ${limit?`<p class="alert" id="limit-advice">最終受領は ${e(limit)} です。${next?'それより前に確認してください。':'次に確認できる時刻では間に合いません。今すぐ受領状況を確認し、提出先に相談してください。'}</p>`:''}
    ${input('next','次回確認',`type="datetime-local" required value="${next}" min="${localInput(new Date(earliest))}"`)}
    ${c.status==='waiting'?input('reply_due','相手の返答期限（未定なら空欄）',`type="datetime-local" value="${originalDue}"`):''}${evidence}`,
    '確認して記録',async f=>{await change('commitment_check',{op_id,commitment_id:c.id,expected_revision:c.revision,confirmed:true,action:f.action,
      evidence:f.evidence,...(f.action==='defer'?{next_check:new Date(f.next).toISOString()}:{}),
      ...(f.action==='defer'&&f.reply_due!==undefined&&f.reply_due!==originalDue?{reply_due:f.reply_due?new Date(f.reply_due).toISOString():null}:{})},'約束を更新しました');
      if(closeDate) await closure(closeDate);
    });
  showMonitor($('reminder-notice'),monitor);
  if(limit) {
    const field=$('form').elements.next, advice=$('limit-advice'), original=advice.textContent;
    field.oninput=()=>{advice.textContent=new Date(field.value).getTime()>=end?
      '最終受領 '+limit+' までに確認が間に合いません。先に提出先への相談を検討してください。':original;};
  }
}
function updateDialog(q,closeDate) {
  const apply=q.options[1],reject=q.options[2];
  const options=active().map(c=>`<option value="${e(c.id)}">${e(c.counterparty)} / ${e(c.request)}（版 ${e(c.revision)}）</option>`).join('');
  const target=promise(apply.args.commitment_id);
  const reply=q.update?.kind==='reply';
  const nextText=c=>{
    if(!c) return '対応する約束を選ぶと次回の確認日時が表示されます。';
    if(pendingRequirements(c).length) return '一部だけ届いた場合の次回確認　'+fmt(q.update.next_check||c.next_check);
    const kept=c.next_check_guard_at && q.update.occurred_at<=c.next_check_guard_at;
    const next=q.update.next_check || (kept?c.next_check:null);
    return '次回確認　'+(next?new Date(next).toLocaleString('ja-JP',{hour12:false}):'適用時に次の対応を確認');
  };
  dialog(reply?'返答候補を確認':'変更提案を確認',`${reply?`<p>${target?e(target.counterparty+' / '+target.request):'対応する約束を選択してください。'}</p>
    <p class="muted">${e(q.update.source)} ・ ${e(fmt(q.update.occurred_at))}</p>
    <div class="alert note">記録する返答<br>${e(q.update.request??q.update.evidence)}</div>
    ${q.update.request&&q.update.request!==q.update.evidence?`<small>根拠　${e(q.update.evidence)}</small>`:''}`:`<p>${e(q.question)}</p>`}
    ${apply.needs.includes('commitment_id')?`<label>対応する約束<select name="target"><option value="">未選択</option>${options}</select></label>`:''}
    ${reply?`<p id="next-check-preview">${e(nextText(target))}</p><div id="reply-selection">${replyChoice(target)}</div>`:''}
    <label>判断<select name="choice" required><option value="">選んでください</option><option value="apply">適用</option><option value="reject">却下</option></select></label>
    ${input('evidence','却下の理由（却下時は必須）')}`,'判断を確定',async f=>{
      const opt=f.choice==='apply'?apply:reject;
      const args={...opt.args,confirmed:true};
      if(opt.needs.includes('evidence')) args.evidence=f.evidence;
      if(opt.needs.includes('commitment_id')) {
        if(!f.target) throw Error('対応する約束を選んでください');
        args.commitment_id=f.target;
      }
      if(opt.needs.includes('expected_revision')) args.expected_revision=promise(args.commitment_id)?.revision??0;
      if(reply&&f.choice==='apply') args.received_items=readReplyItems(promise(args.commitment_id));
      await change('commitment_apply',args,'提案への判断を記録しました');
      if(closeDate) await closure(closeDate);
    });
  if(reply&&$('form').elements.target instanceof HTMLSelectElement) {
    $('form').elements.target.onchange=event=>{
      const chosen=promise(event.target.value);
      $('next-check-preview').textContent=nextText(chosen);
      $('reply-selection').innerHTML=replyChoice(chosen);
    };
  }
}
function replyChoice(c) {
  if(!c) return '';
  return replyItems(c)||'<p class="muted">適用するとこの約束による相手待ちが解除されます。関連する仕事の完了は別途記録してください。</p>';
}
function taskDialog(t,links,closeDate) {
  let saveCarry;
  const waiting=links?.length;
  const job=data.brief.jobs[t.id];
  const note=data.resumes.items.find(r=>r.id===t.id);
  const dependency=data.capacity.dependency_notes[t.id];
  const decision=data.brief.checks[t.id],op_id=newId();
  const choices=job?[['carry_over',t.carried_count>=3?'期限を変えて依頼ごと持ち越す':'AI依頼ごと持ち越す']]:
    waiting?[['continue_waiting','相手待ちを継続（未計画に戻す）'],
      ['carry_over','相手待ちのまま持ち越す'],['drop_task','仕事だけ取り下げる']]:
    [...(!closeDate&&!note&&!dependency&&t.state==='planned'?[['start_task','着手する']]:[]),
      ...(!closeDate&&decision?.answered===false?[['work_check','今日中にやる（終業時に再確認）']]:[]),
      ...(dependency?[]:[['finish_task','完了']]),['set_not_done','未完了'],
      ['carry_over',t.carried_count>=3?'期限を変えて持ち越す':'持ち越し'],['split_task','分割して次の営業日へ'],['drop_task','取り下げる']];
  dialog(t.title,`<p class="muted">${e(taskMeta(t))}</p>${waiting?`<p>${e(links.map(x=>x.counterparty+' / '+x.request).join('、'))}</p>`:''}
    ${taskReply(t)}
    ${note?`<p>中断中　次に ${e(note.next_step)}</p>${note.ready&&!closeDate?btn('resume','ここから再開',t.id):e(note.reason)}`:''}
    ${dependency?`<p class="danger">${e(dependency)}</p>`:''}
    ${job?btn('jobs-open','AI依頼を確認 ・ '+jobStates[job.state],job.id,'primary'):
      !closeDate&&!dependency&&!waiting&&!note&&t.state==='planned'&&!data.capacity.booked_ids.includes(t.id)?btn('jobs-new','AIへの依頼案を作る',t.id,'plain'):''}
    ${!closeDate&&!dependency&&!waiting&&t.state==='in_progress'?clockButton(t):''}
    <label>処理<select name="action" id="task-action" required><option value="">選んでください</option>
    ${choices.map(([value,name])=>`<option value="${value}">${name}</option>`).join('')}</select></label>
    <div id="reason-fields"></div>${!job&&!waiting&&!closeDate?`<div class="row">${btn('estimate','見積を調整',t.id)}${btn('new-wait','相手待ちにする',t.id)}</div>`:''}
    ${closeDate?'':btn('delivery-for-task','この仕事から提出を登録',t.id,'plain')+btn('forecast-dependency','先行作業・分割を設定',t.id,'plain')}`,
    '記録する',async f=>{
      if(f.action==='carry_over') {
        await saveCarry(f);
        if(closeDate) await closure(closeDate);
        return;
      }
      if(f.action==='work_check') return change(f.action,{date:data.date,task_id:t.id,revision:decision.revision,
        op_id,confirmed:true},'今日中の予定として確認しました。終業時に結果を確認します。');
      const args={id:t.id};
      if(f.action==='continue_waiting') Object.assign(args,{expected_links:links,confirmed:true});
      if(f.reason) args.reason=f.reason;
      if(f.titles) args.titles=f.titles.split('\n').map(v=>v.trim()).filter(Boolean);
      await change(f.action,args,'仕事の状態を更新しました',null,f.action==='finish_task'&&!closeDate?undoFinish(t.id):'');
      if(closeDate) await closure(closeDate);
    });
  $('task-action').reopen=()=>taskDialog(t,links,closeDate);
  $('task-action').onchange=evt=>{
    const action=evt.target.value;
    const reason=['drop_task','carry_over','set_not_done','split_task'].includes(action);
    $('reason-fields').innerHTML=(reason?input('reason','理由','required maxlength="250"'):'')+
      (action==='carry_over'?carryFields(t):'')+
      (action==='split_task'?'<label>分割後の仕事（1行ずつ、2件以上）<textarea name="titles" required></textarea></label>':'');
    if(action==='carry_over') saveCarry=bindCarry(t,op_id);
    else setSubmit(true,'記録する');
  };
}
async function closure(date) {
  const view=await api('closure',{date});
  const q=view.questions[0];
  if(q) {
    const t=view.open.find(item=>item.id===q.target_id);
    const shown=t?[taskDialog(t,q.kind==='waiting_task'?q.options[0].args.expected_links:null,date)]:
      q.kind==='commitment_check'?[await promiseDialog(promise(q.target_id),date)]:
      q.kind==='commitment_update'?[updateDialog(q,date)]:null;
    if(shown) {
      // One question shows at a time, so the dialog says how many are left before the day can close.
      const left=`<p class="closing-step">${date===data.date?'終業前の確認':e(shortDay(date))+' の確認'} ・ 残り ${view.questions.length}件</p>`;
      const mark=()=>{
        $('fields').insertAdjacentHTML('afterbegin',left);
        // Coming back from a reply draft draws the question again.
        const action=$('task-action'), again=action?.reopen;
        if(again) action.reopen=()=>{ again(); mark(); };
      };
      mark();
      return;
    }
  }
  if(view.closed) { $('editor').close(); await refresh(); notify('すでに終了しています'); return; }
  dialog(date===data.date?'今日の記録を確定':'この日の記録を確定',
    submissionPanel(view.submission_checks,false,date)+`<p>${e(date)} の日誌を保存します。終了後はこの日の仕事を変更できません。</p>`,'この日を終了',async()=>{
    const result=await api('close',{date,confirmed:true});
    await refresh();
    if(result.pending_count) return closure(date);
    if(date===data.date) {
      afterCloseFocus=$('pending-submit');
      window.scrollTo(0,0);
    }
    $('editor').close();
    notify('日誌を保存しました');
  });
  const panel=$('fields').querySelector('[data-close-date]');
  if(panel) panel.checks=view.submission_checks;
}

const undoFinish = id => btn('reopen','元に戻す',id);
let timer;
async function act(action,id,row) {
  if(action.startsWith('reply-')) return replyAction(action,id);
  if(action.startsWith('forecast-')) return forecastAction(action,id);
  if(action.startsWith('report-')) return reportAction(action,id);
  if(action.startsWith('insights-')) return insightsAction(action,id);
  if(action.startsWith('decisions-')) return decisionsAction(action,id);
  if(action.startsWith('jobs-')) return jobsAction(action,id);
  if(action.startsWith('timing-')) return timingAction(action,id);
  const t=task(id);
  switch(action) {
    case 'onboard': $('editor').close(); goTo('settings'); return refresh();
    case 'page': return showPage(id);
    case 'sync': {
      const p=data.privacy;
      const live=p.sources.filter(k=>!k.startsWith('web-')).map(k=>sources[k]);
      return dialog('取込元を確認',`<p>このPCの inbox フォルダにある議事録を読み込みます。</p>
        <p>外部の取込元　${e(live.join('、')||'なし')}</p>
        <p>AI 送信先　${e(p.ai_endpoint||'なし')} ・ 本文送信　${p.body?'許可':'無効'}</p>
        <small>${p.ai_endpoint?e(data.notice):''}取込後、既存の判断ルールが適用される場合があります。ブラウザ経由の取込は個別に実行してください。</small>`,
        '取り込む',async()=>{
          $('submit').textContent='取込中…';
          try {
            const r=await api('sync',{permissions:p,confirmed:true});
            await refresh();
            const labels={success:'成功',partial:'一部取得',failed:'取得失敗',unavailable:'利用不可'};
            dialog('取込結果',r.sources.map(s=>`<div class="item"><div class="title"><strong>${e(sources[s.name]||s.name)}　${e(labels[s.status]||s.status)}</strong>
              <small>新しい候補 ${s.candidates_added}件 ・ 予定 ${s.events}件 ・ ファイル ${s.files_processed}件</small>
              ${s.error?`<small class="danger">${e(s.error)}</small>`:''}</div></div>`).join('')||empty('取込元がありません。設定と inbox フォルダをご確認ください。'),
              '閉じる',()=>$('editor').close());
          } finally { if($('submit').textContent==='取込中…') $('submit').textContent='取り込む'; }
        });
    }
    case 'refresh': releaseRows(); await refresh(); notify('更新しました'); return;
    case 'new': return newTask();
    case 'preview-entry': return previewEntry();
    case 'register-line': return registerLine();
    case 'undo-entry': return undoEntry(id);
    case 'compare': return compareEntry();
    case 'resume-entry': return restoreEntry(heldEntries.get(id));
    case 'discard-entry': return discardEntry(id);
    case 'compare-candidate': return impactDialog(id);
    case 'delivery': return deliveryDialog(id);
    case 'delivery-for-task': return deliveryDialog('',id);
    case 'delivery-for-request': return deliveryDialog('','',id);
    case 'delivery-submit': return deliverySubmit(id);
    case 'delivery-check': return deliveryCheck(id);
    case 'candidate-delivery': return candidateDeliveryDialog(id);
    case 'choose-delivery':
      $('form').elements.delivery_id.value=id;
      $('form').elements.delivery_id.dispatchEvent(new Event('input',{bubbles:true}));
      $('form').elements.delivery_id.focus();
      return;
    case 'replan': await refresh(); return replanDialog();
    case 'estimate':
      return dialog('残り時間を見積もる',`<p>${e(t.title)}</p>${input('minutes','残りの作業時間（分）',`type="number" min="1" max="10080" required value="${e(t.estimate_min)}"`)}`,
        '保存して再計算',async f=>{
          await change('adjust_estimate',{id,state:t.state,previous_min:t.estimate_min,estimate_min:Number(f.minutes)},'見積を更新しました');
          replanDialog();
        });
    case 'quick': return switchEntry('quick');
    case 'new-wait': return id?newWait(id):switchEntry('wait');
    case 'edit-task': return taskDialog(t,data.blockers[id]);
    case 'promise': return promiseDialog(promise(id));
    case 'edit-requirements': return editRequirements(id);
    case 'calendar': return calendarDialog(id||data.date);
    case 'reply': {
      const c=promise(id),op_id=newId(),occurred_at=new Date().toISOString();
      return dialog('返答を記録',`<p>${e(c.counterparty)} / ${e(c.request)}</p>${replyChoice(c)}${evidence}
        <details><summary>以前に届いた返答を記録</summary>
        ${input('arrival','実際の受領日時（空欄なら今）',`type="datetime-local" max="${localInput(new Date())}"`)}</details>`,'返答を確認して記録',
        f=>change('record_reply',{op_id,occurred_at:f.arrival?new Date(f.arrival).toISOString():occurred_at,
          evidence:f.evidence,received_items:readReplyItems(c),confirmed:true,commitment_id:c.id,expected_revision:c.revision},'返答を記録しました'));
    }
    case 'draft': {
      const result=await api('followup_draft',{commitment_id:id});
      return dialog('催促文の下書き',`<p>未送信です。相手からの連絡を確認してからご利用ください。</p>
        <textarea id="draft" rows="8" aria-label="催促文">${e(result.draft)}</textarea>`,'コピー',async()=>{
          await navigator.clipboard.writeText($('draft').value); $('editor').close(); notify('コピーしました。送信はしていません');
        });
    }
    case 'update': return updateDialog(updates().find(q=>q.target_id===id));
    case 'start': return change('start_task',{id},'着手しました');
    case 'start-registered':
      if(id!==registration?.task?.id) return refresh();
      try { return await change('start_task',{id,expected_plan_date:data.date},'着手しました'); }
      catch(err) { await refresh(); throw err; }
    case 'plan-registered':
      return change('schedule_task',{id,date:data.date},'今日の予定に入れました',t=>{registration={task:t};});
    case 'more-entry': return newTask();
    case 'done': holdRows(id); return change('finish_task',{id},`「${t.title}」を完了しました`,null,row?'':undoFinish(id));
    case 'reopen': return change('reopen_task',{id},`「${t?.title??'仕事'}」を完了前に戻しました`);
    case 'plan': return showPlan(id);
    case 'preview-day': await refresh(); return dayPreview();
    case 'resume': return resumeTask(id);
    case 'closure': return closure(id);
    case 'accept': case 'backlog':
      return change('accept_candidate',{id,backlog:action==='backlog'},'候補を採用しました');
    case 'reject': return ask('候補を却下しますか',data.candidates.find(c=>c.id===id).title,'却下する',()=>change('reject_candidate',{id},'却下しました'));
    case 'schedule': return change('schedule_task',{id,date:data.date},'予定に入れました');
    case 'edit-rule': return editRule(id);
    case 'good': case 'bad': {
      const correct=action==='good';
      return ask('判断の評価',correct?'正しかったと記録します。':'誤りと記録します。ルールの変更は「修正」から行えます。',
        '評価を記録',()=>change('review_decision',{activity_id:id,correct,confirmed:true},'評価を保存しました'));
    }
    case 'snooze': return change('snooze',{minutes:Number(id)},'通知の休止を更新しました');
    case 'later': return reserveReminder(promise(id));
    case 'next-check':
      $('decision').value='defer';
      $('decision').dispatchEvent(new Event('change',{bubbles:true}));
      $('form').elements.next.focus();
      return;
    case 'save': case 'local': return saveSettings(action==='local');
    case 'note': {
      const {from,note}=weeklyView;
      return dialog('振り返りメモ',`<label>${e(from)} の週<textarea name="note" rows="5" required>${e(note)}</textarea></label>`,
        'メモを保存',f=>change('save_retro_note',{date:from,note:f.note,previous_note:note,confirmed:true},'メモを保存しました'));
    }
    case 'week': {
      const [day,n]=id.split('|'),d=new Date(day+'T12:00:00');
      d.setDate(d.getDate()+Number(n)); reviewDate=localInput(d).slice(0,10); return refresh();
    }
    case 'quit':
      return ask('画面を終了しますか','この画面への接続を停止します。保存した記録は残ります。'+
        (reportEdited()&&reportCopied!==reportText?'報告の編集内容は保存されません。必要なら終了前にコピーしてください。':''),'終了する',async()=>{
        // The refresh stops once the server has answered. A request that got no answer leaves the page running.
        await api('shutdown'); clearInterval(timer); sessionStorage.removeItem('session');
        document.body.innerHTML='<main>Dayloop を終了しました。タブを閉じてください。</main>';
      });
  }
}
let lastShift={at:-Infinity};
const followUp={done:'reopen',reopen:'done',start:'edit-task'};
const shifts=[...Object.keys(followUp),'register-line','undo-entry'];
document.addEventListener('keydown',event=>{
  if(event.repeat&&event.key==='Enter'&&event.target.closest('#body :is(button,summary)')) event.preventDefault();
});
document.addEventListener('click',event=>{
  const b=event.target.closest('button[data-do]');
  if(!b) return;
  if(b.dataset.do==='cancel') { cancelDialog(); return; }
  if(!drawn&&b.dataset.do==='refresh') { start(); return; }
  if(!data) return;
  const {do:action,id=''}=b.dataset;
  // These actions put another button under the pointer. A double click must not press it.
  const {timeStamp:at,clientX:x,clientY:y}=event;
  if(event.detail&&at-lastShift.at<lastShift.hold&&Math.hypot(x-lastShift.x,y-lastShift.y)<12) return;
  // Finishing a task moves the next one's circle here, so that wait is longer.
  if(shifts.includes(action)) lastShift={at,x,y,hold:action==='done'?1500:600};
  const openRows=()=>[...document.querySelectorAll('.item.task [data-do=edit-task]')];
  const order=openRows().map(x=>x.dataset.id), place=order.indexOf(id);
  const rowTop=()=>[...document.querySelectorAll('[data-task]')].find(r=>r.dataset.task===id)?.getBoundingClientRect().top;
  const top=b.closest('[data-task]')&&rowTop();
  exclusive(()=>act(action,id,b.closest('[data-task]')),b).then(()=>{
    if(top!=null&&followUp[action]&&rowTop()!=null) {
      // The guidance card above can change its height. Keep the rows under the pointer.
      window.scrollBy({top:rowTop()-top,behavior:'instant'});
      if(action==='done'&&Math.abs(rowTop()-top)<3) lastShift.hold=0;
    }
    if(event.detail||!followUp[action]||b.isConnected||$('editor').open) return;
    if(action==='done') {
      // Not the next circle: a second Enter would finish that task too.
      const near=[...order.slice(place+1),...order.slice(0,Math.max(place,0)).reverse()];
      const rows=openRows(), following=near.map(x=>rows.find(r=>r.dataset.id===x)).find(Boolean);
      const undo=document.querySelector(`.item.task [data-do=reopen][data-id="${CSS.escape(id)}"]`);
      return (following||undo?.closest('details:not([open])')?.querySelector('summary')||undo)?.focus();
    }
    const next=[...document.querySelectorAll('.item.task button')].filter(x=>x.dataset.id===id);
    (next.find(x=>x.dataset.do===followUp[action])||next[0])?.focus();
  });
});
document.addEventListener('change',event=>{
  if(event.target.id==='ai') {
    $('bodyShare').disabled=!event.target.checked;
    if(!event.target.checked) $('bodyShare').checked=false;
  }
  if(event.target.id==='decision') {
    for(const field of [$('form').elements.next,$('form').elements.reply_due].filter(Boolean)) {
      field.disabled=field.parentElement.hidden=event.target.value!=='defer';
    }
  }
});
// Shows the page for the first time. Until that has worked, the refresh button and the timer try it again.
let starting=false;
async function start() {
  if(starting) return;
  starting=true;
  try {
    await refresh();
    // A newer refresh can have overtaken this one before anything was shown.
    if(drawn&&!$('editor').open) introduce();
  } catch(err) {
    if(!drawn) $('body').textContent='読み込めませんでした。更新ボタンでもう一度読み込めます。直らない場合は Dayloop を開き直してください。';
    if(!outdated) issue(err);
  } finally { starting=false; }
}
function introduce() {
  if(!data.initialized&&!data.demo&&!data.tasks.length&&!data.commitments.length&&!data.backlog.length&&!data.candidates.length&&!data.portfolio.deliveries.length) {
    dialog('Dayloop を始める',`<h3>このPCで仕事を管理します</h3>
      <p>最初は外部サービスやAIに接続しません。後から設定で変更できます。</p>
      <p class="muted">① 今日の仕事を登録　② 依頼の返答を確認　③ 終業前に日誌を保存</p>
      ${btn('onboard','業務連携・AI 支援の範囲を選ぶ','','plain')}`,'ローカルで始める',
      ()=>change('permissions',{confirmed:true,settings:{sources:[],ai_endpoint:null,body:false}},'ローカルで開始しました'));
  }
}
$('refresh').innerHTML=icon('refresh');
start();
const heldFold = () => document.activeElement?.matches('.fold-toggle')?document.activeElement.closest('.fold').id:null;
timer=setInterval(async()=>{
  if(busy||refreshing||document.hidden) return;
  if(!drawn) return start();
  if($('editor').open&&$('reminder-notice')) return updateMonitor($('reminder-notice'));
  if($('editor').open||!['today','wait'].includes(page)||document.activeElement?.closest('#body')&&!heldFold()) return;
  refreshing=true;
  const held=heldFold();
  try {
    await refresh(true);
    if(held&&document.activeElement===document.body) $(held)?.querySelector('.fold-toggle').focus({preventScroll:true});
  } catch(err) { setOutdated(err.message); } // A fault in drawing the day leaves the old one on the page as well.
  finally { refreshing=false; }
},30000);

let ruleView;
const ruleNames={title:'件名',situation:'状況',sender:'送信者',order:'優先順',step:'取込手順'};
const choices={ask:'毎回確認',start:'着手',today:'今日に追加',backlog:'未計画へ',not_done:'未完了',done:'完了の記録（自動適用なし）',drop:'取り下げ',carry:'持ち越し',shelve:'保留',reject:'却下'};
function choiceText(kind,v) {
  if(kind==='order') return '優先　'+v;
  return Object.hasOwn(choices,v)?choices[v]:v;
}
function ruleKey(x) {
  return x.kind==='order'?x.key.replace('\n',' / '):x.key;
}
function rulesPage(view) {
  ruleView=view;
  const m=view.metrics;
  const item=(r,active)=>`<div class="item">
    <div class="title"><small>${e(ruleNames[r.kind]||r.kind)} ・ ${e(fmt(r.updated_at))} ・ 記録 ${r.support}回</small>
    <strong>${e(ruleKey(r))}</strong><span>${e(choiceText(r.kind,r.choice))}${active&&['sender','situation'].includes(r.kind)?(r.automatic?' ・ 自動適用あり':' ・ 自動適用なし'):''}</span>
    ${r.reason?`<small>理由　${e(r.reason)}</small>`:''}</div>
    ${active&&r.options.length?btn('edit-rule','修正',r.edge_id):''}</div>`;
  const active=view.rules.filter(r=>!['step','situation'].includes(r.kind));
  const advanced=view.rules.filter(r=>['step','situation'].includes(r.kind));
  const events=view.activity.map(a=>`<div class="item"><div class="title">
    <small>${e(fmt(a.at))} ・ ${e(({jev:'Jev',reuse:'再利用',edit:'本人修正'})[a.origin])}
    ${a.confidence==null?'':' ・ 確信度 '+Math.round(a.confidence*100)+'%'}</small>
    <strong>${e(ruleKey(a))}</strong>${e(choiceText(a.kind,a.choice))}　${e(a.reason||'')}</div>
    ${a.origin==='edit'?'':a.correct===null?btn('good','正しい',a.id)+btn('bad','誤り',a.id):badge(a.correct?'正しい':'誤り',!a.correct)}</div>`);
  return `<div class="stats">${stat('今週の再利用',m.reuse+'件')}${stat('Jev の適用',m.jev+'件')}${stat('本人による修正',m.edit+'件')}${stat('評価済みのうち誤り',m.reviewed?m.incorrect+' / '+m.reviewed:'未評価')}</div>
    <div class="layout"><div class="column"><section><h2>学習した判断</h2>
    <p class="muted">修正は次回の判断から反映されます。「毎回確認」を選ぶと自動適用を止められます。</p>
    ${active.map(r=>item(r,true)).join('')||empty('まだ学習した判断はありません。')}
    <details><summary>状況別の判断・取込手順（${advanced.length}）</summary>${advanced.map(r=>item(r,true)).join('')}</details>
    <details><summary>過去の判断（${view.inactive.length}）</summary>${view.inactive.map(r=>item(r,false)).join('')}</details>
    </section></div><section><h2>適用履歴</h2><small>記録開始後の直近100件。確信度は正答率を表しません。</small>
    ${events.join('')||empty('自動適用や修正の記録はありません。')}</section></div>`;
}
function editRule(id) {
  const r=ruleView.rules.find(x=>x.edge_id===id);
  const opts=r.options.filter(v=>v!==r.choice).map(v=>`<option value="${e(v)}">${e(choiceText(r.kind,v))}</option>`).join('');
  dialog('今後の判断を修正',`<strong>${e(ruleKey(r))}</strong><p>現在　${e(choiceText(r.kind,r.choice))}</p>
    <label>次回からの判断<select name="choice" required><option value="">選んでください</option>${opts}</select></label>
    ${input('reason','変更理由','required maxlength="250"')}
    <small>${['sender','situation'].includes(r.kind)?'「毎回確認」以外を選ぶと、件名が違ってもこの条件に一致する仕事へ自動適用します。':''}過去の仕事や日誌は変更しません。</small>`,
    '修正を確定',f=>change('edit_rule',{edge_id:r.edge_id,support:r.support,confirmed:true,choice:f.choice,reason:f.reason},'今後の判断を修正しました'));
}
