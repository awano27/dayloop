'use strict';

// Links always carry the full ledger ID. The suffix is just a visual aid when
// two projects, tasks or requests have the same name.
const deliveryShort = id => id.slice(-8);
function deliveryOrigin(x) {
  const ref=x.source_ref||'';
  if(ref.startsWith('minutes:file:')) return '議事録 ・ '+ref.split(':').slice(4).join(':');
  const label=({manual:'手入力',meeting:'会議',mail:'メール',sample:'デモ'})[x.source]||x.source;
  return [label,ref].filter(Boolean).join(' ・ ');
}
const deliveryTitle = d => [d.project_name, d.recipient, d.artifact].filter(Boolean).join(' / ');
const openDeliveries = () => data.portfolio.deliveries.filter(d=>d.status==='open')
  .sort((a,b)=>new Date(a.deadline)-new Date(b.deadline));
const deliveryById = id => {
  const d=openDeliveries().find(item=>item.id===id);
  if(!d) throw Error('提出の約束を再表示してください。');
  return d;
};
const deliveryOption = d => `<option value="${e(d.id)}" data-revision="${d.revision}">${e(deliveryTitle(d))} ・ ${e(fmt(d.deadline))} ・ ${e(deliveryShort(d.id))}</option>`;

function deliveryPanel() {
  const pending=openDeliveries();
  const plans=new Map(data.capacity.deadlines.map(d=>[d.id,d]));
  const shown=pending.filter((d,i)=>i<3||plans.has(d.id)), rest=pending.filter(d=>!shown.includes(d));
  const submitted=data.portfolio.deliveries.filter(d=>d.status==='submitted')
    .sort((a,b)=>new Date(b.submitted_at)-new Date(a.submitted_at));
  function row(d) {
    const sent=d.status==='submitted';
    const work=data.portfolio.tasks.filter(t=>d.lineage_ids.includes(t.id));
    const requests=data.commitments.filter(c=>d.commitment_ids.includes(c.id));
    const remaining=work.filter(t=>isOpen(t)||t.state==='backlog').length;
    const plan=sent?null:plans.get(d.id);
    return `<div class="item"><div class="title">
      <strong>${e(deliveryTitle(d))}</strong>
      <small class="${!sent&&new Date(d.deadline)<planningNow()?'danger':''}">${sent?'提出確認 '+e(fmt(d.submitted_at)):'提出期限 '+e(fmt(d.deadline))+(plan?' ・ 提出見込み '+e(plan.finish||'未判定')+(plan.latest?' ・ 最終受領 '+e(plan.latest):''):'')+' ・ 残り '+remaining+'件'}</small>
      ${plan?.waiting_for.length?`<small class="wait-line">未回答　${e(plan.waiting_for.join('、'))}</small>`:''}
      ${plan?.notes.length?`<small class="danger">${e(plan.notes.join('。'))}</small>`:''}
      <details><summary>仕事と根拠</summary>
        ${btn('decisions-delivery','判断履歴',d.id,'plain')}
        <small>${e(deliveryOrigin(d))} ・ ${e(deliveryShort(d.id))}</small>
        <p>${e(d.evidence)}</p>
        ${sent&&d.submission_evidence?`<p>提出の根拠　${e(d.submission_evidence)}</p>`:''}
        ${work.map(t=>`<p>${e(t.title)} ・ ${e(states[t.state])}<br><small>${e(deliveryOrigin(t))} ・ ${e(deliveryShort(t.id))}</small>
          ${d.link_evidence?.[t.id]?`<br>関連付けの根拠　${e(d.link_evidence[t.id].evidence)}`:''}</p>`).join('')}
        ${requests.map(c=>`<p>${e(c.counterparty)} / ${e(c.request)}<br><small>${e(deliveryOrigin(c))} ・ ${e(deliveryShort(c.id))}</small></p>`).join('')}
        ${plan?deadlineConditions(plan):''}
      </details></div>
      ${plan?badge(deadlineLabels[plan.status],['late','unknown','buffer'].includes(plan.status)):''}
      ${sent?badge('提出済み'):btn('delivery','編集',d.id)+(remaining?'':btn('delivery-submit','提出を確認',d.id))}
    </div>`;
  }
  return `<section><div class="spread"><h2>提出の約束　${pending.length}</h2>${btn('delivery','＋ 提出を追加','','plain')}</div>
    ${shown.map(row).join('')||empty('提出先と期限を決めて、仕事と相手待ちをまとめられます。')}
    ${rest.length?`<details><summary>ほかの提出　${rest.length}件</summary>${rest.map(row).join('')}</details>`:''}
    ${submitted.length?`<details><summary>提出済み　${submitted.length}件</summary>${submitted.map(row).join('')}</details>`:''}
  </section>`;
}

function deliveryDialog(id='',taskId='',commitmentId='') {
  const d=id?deliveryById(id):null, op_id=newId();
  const projects=data.portfolio.projects;
  const taskIds=new Set(d?.task_ids||[]), requestIds=new Set(d?.commitment_ids||[]);
  if(taskId) taskIds.add(taskId);
  if(commitmentId) requestIds.add(commitmentId);
  const work=data.portfolio.tasks.filter(t=>isOpen(t)||t.state==='backlog'||taskIds.has(t.id));
  const requests=data.commitments.filter(c=>isActive(c)||requestIds.has(c.id));
  function links(name,label,rows,selected,title) {
    if(!rows.length) return `<small>${label}は後から関連付けられます。</small>`;
    return `<details ${rows.length<=4||selected.size?'open':''}><summary>${label}を選択　${rows.length}件</summary>
      <fieldset><legend>${label}（複数可）</legend>
      ${rows.map(x=>`<label><input type="checkbox" name="${name}" value="${e(x.id)}" ${selected.has(x.id)?'checked':''}>${e(title(x))}
        <br><small>${e(deliveryOrigin(x))} ・ ${e(deliveryShort(x.id))}</small></label>`).join('')}</fieldset></details>`;
  }
  const taskTitle=t=>t.title+' ・ '+states[t.state]+(t.plan_date?' ・ '+t.plan_date:'');
  const requestTitle=c=>c.counterparty+' / '+c.request;
  const deadline=d?localInput(new Date(d.deadline)):'';
  dialog(d?'提出の約束を編集':'提出の約束を追加',
    `<label>案件（任意）<select name="project_id"><option value="">案件なし</option>
      ${projects.map(p=>`<option value="${e(p.id)}" ${d?.project_id===p.id?'selected':''}>${e(p.name)} ・ ${e(deliveryShort(p.id))}</option>`).join('')}
      <option value="new">新しい案件を作る</option></select></label>
      <label hidden>新しい案件名<input name="project_name" maxlength="120" disabled required></label>
      ${input('recipient','提出先',`required maxlength="120" placeholder="例　A社" value="${e(d?.recipient)}"`)}
      ${input('artifact','成果物',`required maxlength="250" placeholder="例　提案書" value="${e(d?.artifact)}"`)}
      ${input('deadline','提出期限（このPCの時刻）',`type="datetime-local" required value="${e(deadline)}"`)}
      <label><input name="continuous" type="checkbox" ${d?.continuous===false?'':'checked'}>連続した作業時間が必要</label>
      ${input('buffer_min','提出前の予備時間（分）',`type="number" min="0" max="1440" required value="${e(d?.buffer_min??0)}"`)}
      ${links('task_ids','仕事',work,taskIds,taskTitle)}
      ${links('commitment_ids','相手への依頼',requests,requestIds,requestTitle)}
      <p class="muted">持ち越し・分割先も追跡します。チェックを外すと関連付けを解除します。返答待ちの条件は「相手待ち」で管理します。</p>
      ${input('evidence','約束の根拠',`required maxlength="500" placeholder="例　12月の定例会で合意" value="${e(d?.evidence)}"`)}
      <details ${d?.source_ref?'open':''}><summary>出所　${e(d?.source||'manual')}</summary>
        ${input('source_ref','資料やスレッドの参照（任意）',`maxlength="500" value="${e(d?.source_ref)}"`)}
      </details>
      ${d?input('reason','変更理由','required maxlength="500"'):''}`,
    d?'変更を記録':'提出の約束を登録',f=>{
      const form=new FormData($('form'));
      const project=f.project_id==='new'?{project_name:f.project_name}:f.project_id?{project_id:f.project_id}:{};
      return change('work_delivery',{
        ...(d?{id,reason:f.reason}:{}),...project,op_id,expected_revision:d?.revision??0,confirmed:true,
        recipient:f.recipient,artifact:f.artifact,deadline:d&&f.deadline===deadline?d.deadline:new Date(f.deadline).toISOString(),
        continuous:!!f.continuous,buffer_min:Number(f.buffer_min),source:d?.source||'manual',
        ...(f.source_ref.trim()?{source_ref:f.source_ref.trim()}:{}),evidence:f.evidence,
        task_ids:form.getAll('task_ids'),commitment_ids:form.getAll('commitment_ids')
      },d?'提出の約束を更新しました':'提出の約束を登録しました');
    });
  const fields=$('form').elements;
  fields.project_id.onchange=()=>{
    const create=fields.project_id.value==='new';
    fields.project_name.parentElement.hidden=fields.project_name.disabled=!create;
    if(create) fields.project_name.focus();
  };
}

function submissionPanel(items,ended=false,closeDate='') {
  if(!items?.length) return '';
  const now=planningNow();
  function item(d) {
    const follow=d.follow_up;
    const passed=new Date(d.deadline)<now;
    return `<div class="submit-line">
      <strong>${e(deliveryTitle(d))}</strong>　${badge(passed?'期限経過':'提出期限',passed)} ${e(fmt(d.deadline))}
      ${d.remaining.length?`<p>先に確認する仕事　${e(d.remaining.join('、'))}</p>`:''}
      ${follow?`<p>${new Date(follow.next_check)<=now?'確認時刻です':'次回確認'}　${e(fmt(follow.next_check))} ・ ${e(follow.action)}</p>`:''}
      <div class="row">${d.remaining.length?'':btn('delivery-submit','提出を確認',d.id,'primary')}
        ${btn('delivery-check',follow?'確認日時と対応を変更':'あとで確認',d.id)}</div></div>`;
  }
  return `<section class="submission-panel" ${closeDate?`data-close-date="${e(closeDate)}"`:'id="pending-submit" tabindex="-1"'}>
    <div class="eyebrow">${ended?'日誌は保存済み':'作業の完了とは別に確認'}</div>
    <h2>提出が未確認　${items.length}件</h2>
    ${item(items[0])}
    ${items.length>1?`<details><summary>ほかの未確認 ${items.length-1}件</summary>${items.slice(1).map(item).join('')}</details>`:''}
    ${closeDate?'<small>未確認のままでも日誌を保存できます。翌日以降も「今日」で確認できます。</small>':''}
  </section>`;
}

function submissionContext(id) {
  const panel=$('editor').open?$('fields').querySelector('[data-close-date]'):null;
  const date=panel?.dataset.closeDate;
  const back=date?()=>closure(date):null;
  const d=panel?.checks.find(d=>d.id===id)||deliveryById(id),op_id=newId();
  async function record(action,fields,message) {
    const args={id,op_id,expected_revision:d.revision,confirmed:true,...fields};
    if(!back) return change(action,args,message);
    await api(action,args);
    await refresh();
    await back();
    notify(message);
  }
  return {d,record,back};
}
function deliveryCheck(id) {
  const {d,record,back}=submissionContext(id);
  const current=d.follow_up;
  const now=planningNow(),future=current&&new Date(current.next_check)>now;
  const time=future?new Date(current.next_check):new Date(now.getTime()+30*60000);
  dialog('未確認のまま次の対応を決める',`<p>${e(deliveryTitle(d))}　期限 ${e(fmt(d.deadline))}</p>
    ${input('next_check','次に確認する日時',`type="datetime-local" required value="${localInput(time)}"`)}
    ${input('action','確認すること',`required maxlength="500" placeholder="例　A社の受付控えを確認" value="${e(current?.action)}"`)}
    <small>「今日」に確認日時と対応を残します。通知や送信は行いません。</small>`,
    '確認予定を保存',f=>record('work_delivery_check',{next_check:new Date(f.next_check).toISOString(),action:f.action},'提出の確認予定を記録しました'),back);
}

function deliverySubmit(id) {
  const {d,record,back}=submissionContext(id);
  dialog('提出したことを確認',`<p>${e(deliveryTitle(d))}</p><p>提出期限　${e(fmt(d.deadline))}</p>
    <p>相手に提出した後で記録してください。ここから送信はしません。</p>
    ${input('evidence','提出を確認した根拠','required maxlength="500" placeholder="例　送信済みメールを確認"')}`,
    '提出済みと記録',f=>record('work_submit',{evidence:f.evidence},'提出済みと記録しました'),back);
}

function deliverySelect() {
  const choices=openDeliveries();
  return choices.length?`<label>関連する提出（任意）<select name="delivery_id"><option value="">関連付けなし</option>${choices.map(deliveryOption).join('')}</select></label>`:'';
}

function candidateDelivery(c) {
  const choices=openDeliveries();
  if(!choices.length) return '';
  const hints=data.portfolio.suggestions[c.id]||[];
  return `<div class="title">${hints.map(h=>{
    const d=choices.find(item=>item.id===h.delivery_id);
    if(!d) return '';
    return `<small>候補　${e(deliveryTitle(d))} ・ ${e(h.reason)}</small>`;
  }).join('')}${btn('candidate-delivery','提出と関連付けて採用',c.id,'plain')}</div>`;
}

function candidateDeliveryDialog(id) {
  const c=data.candidates.find(x=>x.id===id),op_id=newId();
  if(!c) throw Error('受信箱を再表示してください。');
  const choices=openDeliveries();
  const hints=(data.portfolio.suggestions[c.id]||[]).filter(h=>choices.some(item=>item.id===h.delivery_id));
  const origin=deliveryOrigin(c);
  dialog('提出と関連付けて採用',`<p>${e(c.title)}</p><small>出所　${e(origin)}</small>
    ${hints.map(h=>`<p>候補　${e(deliveryTitle(deliveryById(h.delivery_id)))}<br><small>${e(h.reason)}</small></p>`).join('')}
    <label>関連する提出<select name="delivery_id" required><option value="">提出先と成果物を選択</option>
      ${choices.map(deliveryOption).join('')}</select></label>
    ${input('evidence','関連付けの根拠',`required maxlength="500" value="${e((origin+' / '+c.title).slice(0,500))}"`)}
    <label><input type="checkbox" name="backlog" ${closed()?'checked disabled':''}>未計画に入れる</label>`,
    '関連付けて採用',f=>{
      const d=deliveryById(f.delivery_id);
      return change('work_link',{id:d.id,expected_revision:d.revision,confirmed:true,op_id,candidate_id:id,
        backlog:closed()||!!f.backlog,evidence:f.evidence},'候補を採用し、提出に関連付けました');
    });
}
