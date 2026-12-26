'use strict';

const periodTitle={morning:'朝の計画',daytime:'日中の確認',evening:'終業前の確認'};
function leadingDecision() {
  const b=data.brief, q=b.decision;
  const parked=data.resumes.items.find(r=>r.id===data.next_task?.id);
  if(q?.kind==='next' && parked) return resumeFocus(parked);
  if(!q || q.kind==='next') return focus(data.next_task);
  if(q.kind==='resume') return resumeFocus(data.resumes.items.find(r=>r.id===q.id));
  const actions={
    job:['jobs-open','AI依頼を確認'],
    ack:['promise','返答後の対応を確認'],
    restore:['schedule','今日の予定に戻す'],prior:['closure','以前の仕事を確認'],future:['page','見通しを確認'],
    wait:['promise','相手の返答を確認'],update:['update','変更を確認'],
    delivery:['delivery','提出条件を確認'],verify:['delivery-submit','提出を確認'],
    dependency:['forecast-dependency','前提を確認'],
    estimate:['estimate','残り時間を入力'],calendar:['calendar','勤務枠を確認'],
    replan:['replan','時間配分を見直す'],slot:['edit-task','仕事を確認']
  };
  const action=actions[q.kind];
  if(!action) return focus(data.next_task);
  const check=q.kind==='verify'&&data.submission_checks.find(d=>d.id===q.id);
  const extra=q.kind==='verify'?btn('delivery','仕事を関連付ける',q.id)+
    (check?btn('delivery-check',check.follow_up?'確認日時と対応を変更':'あとで確認',q.id):''):
    ['delivery','wait','estimate','slot'].includes(q.kind)?btn('replan','時間配分を見る'):'';
  return `<section class="focus">
    <div class="eyebrow">${periodTitle[b.period]} ・ まず決めること</div>
    <h2>${e(q.title)}</h2>
    <p>${e(q.reason)}<br>${e(q.consequence)}</p>
    <div class="row">${btn(action[0],action[1],q.id,'primary')}${extra}</div>
  </section>`;
}
function previousList() {
  const earlier=data.brief.previous;
  const older=active().filter(c=>isDue(c) && localInput(new Date(c.next_check)).slice(0,10)<data.date);
  if(!earlier.length && !older.length) return '';
  const count=earlier.reduce((n,d)=>n+d.open.length,0);
  return `<section class="prior"><details id="previous-days">
    <summary>以前の未確認　${earlier.length}日 ・ 仕事 ${count}件 ・ 約束 ${older.length}件</summary>
    <p class="muted">今日の予定は仮のまま確認できます。以前の仕事は日ごとに処理してください。</p>
    ${earlier.map(d=>`<div class="item"><div class="title"><strong>${e(dateLabel(d.date))}</strong>
      ${d.open.map(t=>`<small>${e(t.title)} ・ ${e(states[t.state])}</small>`).join('')||'<small>日誌の確定のみ</small>'}
      </div>${btn('closure','この日を確認',d.date)}</div>`).join('')}
    ${older.map(promiseItem).join('')}
  </details></section>`;
}
function dayPreview() {
  const b=data.brief,p=data.capacity;
  const stamps=new Set();
  const rows=[...p.slots,...p.reservations,...p.booking_holds].sort((a,b)=>a.start.localeCompare(b.start)).map(s=>{
    stamps.add(s.id);
    return `<div class="item"><time>${e(s.start)}〜${e(s.end)}</time>
      <div class="title">${e(s.title)}</div>
      ${p.reservations.includes(s)?badge('仮確保',true):p.booking_holds.includes(s)?badge('予約の余白'):p.booked_ids.includes(s.id)?badge('受諾済み'):''}</div>`;
  });
  for(const t of data.tasks.filter(t=>isOpen(t) && !stamps.has(t.id))) {
    rows.push(`<div class="item"><div class="title">${e(t.title)}</div>
      ${badge(isBlocked(t)?'相手待ち':t.estimate_min?'要調整':'要見積',true)}</div>`);
  }
  dialog('今日の仮計画',`<p>${e(dateLabel(data.date))} ・ ${badge(calendarLabels[p.calendar_status],!knownCalendar(p.calendar_status))}</p>
    <small>今の条件での時間配分です。取り込みや確定は行いません。</small>
    ${!knownCalendar(p.calendar_status)?'<p class="danger">予定がそろうまで参考値です。</p>':''}
    ${b.decision?`<p><strong>${e(b.decision.title)}</strong><br>${e(b.decision.reason)}${e(b.decision.consequence)}</p>`:''}
    ${rows.join('') || empty('開いている仕事はありません。')}
    ${p.booking_alerts.concat(p.uncertain).map(s=>`<p class="danger">${e(s)}</p>`).join('')}
    ${b.previous.length?`<p>以前の未確定日　${b.previous.map(d=>e(d.date)).join('、')}</p>`:''}
    ${btn('replan','時間配分を見直す') }`,'',null);
}
function showPlan(date) {
  const prior=data.brief.previous.filter(d=>d.open.length);
  if(!data.brief.can_confirm) {
    return dialog('計画の確定前に確認',`
      ${prior.map(d=>`<div class="item"><div class="title"><strong>${e(d.date)} は未確定です</strong>
      <small>残っている仕事 ${d.open.length}件</small></div>${btn('closure','確認',d.date)}</div>`).join('')}
      ${data.questions.length?`<p>ほかに確認する約束・変更が ${data.questions.length}件あります。</p>`:''}
      <p>未回答を残したまま、今日の仮計画や新しい依頼の試算ができます。</p>
      ${btn('preview-day','仮計画を見る')}`,'',null);
  }
  const revision=data.revision;
  const count=data.tasks.filter(isOpen).length;
  return ask('計画の確認',`今日の予定（残り${count}件）を確定します。`,'確定する',
    ()=>change('confirm_plan',{date,plan_revision:revision},'計画を確定しました'));
}
