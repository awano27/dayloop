'use strict';

function clockButton(t) {
  const r=data.timing.running;
  if(r?.task_id===t.id) {
    return `<span class="row"><small>計測中　${e(fmt(r.start))}から</small>${btn('timing-pause','計測を休止',t.id)}</span>`;
  }
  return btn('timing-start',r?'この仕事の計測に切替':'計測を再開',t.id);
}
function allowanceOption() {
  const p=data.timing.policy;
  if(!p.enabled) return '';
  return `<div class="row" id="allowance">
    ${btn('timing-add',`見積に${p.minutes}分を追加`,'','plain')}
    <small id="allowance-info" role="status">振り返りで採用した追加時間です。似た仕事のときだけ使えます。</small>
  </div>`;
}
function watchAllowance() {
  const box=$('allowance');
  if(!box) return;
  const field=$('form').elements.min;
  const button=box.querySelector('button');
  const set=()=>{
    button.dataset.do='timing-add';
    button.textContent=`見積に${data.timing.policy.minutes}分を追加`;
    button.disabled=!field.valueAsNumber||!field.validity.valid;
    $('allowance-info').textContent=button.disabled?'見積を入力すると利用できます。':'似た仕事の場合にだけ、振り返りで採用した追加時間を反映できます。';
  };
  field.addEventListener('input',set);
  set();
}
async function timingAction(action,id) {
  if(action==='timing-add'||action==='timing-reset'){
    const field=$('form').elements.min;
    const button=$('allowance').querySelector('button');
    if(action==='timing-reset') {
      field.value=button.dataset.base;
      return field.dispatchEvent(new Event('input',{bubbles:true}));
    }
    const {policy}=await api('work_timing');
    if(!policy.enabled||policy.revision!==data.timing.policy.revision) {
      throw Error('採用している追加時間が変わりました。登録画面を開き直してください。');
    }
    if(!field.isConnected) return;
    const base=field.valueAsNumber;
    if(!base||!field.validity.valid||base+policy.minutes>10080) throw Error('追加後の見積は1～10080分で入力してください。');
    field.value=base+policy.minutes;
    button.dataset.base=base;
    button.dataset.do='timing-reset';
    button.textContent='元の見積に戻す';
    $('allowance-info').textContent=`${base}分に${policy.minutes}分を追加しました。`;
    $('warning').textContent='';
    return;
  }
  const pause=action==='timing-pause', expected_revision=data.timing.revision;
  const op_id=newId();
  const commit=()=>change('work_clock',{id,action:pause?'pause':'start',expected_revision,op_id,confirmed:true},
    pause?'計測だけを休止しました。仕事は進行中です。':'この仕事の計測を再開しました。');
  if(!pause&&data.timing.running) return ask('計測する仕事を切り替えますか',
    `「${e(data.timing.running.title)}」の計測を休止し、「${e(task(id)?.title)}」の計測を始めます。`,'切り替える',commit);
  return commit();
}
