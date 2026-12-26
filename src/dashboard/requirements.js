'use strict';

// Keep the original task roots, including a root that has since been split or
// carried. The ledger, rather than the form, expands those IDs to descendants.
const pendingRequirements = c => (c?.requirements || []).filter(r=>!r.received_at);
const receivedRequirements = c => (c?.requirements || []).filter(r=>r.received_at);
function requirementTaskName(id) {
  const t=data.portfolio.tasks.find(t=>t.id===id);
  return (t?.title || '元の仕事')+' ・ '+id.slice(-8);
}
function requirementRow(item) {
  const selected=new Set(item.task_ids);
  const ids=new Set(data.portfolio.tasks.filter(t=>isOpen(t)||t.state==='backlog').map(t=>t.id));
  for(const id of selected) ids.add(id);
  return `<fieldset class="requirement-row">
    <legend>必要な情報</legend>
    <label>項目名<input name="requirement_name" value="${e(item.name)}" required maxlength="120" placeholder="例　金額"></label>
    ${ids.size?`<details ${ids.size<=4?'open':''}><summary>これが届くまで待つ仕事（複数可）<span>${selected.size}件</span></summary>
      ${[...ids].map(id=>`<label><input type="checkbox" name="requirement_task" value="${e(id)}" ${selected.has(id)?'checked':''}>${e(requirementTaskName(id))}</label>`).join('')}
    </details>`:''}
    <button type="button" class="plain" data-remove-requirement>この項目を外す</button>
  </fieldset>`;
}
function requirementsFields(c=null) {
  const pending=pendingRequirements(c);
  if(c&&!pending.length) pending.push({name:'',task_ids:c.blocked_task_roots||[]});
  return `<div id="requirements-editor">
    <small>金額や納期を別々に待つ場合は、情報ごとに必要な仕事を選べます。</small>
    <div id="requirements-list">${pending.map(requirementRow).join('')}</div>
    <button type="button" class="plain" id="add-requirement">＋ 必要な情報を追加</button>
    ${c?`<div class="alert" id="release-warning" hidden>
      <p></p><label><input type="checkbox" name="confirm_release">未回答の項目や待ち条件を外すことを確認しました</label></div>`:''}
  </div>`;
}
function requirementEntries() {
  return [...$('requirements-list').querySelectorAll('.requirement-row')].map(row=>({
    name:row.querySelector('[name=requirement_name]').value.trim(),
    task_ids:[...row.querySelectorAll('[name=requirement_task]:checked')].map(i=>i.value)
  }));
}
function readRequirements() {
  const items=requirementEntries();
  const names=new Set();
  for(const item of items) {
    if(!item.name) throw Error('必要な情報の名前を入力してください。');
    if(names.has(item.name)) throw Error('同じ項目名を複数回使えません。');
    names.add(item.name);
  }
  return items;
}
function removedRequirements(c,items) {
  const prior=pendingRequirements(c);
  if(!prior.length) {
    const waiting=new Set(items.flatMap(i=>i.task_ids));
    return (c.blocked_task_roots||[]).filter(id=>!waiting.has(id)).map(requirementTaskName);
  }
  return prior.flatMap(old=>{
    const current=items.find(i=>i.name===old.name);
    if(!current) return [old.name];
    return old.task_ids.filter(id=>!current.task_ids.includes(id)).map(id=>old.name+' / '+requirementTaskName(id));
  });
}
function bindRequirements(c=null) {
  const list=$('requirements-list'),add=$('add-requirement');
  const link=$('form').elements.namedItem('link');
  const stored=receivedRequirements(c).length;
  const update=()=>{
    const items=requirementEntries();
    if(link) {
      link.disabled=items.length>0;
      link.parentElement.hidden=link.disabled;
    }
    add.disabled=items.length+stored>=64;
    [...list.children].forEach((row,index)=>{
      const counter=row.querySelector('summary span');
      if(counter) counter.textContent=items[index].task_ids.length+'件';
      row.querySelector('[data-remove-requirement]').disabled=!!c&&items.length===1;
    });
    if(c) {
      const removed=removedRequirements(c,items);
      const warning=$('release-warning'),check=warning.querySelector('input');
      warning.hidden=removed.length===0;
      warning.querySelector('p').textContent='外す待ち条件　'+removed.join('、')+'。ほかの待ちがなければ着手できるようになります。';
      check.checked=false;
      check.required=!warning.hidden;
    }
  };
  add.onclick=()=>{
    const task_ids=!list.children.length&&link?.value?[link.value]:[];
    list.insertAdjacentHTML('beforeend',requirementRow({name:'',task_ids}));
    update();
    list.lastElementChild.querySelector('input').focus();
  };
  list.addEventListener('click',event=>{
    if(!event.target.matches('[data-remove-requirement]')) return;
    event.target.closest('fieldset').remove();
    update();
    add.focus();
  });
  list.addEventListener('input',update);
  update();
}
function receivedSummary(c) {
  return receivedRequirements(c).map(item=>`<p>${badge('確認済み')} ${e(item.name)} ・ ${e(fmt(item.received_at))}
    <br><small>${e(item.evidence)}</small></p>`).join('');
}
function requirementDetails(c) {
  const pending=pendingRequirements(c);
  const waiting=c.status==='waiting';
  return `${receivedSummary(c)}
    ${pending.map(r=>`<p>${badge(waiting?'未回答':'未受領',waiting)} ${e(r.name)}<br>
      <small>${e(r.task_ids.map(requirementTaskName).join('、'))}</small></p>`).join('')}
    ${waiting?btn('edit-requirements',pending.length?'必要な情報を編集':'情報ごとに返答を管理',c.id,'plain'):''}`;
}
function editRequirements(id) {
  const c=promise(id),op_id=newId();
  if(c?.status!=='waiting') throw Error('相手待ちの約束を再表示してください。');
  dialog('必要な情報と待つ仕事',`<p>${e(c.counterparty)} / ${e(c.request)}</p>
    ${receivedSummary(c)}${requirementsFields(c)}
    ${input('evidence','変更の根拠','required maxlength="500"')}`,
    '待ち条件を保存',f=>{
      const requirements=readRequirements();
      if(!requirements.length) throw Error('未回答の項目を1件以上残してください。');
      if(requirements.some(r=>receivedRequirements(c).some(i=>i.name===r.name)))
        throw Error('確認済みの項目と同じ名前は使えません。');
      const release=removedRequirements(c,requirements).length>0;
      if(release&&!f.confirm_release) throw Error('外す待ち条件を確認してください。');
      return change('commitment_check',{op_id,commitment_id:c.id,expected_revision:c.revision,
        action:'requirements',confirmed:true,requirements,evidence:f.evidence,...(release?{confirm_release:true}:{})},
        '待ち条件を更新しました');
    });
  bindRequirements(c);
}

// Preview the result using the expanded blockers from the same snapshot as
// the form. Another waiting commitment always keeps the task unavailable.
function replyPreview(c,selected) {
  const left=pendingRequirements(c).filter(item=>!selected.includes(item.name));
  const ready=[],waiting=[];
  for(const t of data.portfolio.tasks.filter(t=>isOpen(t)||t.state==='backlog')) {
    const links=data.blockers[t.id]||[];
    const own=links.find(l=>l.id===c.id);
    if(!own) continue;
    const unmet=own.missing_items||pendingRequirements(c).filter(i=>i.task_ids.includes(t.id)).map(i=>i.name);
    const blocked=links.some(l=>l.id!==c.id)||(!unmet.length?left.length>0:unmet.some(name=>!selected.includes(name)));
    (blocked?waiting:ready).push(requirementTaskName(t.id));
  }
  return [left.length?'残る情報　'+left.map(i=>i.name).join('、'):'必要な情報がそろいます',
    ready.length?'待ちを解除　'+ready.join('、'):'',
    waiting.length?'待ちを継続　'+waiting.join('、'):''].filter(Boolean).join('\n');
}
function replyItems(c) {
  const items=pendingRequirements(c);
  if(!items.length) return '';
  return `<fieldset id="reply-items" data-commitment="${e(c.id)}"><legend>今回確認できた情報だけを選択</legend>
    ${items.map(item=>`<label><input type="checkbox" name="received_items" value="${e(item.name)}">${e(item.name)}</label>`).join('')}
    <p class="note" id="reply-preview" aria-live="polite">${e(replyPreview(c,[]))}</p>
    <small>仕事の完了は別に記録します。</small>
  </fieldset>`;
}
const checkedReplyItems = () => [...$('fields').querySelectorAll('[name=received_items]:checked')].map(i=>i.value);
function readReplyItems(c) {
  if(!pendingRequirements(c).length) return undefined;
  const items=checkedReplyItems();
  if(!items.length||$('reply-items')?.dataset.commitment!==c.id) throw Error('今回確認できた情報を選択してください。');
  return items;
}
document.addEventListener('change',event=>{
  if(!event.target.matches('#reply-items [name=received_items]')) return;
  const c=promise($('reply-items').dataset.commitment);
  if(c) $('reply-preview').textContent=replyPreview(c,checkedReplyItems());
});
