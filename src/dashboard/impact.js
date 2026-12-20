'use strict';

function impactEntry() {
  if(closed()) return '';
  const c=data.demo && data.candidates.find(x=>x.source_ref==='sample:review');
  if(c) return `<section class="consult"><div class="eyebrow">15時に届いた相談</div>
    <h3>${e(c.title)}</h3><p>「16時までにお願いできますか」</p>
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
const choiceNames={decline:'引き受けない',full:'全件',brief:'要点のみ',later:'時刻を変更'};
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
    ${o.reason?`<span class="danger">${e(o.reason)}</span>`:''}
    ${o.deadlines.map(d=>impactDeadline(d,o)).join('')}
    ${o.displaced.map(t=>`<small class="danger">枠から外れる仕事　${e(t)}</small>`).join('')}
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
function impactDialog(candidateId,entry={}) {
  const candidate=candidateId?data.candidates.find(c=>c.id===candidateId):null;
  if(candidateId && !candidate) throw Error('受信箱を更新してください。');
  const initial=candidate?.title||entry.title?.trim()||'';
  const minutes=Number(entry.min||30);
  const currentMinute=()=>{
    const now=data.demo?planningNow():new Date();
    return now.getHours()*60+now.getMinutes()+(now.getSeconds()||now.getMilliseconds()?1:0);
  };
  const clock=m=>String(Math.floor(m/60)).padStart(2,'0')+':'+String(m%60).padStart(2,'0');
  const start=Math.min(1437,Math.max(currentMinute(),Number(data.calendar.start.slice(0,2))*60+Number(data.calendar.start.slice(-2))));
  const when=(k,label,m)=>input(k,label,`type="time" required value="${clock(Math.min(1439,m))}"`);
  const count=(k,label,m)=>input(k,label,`type="number" required min="1" max="1440" value="${m}"`);
  let assumptionKey='';
  const op_id=newId(),edited=new Map();
  let view,request,delay,sequence=0,choice;
  dialog('依頼を受ける前に',`<div id="impact">
    <div id="impact-inputs">
      ${candidate?`<h3>${e(initial)}</h3><small id="impact-origin">出所　${e(deliveryOrigin(candidate))}</small>`:input('title','仕事の名前',`required maxlength="250" value="${e(initial)}"`)}
      <div class="impact-fields">
        ${when('start','開始',start)}${when('requested_by','回答希望',start+60)}
        ${count('full_min','全件（分）',minutes)}${count('brief_min','要点（分）',Math.min(15,minutes))}
        ${when('later','変更案の開始',start+90)}
      </div>
      <div class="spread"><small id="impact-calendar"></small><button type="button" class="plain" id="impact-now">今から</button></div>
      ${candidate?impactDeliveryChoice(candidate):entry.delivery_id?`<p>関連する提出　${e(deliveryTitle(deliveryById(entry.delivery_id)))}</p>`:''}
      ${pauseFields()}
      <details id="hypotheses" hidden><summary>提出の仮条件を変える</summary>
        <small>仮条件は試算だけに使います。登録する場合は元の条件に戻してください。</small>
        <div id="impact-assumptions"></div><button type="button" id="reset-assumptions" class="plain">元の条件に戻す</button></details>
    </div>
    <div class="spread"><small>案を選んで登録するまで台帳は変わりません。</small>
      <button type="button" class="plain" id="recompare">再試算</button></div>
    <div id="impact-advice" role="status"></div>
    <div id="impact-result"></div>
    <div id="reply-box" hidden>
      <label><span id="draft-label"></span><textarea id="draft-reply" rows="2" maxlength="4000"></textarea></label>
      <div class="row"><button type="button" id="impact-copy">下書きをコピー</button><small id="copy-state" role="status"></small></div>
      <label id="risk-label" hidden><input type="checkbox" name="risk">遅れや未確認事項を確認し、この条件で登録します</label>
      <small id="accept-summary"></small>
    </div>
    ${candidate?'':'<button type="button" class="plain" id="back-entry">新規登録に戻る</button>'}
  </div>`,'案を選んでください',async f=>{
    if(!choice||!view||!request) throw Error('試算した案を選択してください。');
    if(choice.choice==='decline') return $('editor').close();
    if(candidate && (f.delivery_id||'')!==(request.delivery_id||'')) {
      recalc();
      throw Error('関連する提出が変わりました。案を選び直してください。');
    }
    if(!choice.can_apply || !valid()) throw Error('登録条件を確認してください。');
    try {
      const note=readResumeNote();
      await change('work_accept',{request,revision:view.revision,choice:choice.choice,op_id,confirmed:true,
        ...(note?{resume_note:note}:{}),
        ...(choice.risk?{acknowledge_risk:!!f.risk}:{})},'今日の予定に追加しました。返信は送信していません。');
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
  const risk=$('risk-label').querySelector('input'),draft=$('draft-reply');
  const values=()=>Object.fromEntries(new FormData($('form')));
  const active=()=>root.isConnected&&$('editor').open;
  const draftKey=o=>JSON.stringify([request.delivery_id,o.draft]);
  function valid() {
    return choice && (choice.choice==='decline'||(choice.can_apply&&(!choice.risk||risk.checked)));
  }
  function sync() {
    setSubmit(!!valid(),choice?.choice==='decline'?'登録せず閉じる':choice?.can_apply?'この案で今日に登録':
      choice?'この条件では登録できません':'案を選んでください');
  }
  function select(o) {
    choice=o;
    $('reply-box').hidden=false;
    risk.checked=false;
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
        if(!candidate && !v.title?.trim()) throw Error('仕事の名前を入力すると試算できます。');
        if([...conditions.querySelectorAll('input')].some(x=>!x.closest('[data-note]')&&!x.checkValidity())) throw Error('開始時刻、回答希望、所要時間を確認してください。');
        const pause=readPause();
        const overrides=readAssumptions();
        const delivery=candidate?v.delivery_id:entry.delivery_id;
        const input={date:data.date,...(candidate?{candidate_id:candidateId}:{title:v.title.trim()}),
          ...(pause?{pause}:{}),
          ...(delivery?{delivery_id:delivery}:{}),...(entry.due?{due:entry.due}:{}),
          start:v.start,requested_by:v.requested_by,later:v.later,full_min:Number(v.full_min),brief_min:Number(v.brief_min),
          ...(overrides.length?{overrides}:{})};
        const response=await api('work_compare',{request:input});
        if(!active()||seq!==sequence) return;
        if(candidate && delivery && response.source_revision!==data.revision) {
          // A retry can see a newer ledger than this selector, including a
          // reassignment to another project with the same recipient and title.
          const latest=await api('work_portfolio');
          if(!active()||seq!==sequence) return;
          const selected=latest.deliveries.find(d=>d.id===delivery&&d.status==='open');
          if(!selected || selected.revision!==deliveryById(delivery).revision) {
            throw Error('関連する提出が変更されました。画面を更新して提出先と案件を確認してください。');
          }
        }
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
        request=input; view=response;
        advice.innerHTML=`<div class="${response.baseline_late||response.warnings.length?'alert':'impact-tip'}">
          <strong>${e(response.recommendation)}</strong>
          ${response.max_safe_min?`<span>今の開始なら最大 ${response.max_safe_min}分</span>`:''}
          ${response.earliest_safe?`<span>全件の最短開始 ${e(response.earliest_safe)}</span>`:''}
          ${response.warnings.map(s=>`<p>${e(s)}</p>`).join('')}</div>`;
        result.innerHTML=response.options.map(o=>impactCard(o,response)).join('');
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
  $('impact-copy').onclick=()=>copyText(draft,$('copy-state'));
  $('recompare').onclick=()=>recalc();
  $('impact-now').onclick=()=>{
    const fields=$('form').elements, m=Math.min(1437,currentMinute());
    fields.start.value=clock(m);
    if(fields.requested_by.value<=fields.start.value) fields.requested_by.value=clock(Math.min(1439,m+60));
    if(fields.later.value<=fields.start.value) fields.later.value=clock(Math.min(1439,m+90));
    recalc();
  };
  if($('reset-assumptions')) $('reset-assumptions').onclick=()=>{
    $('hypotheses').querySelectorAll('input').forEach(field=>field.value=field.defaultValue);
    recalc();
  };
  if(!candidate) $('back-entry').onclick=()=>{
    const v=values(); newTask({...entry,title:v.title,estimate_min:Number(v.full_min)||entry.min});
  };
  bindPause();
  conditions.oninput=event=>{if(!event.target.closest('[data-note]')) recalc(180);};
  recalc();
}
