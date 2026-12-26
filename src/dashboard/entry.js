'use strict';

// Draft text is intentionally scoped to this tab and this page load.
let todayLine='', lineComposing=false;
function todayEntry(first) {
  const tag=first?'section':'div';
  return `<${tag} class="today-entry${first?' first-entry':''}">
    ${first?`<div class="spread"><h2>最初の仕事を登録しましょう</h2>${btn('new','項目別に登録','','plain')}</div>`:''}
    <label for="today-line" class="${first?'':'sr-only'}">仕事の名前と、分かれば期限・見積を入力</label>
    <div class="entry-line">
      <input id="today-line" autocomplete="off" maxlength="1000" value="${e(todayLine)}"
        placeholder="${first?'':'仕事を一文で追加　例　'}明日までに見積書を確認する 20分" aria-describedby="line-message">
      <button type="button" data-do="register-line" class="primary">登録</button>
    </div>
    <div class="entry-help"><small id="line-message" role="status">${closed()?'日誌は確定済みです。未計画に登録します。':'Enter でも登録。開始はしません。'}</small>
      ${btn('preview-entry','下書きを確認','','plain')}</div>
    <div id="held-entries"></div>
  </${tag}>`;
}

function bindTodayEntry() {
  const line=$('today-line');
  if(!line) return;
  renderHeldEntries();
  const register=line.nextElementSibling,message=$('line-message');
  const buttons=[register,line.closest('.today-entry').querySelector('[data-do=preview-entry]')];
  const enable=()=>buttons.forEach(b=>{b.disabled=!todayLine.trim();});
  enable();
  const help=message.textContent;
  lineComposing=false;
  line.addEventListener('compositionstart',()=>{lineComposing=true;});
  line.addEventListener('compositionend',()=>{lineComposing=false;});
  line.addEventListener('restored',enable);
  line.oninput=()=>{
    todayLine=line.value;
    if(lineFlow?.fromLine!==todayLine) lineFlow=null;
    enable();
    message.className='';
    message.textContent=help;
  };
  line.onkeydown=event=>{
    if(event.key!=='Enter'||event.isComposing||lineComposing||event.keyCode===229) return;
    event.preventDefault();
    if(!event.repeat&&!register.disabled) register.click();
  };
}

// A retry of an untouched line must reuse its receipt, or a lost reply would
// register it twice. Editing the line starts a new registration.
let lineFlow=null, undoable=null;
function flowForLine(text) {
  if(lineFlow?.fromLine!==text||lineFlow.date!==data.date) lineFlow=newFlow({fromLine:text});
  return lineFlow;
}
function lineProblem(err) {
  $('line-message').textContent=err.message;
  $('line-message').className='danger';
  $('today-line').focus();
}
function openDraft(draft) {
  const flow=flowForLine(draft.fromLine);
  if(draft.kind==='wait') newWait('',draft,flow); else newTask(draft,flow);
}
const heldLine = text => [...heldEntries.values()].find(frame=>frame.flow.fromLine===text);
async function previewEntry() {
  const line=$('today-line'),text=line.value;
  if(!text.trim()) return;
  if(heldLine(text)) return restoreEntry(heldLine(text));
  try {
    const draft=await api('parse_entry',{text});
    if(!line.isConnected||text!==line.value) return;
    draft.fromLine=text;
    openDraft(draft);
  } catch(err) {
    if(line.isConnected&&line.value===text) lineProblem(err);
  }
}
function setLine(text) {
  todayLine=text;
  const line=$('today-line');
  if(!line) return;
  line.value=text;
  line.dispatchEvent(new Event('restored'));
}
// The line empties at once, so the next task can be typed while this one is saved.
async function registerLine() {
  const text=$('today-line').value;
  if(!text.trim()) return;
  if(heldLine(text)) return restoreEntry(heldLine(text));
  const giveBack=()=>setLine(todayLine.trim()?text+' '+todayLine:text);
  setLine('');
  let draft;
  try { draft=await api('parse_entry',{text}); }
  catch(err) { giveBack(); return lineProblem(err); }
  draft.fromLine=text;
  // Only a plain task needs no second look. Anything uncertain opens the draft.
  if(draft.kind!=='task'||draft.timing_note||draft.title.length>250) {
    giveBack();
    return openDraft(draft);
  }
  const flow=flowForLine(text), backlog=closed();
  const args={title:draft.title,estimate_min:draft.estimate_min??null,due:draft.due||null,requested_at:draft.requested_at||null,
    backlog,date:flow.date,op_id:flow.id,confirmed:true};
  const read=[draft.estimate_min?draft.estimate_min+'分':'見積なし',draft.due?dueText(draft.due):'',
    draft.requested_at?'回答希望 '+fmt(draft.requested_at):'',
    !backlog&&data.capacity.calendar_status==='off'?'今日は休業日です':''].filter(Boolean).join('　');
  let saved=false;
  const save=()=>change('work_entry',args,`「${draft.title}」を${backlog?'未計画に':''}登録しました　${read}`,result=>{
    saved=true;
    lineFlow=null;
    undoable={id:flow.id,text,task:result.task.id};
  },btn('undo-entry','取り消す',flow.id));
  try { await save().catch(err=>err.unknown?save():Promise.reject(err)); }
  catch(err) {
    if(!saved) giveBack();
    throw err;
  }
  focusLine();
}
function focusLine() {
  const line=$('today-line');
  if(!line||document.activeElement===line) return;
  line.focus({preventScroll:true});
  line.setSelectionRange(line.value.length,line.value.length);
}
async function undoEntry(id) {
  const entry=undoable?.id===id?undoable:null;
  const taken=()=>{
    if(entry&&!todayLine.trim()) setLine(entry.text);
    undoable=null;
  };
  try { await change('undo_entry',{op_id:id},'登録を取り消しました',taken); }
  catch(err) {
    await refresh();
    if(!entry||task(entry.task)) {
      const lost=err instanceof TypeError||err instanceof SyntaxError;
      return notify(lost?'登録を取り消せませんでした。もう一度お試しください。':err.message,true,lost?btn('undo-entry','取り消す',id):'');
    }
    taken();
    notify('登録を取り消しました');
  }
  focusLine();
}
function clearTodayLine(draft) {
  if(!draft.fromLine||draft.fromLine!==todayLine) return;
  todayLine='';
  const line=$('today-line');
  if(line) { line.value=''; line.oninput(); }
}

// A suspended form owns its live controls (including checkbox selections,
// custom validity and listeners). It is never serialized or shared across tabs.
let entryFrame=null;
const heldEntries=new Map();
function newFlow(draft) {
  return {id:'entry-'+newId(),fromLine:draft.fromLine,date:data.date};
}
function renderHeldEntries() {
  const box=$('held-entries');
  if(!box) return;
  box.innerHTML=[...heldEntries.values()].map(frame=>
    `<div class="row">${btn('resume-entry','入力を再開　'+frame.name,frame.flow.id)}
      ${btn('discard-entry','入力を破棄',frame.flow.id,'plain')}</div>`).join('');
}
function finishEntry(flow) {
  heldEntries.delete(flow.id);
  if(lineFlow?.id===flow.id) lineFlow=null;
  clearTodayLine(flow);
  renderHeldEntries();
  entryFrame=null;
}

// Focus the non-interactive receipt first. A held Enter key cannot start a job.
let registration=null;
function registered(flow,result) {
  finishEntry(flow);
  registration={task:result.task,commitment:result.commitment};
}
function registrationPanel() {
  if(!registration) return '';
  const c=registration.commitment&&promise(registration.commitment.id),t=registration.task&&task(registration.task.id);
  const title=c?.request||t?.title||registration.task?.title;
  let message='',next='';
  if(c) {
    message=c.status==='replied'?`${c.counterparty} から返答あり。内容を確認してください。`:
      `${c.counterparty} からの返答待ちです。${c.next_check?'次の確認は '+fmt(c.next_check)+' です。':''}`;
    next=btn('promise','依頼を確認',c.id);
  } else if(!t||(!isOpen(t)&&t.state!=='backlog')||t.state==='in_progress') {
    message='仕事の状態が変わりました。最新の予定を確認してください。';
    next=btn('page','今日を確認','today');
  } else if(closed()) {
    message='今日の日誌は確定済みです。未計画から次の勤務日に予定を立てられます。';
    next=btn('page','未計画を見る','inbox');
  } else if(isBlocked(t)) {
    message='相手待ちのため、返答を確認してから開始できます。';
    next=btn('page','相手待ちを確認','wait');
  } else if(!t.plan_date) {
    message='未計画です。今日の予定に入れると開始できます。';
    next=btn('plan-registered','今日の予定に入れる',t.id);
  } else if(t.plan_date!==data.date) {
    message='予定日が今日と異なります。予定を確認してください。';
    next=btn('page','見通しを確認','forecast');
  } else if(data.capacity.dependency_notes[t.id]) {
    message='先に完了する仕事があります。';
    next=btn('forecast-dependency','前提を確認',t.id);
  } else if(data.capacity.calendar_status==='off') {
    message='今日は休業日です。勤務枠を確認してください。';
    next=btn('calendar','勤務枠を確認',data.date);
  } else {
    message=[taskMeta(t),'まだ開始していません。'].filter(Boolean).join('　');
    next=btn('start-registered','開始する',t.id,'primary');
  }
  const main=t&&t.id===data.next_task?.id&&(!data.brief.decision||data.brief.decision.kind==='next');
  return `<section tabindex="-1" id="registration-result" class="${main?'focus':''}" aria-labelledby="registered-title">
    <div class="eyebrow">${c?'相手待ち':'仕事'}を登録しました</div>
    <h2 id="registered-title">${e(title)}</h2><p>${e(message)}</p>
    <div class="row">${next}${btn('more-entry','続けて登録')}
      ${main?btn('new-wait','相手待ち',t.id):''}</div></section>`;
}
function discardEntry(id) {
  const frame=entryFrame||heldEntries.get(id);
  if(!frame) return;
  const open=$('editor').open;
  finishEntry(frame.flow);
  if(open) $('editor').close();
  notify('入力を破棄しました。台帳は変わりません。');
}
function bindEntry(mode,flow,parent,draft={}) {
  entryFrame={mode,flow,parent,draft,children:new Map()};
  dialogBack=leaveEntry;
  $('fields').insertAdjacentHTML('beforeend',`<div class="spread draft-controls">
    <small>${parent?'キャンセルで元の入力に戻ります。':'キャンセルでこのタブに一時保存します。'}再読込で消えます。</small>
    ${btn('discard-entry','入力を破棄',flow.id,'plain')}</div>`);
}
function rememberEntryFocus(field) {
  if(!entryFrame||!$('fields').contains(field)||!field.matches('input,textarea,select')) return;
  entryFrame.focus={field,start:field.selectionStart,end:field.selectionEnd};
}
$('fields').addEventListener('focusout',event=>rememberEntryFocus(event.target));
function suspendEntry() {
  const frame=entryFrame;
  if(!frame) return null;
  rememberEntryFocus(document.activeElement);
  const fields=Object.fromEntries(new FormData($('form')));
  Object.assign(frame,{nodes:[...$('fields').childNodes],fields,save:submitDialog,scroll:$('editor').scrollTop,
    title:$('dialog-title').textContent,label:$('submit').textContent,
    name:(fields.title||fields.text||fields.request||fields.who||'').trim().slice(0,48)});
  return frame;
}
function restoreEntry(frame) {
  if(!frame) return;
  const {nodes,title,label,save,focus,scroll}=frame;
  dialog(title,'',label,save,leaveEntry);
  entryFrame=frame;
  $('fields').replaceChildren(...nodes);
  if(frame.mode==='task'&&closed()) {
    const backlog=$('form').elements.backlog;
    backlog.checked=backlog.disabled=true;
    $('fields').querySelector('[data-do=compare]')?.remove();
  }
  const target=focus?.field?.isConnected?focus.field:$('fields').querySelector('input,textarea');
  $('editor').scrollTop=scroll;
  target?.focus({preventScroll:true});
  if(focus?.start!=null&&target===focus.field) target.setSelectionRange(focus.start,focus.end);
}
function leaveEntry() {
  const frame=suspendEntry();
  if(frame.parent) {
    frame.parent.children.set(frame.mode,frame);
    return restoreEntry(frame.parent);
  }
  if(frame.name||frame.children.size||frame.fields.min||frame.fields.due||frame.fields.requested_at||
    frame.fields.delivery_id||frame.fields.backlog||frame.fields.evidence) {
    heldEntries.set(frame.flow.id,frame);
    renderHeldEntries();
    notify('このタブの「今日」から入力を再開できます。');
  }
  entryFrame=null;
  $('editor').close();
}
async function switchEntry(mode) {
  if(mode==='quick') await verifyEntryDelivery();
  const parent=suspendEntry();
  if(parent?.children.has(mode)) return restoreEntry(parent.children.get(mode));
  if(mode==='quick') return quickDialog(parent);
  return newWait('',{},parent?.flow,parent);
}
function confirmParsed(draft,parent) {
  const source=parent.parent;
  const previous=source?.raw||source?.draft.original||source?.flow.fromLine;
  if(source?.mode==='task'&&previous&&parent.fields.text.trim()===previous.trim()) {
    // Reading the original again must not undo corrections in the task form.
    source.children.set('quick',parent);
    return restoreEntry(source);
  }
  const original=parent.parent?.fields||{};
  const prior=parent.children.get(draft.kind);
  const defaults={min:String(draft.estimate_min??original.min??''),due:draft.due??original.due??'',
    requested_at:draft.requested_at??(draft.timing_note?'':original.requested_at||''),
    delivery_id:original.delivery_id||'',backlog:!!original.backlog};
  if(prior&&prior.raw===parent.fields.text) {
    restoreEntry(prior);
    if(draft.kind==='wait') return;
    // Keep edits made here. Only fields still equal to their inherited defaults
    // should follow a later correction in the original form.
    for(const [key,value] of Object.entries(defaults)) {
      const field=$('form').elements.namedItem(key);
      if(!field||field.disabled||value===prior.defaults[key]) continue;
      const prop=field.type==='checkbox'?'checked':'value';
      if(field[prop]!==prior.defaults[key]) continue;
      field[prop]=value;
      field.dispatchEvent(new Event('input'));
    }
    prior.defaults=defaults;
    return;
  }
  if(draft.kind==='wait') newWait('',draft,parent.flow,parent);
  else newTask({...draft,...defaults,estimate_min:defaults.min},parent.flow,parent);
  entryFrame.raw=parent.fields.text;
  entryFrame.defaults=defaults;
}
async function verifyEntryDelivery() {
  const field=$('form').elements.delivery_id;
  if(!field?.value) {
    if(field&&!field.reportValidity()) throw Error('関連する提出を選び直してください。');
    return;
  }
  const id=field.value,revision=Number(field.selectedOptions[0]?.dataset.revision);
  const latest=await api('work_portfolio');
  if(!field.isConnected||field.value!==id) throw Error('関連する提出をもう一度確認してください。');
  if(latest.deliveries.some(d=>d.id===id&&d.status==='open'&&d.revision===revision)) return revision;
  data.portfolio=latest;
  field.innerHTML='<option disabled selected value="">変更されたため選び直してください</option>'+
    '<option value="">関連付けなし</option>'+openDeliveries().map(deliveryOption).join('');
  const message='関連する提出が変更されました。提出先と案件を確認し、選び直してください。';
  field.setCustomValidity(message);
  field.addEventListener('input',()=>field.setCustomValidity(''),{once:true});
  $('delivery-hints')?.replaceChildren();
  field.focus();
  throw Error(message);
}
async function compareEntry() {
  const expected_delivery_revision=await verifyEntryDelivery();
  const frame=suspendEntry();
  const f=frame.fields;
  const prior=frame.impact;
  if(prior) {
    if(prior.parent.title!==f.title) delete prior.values.title;
    if(prior.parent.min!==f.min) delete prior.values.full_min;
    if(prior.parent.requested_at!==f.requested_at) {
      delete prior.values.requested_date;
      delete prior.values.requested_by;
      prior.provisional=undefined;
    }
  }
  return impactDialog('',{...f,frame,expected_delivery_revision,original:frame.draft.original,
    timing_note:$('entry-note')?.hidden?'':frame.draft.timing_note},prior);
}
function returnFromImpact(entry,details,applyEdits) {
  const {frame}=entry;
  if(!frame) return newTask(entry);
  frame.impact=details;
  restoreEntry(frame);
  const fields=$('form').elements;
  if(applyEdits) {
    const v=details.values;
    fields.title.value=v.title;
    fields.min.value=v.full_min;
    if(!details.provisional&&v.requested_date&&v.requested_by) {
      fields.requested_at.value=v.requested_date+'T'+v.requested_by;
      fields.requested_at.oninput();
    }
    fields.title.dispatchEvent(new Event('input'));
    fields.min.dispatchEvent(new Event('input'));
  }
  // Manual edits in the parent always supersede these values on the next visit.
  frame.impact.parent=Object.fromEntries(new FormData($('form')));
  return verifyEntryDelivery();
}
