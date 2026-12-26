'use strict';

const calendarLabels={unknown:'予定未確認',partial:'一部取得',failed:'取得失敗',confirmed:'本人確認済み',complete:'取得済み',off:'休業日'};
const knownCalendar=status=>['confirmed','complete','off'].includes(status);
const showEventTime=s=>/^\d\d:\d\d$/.test(s)?s:fmt(s);
function calendarPanel(c,events) {
  const manual=c.busy.map(m=>`<div class="item"><time>${e(m.start)}〜${e(m.end)}</time><div class="title">${e(m.subject)}</div></div>`).join('');
  return `<p>${badge(calendarLabels[c.status],!knownCalendar(c.status))} ${c.off?'':e(c.start+'〜'+c.end)}</p>
    ${!knownCalendar(c.status)?'<small>確認するまで時間配分は参考値です。会議や休憩も追加できます。</small>':''}
    ${events}${manual}${!events&&!manual&&knownCalendar(c.status)&&!c.off?empty('予定はありません。'):''}
    ${btn('calendar','勤務枠と予定を確認',c.date,'plain')}`;
}
function meetingFields(m={start:'',end:'',subject:''}) {
  return `<fieldset class="meeting"><legend>この日の予定</legend>
    ${input('subject','予定名',`required maxlength="160" placeholder="例　打ち合わせ" value="${e(m.subject)}"`)}
    <div class="cols">${input('meeting_start','開始',`required type="time" value="${e(m.start)}"`)}
      ${input('meeting_end','終了',`required type="time" value="${e(m.end)}"`)}</div>
    <button type="button" class="plain" data-remove-meeting>この予定を外す</button></fieldset>`;
}
async function calendarDialog(date,back) {
  const c=await api('work_calendar',{date}),op_id=newId();
  dialog('勤務枠と予定を確認',`<h3>${e(dateLabel(date))}　${badge(calendarLabels[c.status],!knownCalendar(c.status))}</h3>
    <p class="muted">この日の試算に使います。外部カレンダーや通常の勤務設定は変更しません。</p>
    <label><input type="checkbox" name="off" ${c.off?'checked':''}>休業日</label>
    <div id="workday-fields">
      <div class="cols">${input('start','勤務開始',`type="time" required value="${e(c.start)}"`)}
      ${input('end','終業',`type="time" required value="${e(c.end)}"`)}</div>
      <h3>取り込んだ予定</h3>${c.events.map(m=>`<p>${e(showEventTime(m.start))}〜${e(showEventTime(m.end))}　${e(m.subject)}</p>`).join('')||
        empty(c.import_status==='complete'?'取得した予定は0件です。':'取込済みの予定はありません。別の予定がないか確認してください。')}
      <div id="manual-events">${c.busy.map(meetingFields).join('')}</div>
      <button type="button" class="plain" id="add-meeting">＋ 会議や休憩を追加</button>
    </div>`,'この日の予定を確認して保存',async f=>{
      const busy=[...document.querySelectorAll('#manual-events .meeting')].map(row=>({
        start:row.querySelector('[name=meeting_start]').value,end:row.querySelector('[name=meeting_end]').value,
        subject:row.querySelector('[name=subject]').value
      }));
      await change('work_day',{date,op_id,confirmed:true,expected_revision:c.revision,off:!!f.off,
        start:f.off?c.start:f.start,end:f.off?c.end:f.end,busy:f.off?c.busy:busy},'この日の勤務枠と予定を記録しました');
      if(back) await back();
    },back);
  if(back) $('fields').insertAdjacentHTML('beforeend','<button type="button" id="calendar-back" class="plain">保存せず試算に戻る</button>');
  if(back) $('calendar-back').onclick=()=>exclusive(back);
  $('add-meeting').onclick=()=>{
    $('manual-events').insertAdjacentHTML('beforeend',meetingFields());
    $('manual-events').lastElementChild.querySelector('input').focus();
  };
  $('manual-events').onclick=evt=>{
    if(evt.target.hasAttribute('data-remove-meeting')) {
      evt.target.closest('.meeting').remove();
      $('add-meeting').focus();
    }
  };
  const off=$('form').elements.off;
  off.onchange=()=>{
    $('workday-fields').hidden=off.checked;
    $('workday-fields').querySelectorAll('input').forEach(i=>i.disabled=off.checked);
  };
  off.onchange();
}

const deadlineLabels={verify:'提出確認',unknown:'要確認',late:'遅延の見込み',buffer:'予備時間不足',waiting:'回答待ち',on_time:'期限内の見込み'};
function deadlinePanel() {
  const list=data.capacity.deadlines;
  if(!list.length) return '';
  return `<section><h2>提出までの見通し</h2>${list.map(d=>{
    const wait=d.commitment_ids.map(promise).filter(Boolean);
    return `<div class="item"><div class="title"><strong>${e(d.recipient)} ・ ${e(d.artifact)}</strong>
      <small>期限 ${e(fmt(d.deadline))} ・ 提出見込み ${e(d.finish||'未判定')}${d.latest?' ・ 最終受領 '+e(d.latest):''}</small>
      ${d.waiting_for.length?`<p>未回答　${e(d.waiting_for.join('、'))}</p>`:''}
      ${d.notes.length?`<p class="danger">${e(d.notes.join('。'))}</p>`:''}
      <details><summary>受領条件と根拠</summary>
        ${wait.map(c=>`<p>${e(c.counterparty)}　返答期限 ${c.reply_due?e(fmt(c.reply_due)):'未確認'} ・ 次回確認 ${e(fmt(c.next_check))}
          ${btn('promise','確認する',c.id,'plain')}</p>`).join('')}
        <small>予備 ${d.buffer_min}分。返答期限に必要な情報が届く想定です。仮確保はこの台帳内のみです。</small>
        ${btn('replan','時間配分を見る','','plain')}</details>
      </div>${badge(deadlineLabels[d.status],['late','unknown','buffer'].includes(d.status))}</div>`;
  }).join('')}</section>`;
}
