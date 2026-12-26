'use strict';

// Compare only the time cost. Keep private notes in this dialog until the
// person explicitly accepts an option. Never infer the target from its title.
function pauseCandidates() {
  return data.tasks.filter(t=>t.state==='in_progress'&&!isBlocked(t)&&!data.capacity.booked_ids.includes(t.id));
}
function pauseFields() {
  const tasks=pauseCandidates();
  if(!tasks.length) return '';
  const label=tasks.length===1?'「'+tasks[0].title+'」を中断して再開メモを残す':'進行中の仕事を中断して再開メモを残す';
  return `<label><input id="pause-enabled" type="checkbox" aria-controls="pause-options" aria-expanded="false">${e(label)}</label>
    <fieldset id="pause-options" disabled hidden>
      <legend>割り込み後の再開</legend>
      <small>受諾時に元の仕事を中断します。依頼の時間を後ろにずらす場合も今から中断し、割り込みが終わったら再開できます。</small>
      <label ${tasks.length===1?'hidden':''}>中断する仕事
        <select id="pause-task">
          ${tasks.map(t=>`<option value="${e(t.id)}">${e(t.title)} ・ ${e(t.id.slice(-8))}</option>`).join('')}
        </select>
      </label>
      <div class="cols">
        ${input('remaining_min','残り時間（分）','type="number" min="1" max="10080" required step="1"')}
        <div data-note>${input('next_step','再開したら最初にすること','maxlength="500" placeholder="例　見積表の3行目を照合する" aria-required="true"')}</div>
      </div>
      <div class="cols" data-note>
        ${input('memo','一行メモ（任意）','maxlength="500" placeholder="例　2行目まで確認済み"')}
        ${input('reference','関連資料（任意）','maxlength="2048" placeholder="例　提案資料.xlsx の比較シート"')}
      </div>
      <small>試算には中断する仕事と残り時間だけを使います。メモと資料名は返信に含めません。</small>
    </fieldset>`;
}
function bindPause() {
  const enabled=$('pause-enabled');
  if(!enabled) return;
  const options=$('pause-options'), taskField=$('pause-task');
  const fields=[...options.querySelectorAll('input')];
  const drafts=new Map(),tasks=pauseCandidates();
  let editing;
  function select() {
    if(editing) drafts.set(editing,Object.fromEntries(fields.map(field=>[field.name,field.value])));
    editing=taskField.value;
    const task=tasks.find(t=>t.id===editing);
    const draft=drafts.get(editing) || {
      remaining_min:task?.estimate_min??'',
      next_step:Array.from((task?.title||'').replace(/\p{Cc}+/gu,' ')).slice(0,500).join('')
    };
    for(const field of fields) field.value=draft[field.name]??'';
  }
  function toggle() {
    options.disabled=options.hidden=!enabled.checked;
    enabled.setAttribute('aria-expanded',String(enabled.checked));
  }
  enabled.oninput=toggle;
  taskField.oninput=select;
  select();
  toggle();
}
function readPause() {
  if(!$('pause-enabled')?.checked) return null;
  const task_id=$('pause-task').value;
  const remaining=$('pause-options').querySelector('[name=remaining_min]');
  if(!pauseCandidates().some(t=>t.id===task_id)) throw Error('進行中の仕事をもう一度確認してください。');
  if(!remaining.value||!remaining.checkValidity()) throw Error('中断する仕事の残り時間を分単位で入力してください。');
  return {task_id,remaining_min:Number(remaining.value)};
}
function readResumeNote() {
  if(!$('pause-enabled')?.checked) return null;
  const field=k=>$('pause-options').querySelector(`[name=${k}]`);
  const next_step=field('next_step').value.trim();
  if(!next_step) {
    field('next_step').focus();
    throw Error('再開したら最初にすることを入力してください。');
  }
  const memo=field('memo').value.trim(), reference=field('reference').value.trim();
  return {next_step,...(memo?{memo}:{}),...(reference?{reference}:{})};
}

function resumeDetails(r) {
  return `<p>中断した日時　${e(r.paused_at?fmt(r.paused_at):r.date)}<br>割り込み　${e(r.interruption_title)}
    ${r.memo?`<br>メモ　${e(r.memo)}`:''}
    ${r.reference?`<br>資料　${e(r.reference)}`:''}</p>`;
}
function resumePanel() {
  const notes=[...data.resumes.items,...data.resumes.active];
  if(!notes.length) return '';
  return `<section id="resume-panel"><h2>再開メモ　${notes.length}</h2>
    ${notes.map(r=>`<div class="item">
      <div class="title"><strong>${e(r.task_title)}</strong>
        <small>残り ${e(r.remaining_min)}分 ・ ${e(r.task_id.slice(-8))}</small>
        <p>次に　${e(r.next_step)}</p>
        ${!r.ready&&r.status==='paused'?`<small>${e(r.reason||'割り込みの終了後に再開できます。')}</small>`:''}
        <details><summary>中断時のメモと資料</summary>${resumeDetails(r)}</details>
      </div>
      ${r.ready?btn('resume','ここから再開',r.id):badge(r.status==='resumed'?'再開済み':'中断中')}
    </div>`).join('')}</section>`;
}
function resumeFocus(r) {
  return `<section class="focus">
    <div class="eyebrow">中断した仕事 ・ 残り ${e(r.remaining_min)}分</div>
    <h2>${e(r.task_title)}</h2>
    <p>${e(r.ready?'「'+r.interruption_title+'」が一区切りつきました。':r.reason)}<br>
      次に　<strong>${e(r.next_step)}</strong></p>
    ${r.ready?btn('resume','ここから再開',r.id,'primary'):''}
  </section>`;
}
const resumeAttempts=new WeakMap();
function resumeTask(id) {
  const note=data.resumes?.items.find(r=>r.id===id);
  if(note?.status!=='paused'||!note.ready) throw Error('再開できるか、最新の状況を確認してください。');
  if(!resumeAttempts.has(note)) resumeAttempts.set(note,newId());
  return change('work_resume',{id,expected_revision:note.revision,op_id:resumeAttempts.get(note),confirmed:true},
    '再開しました。次に　'+note.next_step);
}
