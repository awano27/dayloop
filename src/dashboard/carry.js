'use strict';

// Keep the reason outside the changing preview so that a new date or a
// concurrent calendar edit never replaces what the person has typed.
function carryFields(t) {
  return `<fieldset id="carry-preview">
    <legend>持ち越し先を確認</legend>
    <small>${e(t.plan_date)} から1回で移します。${t.carried_count}回持ち越し済み</small>
    ${t.carried_count>=3?'<p class="danger">持ち越し上限です。期限を見直すか、処理を選び直してください。</p>'+
      input('due','新しい期限（変更後に回数をリセット）','type="date" required'):''}
    <div id="carry-options"></div>
    <label><input type="radio" name="target" value="manual">別の日</label>
    <div id="carry-custom" hidden>${input('to','移動先の日付',`type="date" min="${e(data.date)}" disabled`)}
      <div id="carry-manual"></div></div>
    <p id="carry-state" role="status"></p>
    <button type="button" class="plain" id="carry-refresh">空き時間と期限を再確認</button>
  </fieldset>`;
}

function carrySummary(o) {
  const unavailable={off:'休業日',closed:'日誌確定済み',past:'元の予定日より後で、今日以降の日を選んでください。'};
  if(unavailable[o.status]) return `<span class="danger">${unavailable[o.status]}</span>`;
  return `<span>空き ${o.available_min}分</span>
      ${o.warnings.map(w=>`<small class="${/不足|収まりません|遅延|超過|外れます|上限/.test(w)?'danger':''}">${e(w)}</small>`).join('')}`;
}

function shortDay(key) {
  return new Date(key+'T12:00:00').toLocaleDateString('ja-JP',{month:'long',day:'numeric',weekday:'short'});
}

function bindCarry(t,op_id) {
  const root=$('carry-preview'),choices=$('carry-options'),custom=$('carry-custom'),status=$('carry-state');
  const fields=$('form').elements;
  const to=fields.to,due=fields.due;
  let view,selected,sequence=0;
  const active=()=>root.isConnected&&$('editor').open;
  function update() {
    const key=root.querySelector('[name=target]:checked')?.value;
    const manual=key==='manual';
    custom.hidden=!manual;
    to.disabled=!manual;
    to.required=manual;
    selected=view?.[key];
    const ready=selected?.can_move&&(!manual||selected.date===to.value);
    const date=selected?.date;
    status.textContent=ready?'移動先　'+dateLabel(date):manual&&!to.value?'移動先の日付を入力してください。':
      due&&!due.value?'期限変更の確認が必要です。':'移動先と期限を確認してください。';
    setSubmit(!!ready,ready?shortDay(date)+'へ持ち越す':'移動先を確認');
  }
  async function refreshTargets() {
    const current=++sequence;
    const old=root.querySelector('[name=target]:checked')?.value;
    view=selected=null;
    status.textContent='勤務枠と期限を確認しています…';
    setSubmit(false,'確認中…');
    try {
      const result=await api('work_carry_preview',{id:t.id,...(to.value?{to:to.value}:{}),
        ...(due?.value?{reschedule_due:due.value}:{})});
      if(!active()||current!==sequence) return;
      view=result;
      const key=old==='manual'||view[old]?.revision?old:view.default_target;
      choices.innerHTML=[['today','今日'],['next','次の勤務日']].map(([k,title])=>{
        const o=view[k];
        if(!o) return k==='next'?'<small>次の勤務日は未確認です。日付を指定できます。</small>':'';
        return `<label><input type="radio" name="target" value="${k}" ${key===k?'checked':''}
          ${o.revision?'':'disabled'}>${title} ${e(shortDay(o.date))}　${carrySummary(o)}</label>`;
      }).join('');
      root.querySelector('[value=manual]').checked=key==='manual';
      $('carry-manual').innerHTML=view.manual?carrySummary(view.manual):'';
      update();
    } catch(err) {
      if(!active()||current!==sequence) return;
      status.textContent=err.message;
      setSubmit(false,'再確認してください');
    }
  }
  root.addEventListener('change',event=>{
    if(event.target.name==='target') {
      if(!view) return refreshTargets();
      update();
      if(!to.disabled) to.focus();
    }
  });
  to.oninput=refreshTargets;
  if(due) due.oninput=refreshTargets;
  $('carry-refresh').onclick=refreshTargets;
  refreshTargets();
  return async f=>{
    if(!selected?.can_move||!view||selected!==view[f.target]) throw Error('移動先を再確認してください。');
    if(!f.reason?.trim()) throw Error('持ち越す理由を入力してください。');
    const {date,revision}=selected;
    try {
      await change('work_carry',{id:t.id,op_id,confirmed:true,to:date,revision,reason:f.reason,
        ...(f.due?{reschedule_due:f.due}:{})},shortDay(date)+'へ持ち越しました。');
    } catch(err) {
      if(/予定か期限が変わり/.test(err.message)) await refreshTargets();
      throw err;
    }
  };
}
