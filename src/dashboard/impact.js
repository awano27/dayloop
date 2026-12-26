'use strict';

function impactEntry() {
  if(closed()) return '';
  const c=data.demo && data.candidates.find(x=>x.source_ref==='sample:review');
  if(c) return `<section class="consult"><div class="eyebrow">15時に届いた相談</div>
    <h3>${e(c.entry?.title||c.title)}</h3><p>「16時までにお願いできますか」</p>
    ${btn('compare-candidate','4つの案を比較する',c.id,'primary')}</section>`;
  return '';
}
function impactDeliveryChoice(candidate) {
  const choices=openDeliveries();
  const hints=(data.portfolio.suggestions[candidate.id]||[]).map(h=>{
    const d=choices.find(item=>item.id===h.delivery_id);
    return d?`<small>候補　${e(deliveryTitle(d))} ・ ${e(deliveryShort(d.id))}　${e(h.reason)}</small>`:'';
  });
  return `${deliverySelect()}${hints.join('')}`;
}
const choiceNames={decline:'辞退',full:'全件',brief:'要点のみ',later:'時刻を相談'};
function impactDeadline(d,o) {
  const diff=o.affected.find(x=>x.id===d.id);
  const alert=['late','buffer','unknown','verify'].includes(d.status);
  const outcome=d.late_min>0?d.late_min+'分遅延':
    ({late:'枠に収まりません',buffer:'予備不足',unknown:'未判定',verify:'提出要確認'})[d.status]||'期限内';
  const change=diff?.before && diff.before!==d.finish?diff.before+' → ':'';
  return `<span class="impact-line">
    <strong>${e(d.recipient)} / ${e(d.artifact)}</strong>　${e(fmt(d.deadline))} 期限
    <span class="${alert?'danger':''}">${e(change)}${e(d.finish || '—')}　${e(outcome)}</span>
    ${d.latest?`<small>最終受領 ${e(d.latest)}</small>`:''}
    ${d.waiting_for.length?`<small>${e(d.waiting_for.join('、'))}待ち</small>`:''}
    ${d.notes.length?`<small>${e(d.notes.join('、'))}</small>`:''}
  </span>`;
}
function impactCard(o,view) {
  const timed=o.choice!=='decline';
  return `<label data-choice="${e(o.choice)}" class="impact-card">
    <span><input type="radio" name="choice" value="${e(o.choice)}">${choiceNames[o.choice]}
    ${o.choice===view.recommended && o.safe?badge('おすすめ'):''}</span>
    <span class="impact-time">${timed?e(o.start+'〜'+(o.end||'翌日')+' ・ '+o.minutes+'分'):'元の計画'}</span>
    ${timed?`<span class="answer-difference ${o.answer_late_min?'danger':''}">回答 ${e(o.end||'翌日')} ・ ${o.answer_late_min?o.answer_late_min+'分超過':o.reason||view.provisional?'要確認':'希望内'}</span>`:''}
    ${o.reason?`<span class="danger">${e(o.reason)}</span>`:''}
    ${o.deadlines.map(d=>impactDeadline(d,o)).join('')}
    ${o.displaced.map(t=>`<small class="danger">枠から外れる仕事　${e(t)}</small>`).join('')}
    ${o.uncertain.map(s=>`<small class="danger">${e(s)}</small>`).join('')}
    ${o.risk&&!o.reason&&!o.deadlines.length?'<small class="danger">既存の予定に要確認事項あり</small>':''}
  </label>`;
}
function impactAssumptions(assumptions) {
  return assumptions.map(t=>{
    return `<div class="cols" data-hypothesis="${e(t.id)}">
      ${input('minutes',t.title+'（分）',`type="number" min="1" max="10080" value="${e(t.estimate_min)}"`)}
      ${t.waiting?input('ready_at','必要情報がそろう時刻',`type="time" value="${e(t.ready_at)}"`):''}
    </div>`;
  }).join('');
}
function readAssumptions() {
  return [...document.querySelectorAll('#impact [data-hypothesis]')].flatMap(row=>{
    const edit={task_id:row.dataset.hypothesis};
    for(const field of row.querySelectorAll('input')) {
      if(field.value===field.defaultValue) continue;
      if(!field.value||!field.checkValidity()) throw Error('仮の時刻と残り時間を確認してください。');
      edit[field.name]=field.name==='minutes'?Number(field.value):field.value;
    }
    return Object.keys(edit).length>1?[edit]:[];
  });
}
async function copyText(field,feedback) {
  try {
    await navigator.clipboard.writeText(field.value);
    feedback.textContent='コピーしました';
  } catch {
    field.focus();
    field.select();
    feedback.textContent='自動コピーできませんでした。選択した本文を Ctrl+C でコピーしてください。';
  }
}
function setSubmit(enabled,label) {
  $('submit').disabled=busy||!enabled;
  $('submit').dataset.disabled=String(!enabled);
  $('submit').textContent=label;
}
async function impactDialog(candidateId,entry={},saved=null) {
  const candidate=candidateId?data.candidates.find(c=>c.id===candidateId):null;
  if(candidateId && !candidate) throw Error('受信箱を更新してください。');
  const raw=candidate?.title||entry.title;
  if(!saved && !entry.original && raw && (candidate||/まで|午前中/.test(raw))) {
    const parsed=candidate?candidate.entry:await api('parse_entry',{text:raw});
    if(parsed?.kind==='task') {
      entry={...parsed,...entry,title:parsed.original?parsed.title:raw,due:entry.due||parsed.due,
        original:entry.original||parsed.original,timing_note:entry.timing_note||parsed.timing_note,
        min:entry.min||parsed.estimate_min,requested_at:entry.requested_at||parsed.requested_at};
    }
  }
  const initial=candidate?.title||entry.title?.trim()||'';
  const minutes=Number(entry.min||30);
  const currentMinute=()=>{
    const now=data.demo?planningNow():new Date();
    return now.getHours()*60+now.getMinutes()+(now.getSeconds()||now.getMilliseconds()?1:0);
  };
  const clock=m=>String(Math.floor(m/60)).padStart(2,'0')+':'+String(m%60).padStart(2,'0');
  const start=Math.min(1437,Math.max(currentMinute(),Number(data.calendar.start.slice(0,2))*60+Number(data.calendar.start.slice(-2))));
  const requested=entry.requested_at?entry.requested_at.split('T'):null;
  const unknown=!requested&&!!entry.timing_note;
  let provisional=saved?.provisional??(!requested||requested[0]!==data.date);
  const when=(k,label,m)=>input(k,label,`type="time" required value="${e(saved?.values[k]??(k==='requested_by'&&(requested||unknown)?(requested?.[1]||''):clock(Math.min(1439,m))))}"`);
  const count=(k,label,m)=>input(k,label,`type="number" required min="1" max="1440" value="${m}"`);
  let assumptionKey='';
  const op_id=saved?.op_id||entry.frame?.flow.id||newId(),edited=saved?.edited||new Map();
  let view,request,delay,sequence=0,choice;
  dialog('依頼を受ける前に',`<div id="impact">
    <details id="impact-inputs" ${provisional||!initial?'open':''}>
      <summary data-initial-focus><span id="impact-summary">${e(initial||'依頼内容')}</span>　条件を確認・変更</summary>
      ${candidate?`<h3>${e(initial)}</h3><small id="impact-origin">出所　${e(deliveryOrigin(candidate))}</small>`:input('title','仕事の名前',`required maxlength="250" value="${e(initial)}"`)}
      ${entry.original&&!candidate?`<small>原文　${e(entry.original)}</small>`:''}
      <div class="impact-fields">
        ${when('start','開始',start)}${when('requested_by','回答希望',start+60)}
        ${count('full_min','全件（分）',minutes)}${count('brief_min','要点（分）',Math.min(15,minutes))}
        ${when('later','変更案の開始',start+90)}
      </div>
      <div class="row">
        ${input('requested_date','回答希望日',`type="date" required value="${e(requested?.[0]||(unknown&&entry.due)||data.date)}"`)}
        <small id="time-note">${e(entry.timing_note||(!requested?'回答希望が未入力です。仮の時刻を直すか、確認してください。':''))}</small>
        <button type="button" class="plain" id="confirm-time" ${provisional&&!unknown?'':'hidden'}>この回答希望で確認</button>
      </div>
      <div class="spread"><small id="impact-calendar"></small><button type="button" class="plain" id="impact-now">今から</button></div>
      ${candidate?impactDeliveryChoice(candidate):entry.delivery_id?`<p>関連する提出　${e(deliveryTitle(deliveryById(entry.delivery_id)))}</p>`:''}
      ${pauseFields()}
      <details id="hypotheses" hidden><summary>提出の仮条件を変える</summary>
        <small>仮条件は試算だけに使います。登録する場合は元の条件に戻してください。</small>
        <div id="impact-assumptions"></div><button type="button" id="reset-assumptions" class="plain">元の条件に戻す</button></details>
    </details>
    <div id="impact-advice" role="status"></div>
    <div class="spread impact-legend"><small id="choice-hint">選ぶと返信案を確認できます。選択だけでは登録されません。</small>
      <button type="button" class="plain" id="recompare">再試算</button></div>
    <div id="impact-result" role="radiogroup" aria-label="4つの対応案" aria-describedby="choice-hint"></div>
    <div id="reply-box" hidden>
      <label><span id="draft-label"></span><textarea id="draft-reply" rows="2" maxlength="4000"></textarea></label>
      <div class="row"><button type="button" id="impact-copy">下書きをコピー</button><small id="copy-state" role="status"></small></div>
      <label id="risk-label" hidden><input type="checkbox" name="risk">遅れや未確認事項を確認し、この条件で登録します</label>
      <label id="agreement-label" hidden><input type="checkbox" name="agreement">変更後の時刻に相手の同意を得ました</label>
      <small id="accept-summary"></small>
    </div>
    ${candidate?'':'<button type="button" class="plain" id="back-entry">新規登録に戻る</button>'}
  </div>`,'案を選んでください',async f=>{
    if(!choice||!view||!request) throw Error('試算した案を選択してください。');
    if(choice.choice==='decline') {
      if(entry.frame) finishEntry(entry.frame.flow);
      return $('editor').close();
    }
    if(candidate && (f.delivery_id||'')!==(request.delivery_id||'')) {
      recalc();
      throw Error('関連する提出が変わりました。案を選び直してください。');
    }
    if(!choice.can_apply || !valid()) throw Error('登録条件を確認してください。');
    try {
      const note=readResumeNote();
      const reply=draft.value;
      await change('work_accept',{request,revision:view.revision,choice:choice.choice,op_id,confirmed:true,
        ...(choice.choice==='later'?{agreed_change:agreement.checked}:{}),
        ...(note?{resume_note:note}:{}),
        ...(choice.risk?{acknowledge_risk:!!f.risk}:{})},'予定を登録しました。返信は未送信です。',
        result=>{
          if(entry.frame) finishEntry(entry.frame.flow);
          retainReply(result,reply);
        });
    } catch(err) {
      if(err.message.includes('再試算') || (candidate && /提出の約束を再表示|候補は変更済み/.test(err.message))) {
        choice=null; view=null; request=null;
        result.replaceChildren(); advice.textContent='台帳または時刻が変わりました。';
        $('reply-box').hidden=true;
        setSubmit(false,'再試算してください');
        $('recompare').focus();
      }
      throw err;
    }
  });
  const root=$('impact'),conditions=$('impact-inputs'),result=$('impact-result'),advice=$('impact-advice');
  const risk=$('risk-label').querySelector('input'),draft=$('draft-reply'),agreement=$('agreement-label').querySelector('input');
  const values=()=>Object.fromEntries(new FormData($('form')));
  function snapshot() {
    let overrides=[];
    try {overrides=readAssumptions();} catch { /* Invalid trial inputs must not prevent going back. */ }
    return {values:values(),overrides,provisional,edited,op_id,
      paused:$('pause-enabled')?.checked,task:$('pause-task')?.value};
  }
  if(entry.frame) dialogBack=Object.assign(()=>returnFromImpact(entry,snapshot(),false),{keepsInput:true});
  const active=()=>root.isConnected&&$('editor').open;
  const draftKey=o=>JSON.stringify([request.delivery_id,o.choice,o.draft]);
  function valid() {
    return choice && (choice.choice==='decline'||(choice.can_apply&&(!choice.risk||risk.checked)&&(choice.choice!=='later'||agreement.checked)));
  }
  function sync() {
    setSubmit(!!valid(),choice?.choice==='decline'?'登録せず閉じる':choice?.can_apply?'この案で今日に登録':
      choice?'この条件では登録できません':'案を選んでください');
  }
  function select(o) {
    choice=o;
    $('reply-box').hidden=false;
    $('jump-reply')?.remove();
    const jump=document.createElement('button');
    jump.type='button';
    jump.id='jump-reply';
    jump.textContent='選んだ案の返信文を確認';
    jump.onclick=()=>{draft.focus(); draft.scrollIntoView({block:'center'});};
    result.querySelector('input:checked').closest('label').after(jump);
    risk.checked=false;
    agreement.checked=false;
    $('agreement-label').hidden=o.choice!=='later'||!o.can_apply;
    $('risk-label').hidden=!o.can_apply||!o.risk;
    $('draft-label').textContent='返信案（'+choiceNames[o.choice]+'）・ 送信しません';
    $('copy-state').textContent='';
    draft.value=edited.get(draftKey(o))??o.draft;
    $('accept-summary').textContent=o.choice==='decline'?'辞退案は登録しません。候補は受信箱に残ります。':
      o.can_apply?'今日の '+o.start+'〜'+o.end+' に登録します。期限日 '+(entry.due||data.date):'この条件では登録できません。上の注意を確認してください。';
    if(candidate && o.can_apply && request.delivery_id && o.choice!=='decline') {
      const d=deliveryById(request.delivery_id);
      $('accept-summary').textContent+='。提出「'+deliveryTitle(d)+' ・ '+deliveryShort(d.id)+'」に関連付けます。';
    }
    sync();
  }
  function recalc(wait=0) {
    clearTimeout(delay);
    const seq=++sequence;
    choice=null; view=null; request=null;
    sync();
    $('warning').textContent='';
    $('reply-box').hidden=true;
    result.replaceChildren();
    advice.textContent='試算しています…';
    delay=setTimeout(async()=>{
      if(!active()) return;
      try {
        const v=values();
        $('impact-summary').textContent=[candidate?.entry?.title||candidate?.title||v.title||'依頼内容',
          v.start+'開始','回答希望 '+(v.requested_date===data.date?'今日':v.requested_date)+' '+(v.requested_by||'未確定')+
          (provisional?'（仮）':'')].join(' ・ ');
        if(!candidate && !v.title?.trim()) throw Error('仕事の名前を入力すると試算できます。');
        if([...conditions.querySelectorAll('input')].some(x=>!x.closest('[data-note]')&&!x.checkValidity())) throw Error('開始時刻、回答希望、所要時間を確認してください。');
        const pause=readPause();
        const overrides=assumptionKey?readAssumptions():saved?.overrides||[];
        const delivery=candidate?v.delivery_id:entry.delivery_id;
        const input={date:data.date,...(candidate?{candidate_id:candidateId}:{title:v.title.trim()}),
          ...(pause?{pause}:{}),
          ...(delivery?{delivery_id:delivery,expected_delivery_revision:candidate?
            Number($('form').elements.delivery_id.selectedOptions[0].dataset.revision):entry.expected_delivery_revision}:{}),
          ...(entry.due?{due:entry.due}:{}),
          start:v.start,requested_by:v.requested_by,requested_date:v.requested_date,provisional,
          later:v.later,full_min:Number(v.full_min),brief_min:Number(v.brief_min),
          ...(overrides.length?{overrides}:{})};
        const response=await api('work_compare',{request:input});
        if(!active()||seq!==sequence) return;
        const cal=response.calendar;
        $('impact-calendar').textContent=[dateLabel(input.date),'終業 '+cal.end,calendarLabels[cal.status],
          ...cal.meetings.map(m=>showEventTime(m.start)+'〜'+showEventTime(m.end))].join(' ・ ');
        if(assumptionKey!==JSON.stringify(response.assumptions)) {
          assumptionKey=JSON.stringify(response.assumptions);
          $('impact-assumptions').innerHTML=impactAssumptions(response.assumptions);
          $('hypotheses').hidden=!response.assumptions.length;
          for(const row of $('impact-assumptions').children) {
            const edit=overrides.find(x=>x.task_id===row.dataset.hypothesis);
            for(const field of row.querySelectorAll('input')) {
              if(edit?.[field.name]!=null) field.value=edit[field.name];
            }
          }
        }
        request=input; view={...response,provisional};
        const short=response.max_safe_min;
        const needsCalendar=!['confirmed','complete'].includes(cal.status);
        const safe=response.options.find(o=>o.choice===response.recommended&&o.safe);
        advice.innerHTML=`<div class="impact-figures">
          <div><small>${v.start===clock(currentMinute())?'今から':e(v.start)+'から'}連続で使える時間</small>
            <strong>${short?'最大'+short+'分':response.warnings.length?'要確認':'条件内の空きなし'}</strong></div>
          <div><small>今日の残り勤務枠（会議を除く）</small>
            <strong>${needsCalendar?'参考 ':''}${response.remaining_min}分</strong></div>
          </div>
          <div class="${!safe||response.warnings.length?'alert':'impact-tip'}">
          <strong>${e(response.recommendation)}</strong>
          ${response.earliest_safe?`<span>先約を守れる全件の最短開始 ${e(response.earliest_safe)}</span>`:''}
          ${response.warnings.map(s=>`<p>${e(s)}</p>`).join('')}
          ${short&&short<input.brief_min?`<button type="button" id="try-short" class="primary">${short}分で再試算</button>`:''}
          ${needsCalendar?'<button type="button" id="check-calendar">勤務枠と予定を確認</button>':''}</div>`;
        const order=['full','brief','later','decline'];
        const rank=o=>o===safe?-1:order.indexOf(o.choice);
        const ordered=[...response.options].sort((a,b)=>rank(a)-rank(b));
        result.innerHTML=ordered.map(o=>impactCard(o,view)).join('');
        if($('try-short')) $('try-short').onclick=()=>{
          $('form').elements.brief_min.value=short;
          recalc();
        };
        if($('check-calendar')) $('check-calendar').onclick=()=>exclusive(()=>{
          const current=snapshot();
          return calendarDialog(data.date,()=>impactDialog(candidateId,entry,current));
        });
      } catch(err) {
        if(active() && seq===sequence) advice.textContent=err.message;
      }
    },wait);
  }
  result.onchange=event=>{
    if(event.target.name==='choice') select(view.options.find(o=>o.choice===event.target.value));
  };
  draft.oninput=()=>{edited.set(draftKey(choice),draft.value); $('copy-state').textContent='';};
  risk.onchange=sync;
  agreement.onchange=sync;
  $('confirm-time').onclick=()=>{
    provisional=false;
    $('confirm-time').hidden=true;
    $('time-note').textContent='';
    recalc();
  };
  $('impact-copy').onclick=()=>copyText(draft,$('copy-state'));
  $('recompare').onclick=()=>recalc();
  $('impact-now').onclick=()=>{
    const fields=$('form').elements, m=Math.min(1437,currentMinute());
    fields.start.value=clock(m);
    if(fields.later.value<=fields.start.value) fields.later.value=clock(Math.min(1439,m+90));
    recalc();
  };
  if($('reset-assumptions')) $('reset-assumptions').onclick=()=>{
    $('hypotheses').querySelectorAll('input').forEach(field=>field.value=field.defaultValue);
    recalc();
  };
  if(!candidate) $('back-entry').onclick=()=>{
    if(entry.frame) return exclusive(()=>returnFromImpact(entry,snapshot(),true));
    const v=values(); newTask({...entry,title:v.title,estimate_min:Number(v.full_min)||entry.min,
      requested_at:provisional?entry.requested_at:v.requested_date+'T'+v.requested_by,timing_note:provisional?entry.timing_note:''});
  };
  bindPause();
  if(saved) {
    if(saved.paused&&$('pause-task')) {
      $('pause-task').value=saved.task;
      $('pause-task').oninput();
      $('pause-enabled').checked=true;
      $('pause-enabled').oninput();
    }
    for(const field of conditions.querySelectorAll('[name]')) {
      if(Object.hasOwn(saved.values,field.name)) field.value=saved.values[field.name];
    }
  }
  conditions.oninput=event=>{
    if(event.target.name==='requested_by'||(event.target.name==='requested_date'&&requested)) {
      provisional=false;
      $('confirm-time').hidden=true;
      $('time-note').textContent='';
    }
    if(!event.target.closest('[data-note]')) recalc(180);
  };
  recalc();
}
