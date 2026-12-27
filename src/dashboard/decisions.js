'use strict';

// Filter only the local ledger. A link from a delivery pins its full ID.
// An event is always corrected by the exact ID and revision the person saw.
const decisionKinds={delivery:'提出の約束',commitment:'相手待ち',task:'仕事の期限',advance:'前倒し'};
let decisionsFilter={}, decisionsShown;
const decisionShort=id=>id?.slice(-8)||'';
const decisionText=value=>typeof value==='string'&&value.trim()?value:'不明';

function decisionDate(raw,seconds=false) {
  if(!raw) return '不明';
  if(/^\d{4}-\d\d-\d\d$/.test(raw)) return raw;
  const date=new Date(raw);
  if(!/T.*(?:Z|[+-]\d\d:\d\d)$/.test(raw)||!Number.isFinite(date.getTime())) return '不明';
  return date.toLocaleString('ja-JP',{year:'numeric',month:'2-digit',day:'2-digit',
    hour:'2-digit',minute:'2-digit',...(seconds?{second:'2-digit'}:{}),hourCycle:'h23'});
}

function decisionProof(reason,evidence) {
  return `<dl class="decision-proof">
    <dt>理由</dt><dd>${e(decisionText(reason))}</dd>
    <dt>根拠</dt><dd class="decision-evidence">${e(decisionText(evidence))}</dd>
  </dl>`;
}

function decisionCorrections(item) {
  if(!item.corrections.length) return '';
  return `<details class="decision-corrections">
    <summary>原記録と訂正履歴　${item.corrections.length}件</summary>
    <div><strong>原記録</strong> <time>${e(decisionDate(item.at,true))}</time>
      ${decisionProof(item.original.reason,item.original.evidence)}</div>
    ${item.corrections.map(c=>`<div>
      <strong>訂正 ${e(c.revision)}${c.revision===item.revision?'（最新版）':''}</strong>
      <time>${e(decisionDate(c.at,true))}</time>
      <p>訂正理由　${e(decisionText(c.note))}</p>
      ${decisionProof(c.reason,c.evidence)}</div>`).join('')}
  </details>`;
}

function decisionDates(item) {
  return `<div class="decision-dates">
    <strong>${e(item.field)}</strong>
    ${item.changed?`<span>変更前　${e(decisionDate(item.before))}</span><span aria-hidden="true">→</span>`:''}
    <strong>${item.changed?'変更後　':''}${e(decisionDate(item.after))}</strong>
  </div>`;
}

function decisionEvent(item) {
  return `<li class="decision-event" data-event-id="${e(item.event_id)}">
    <div class="row">
      <time datetime="${e(item.at)}">${e(decisionDate(item.at,true))}</time>
      <strong>${e(item.action)}</strong>
      ${item.revision?badge(`訂正 ${item.revision} を反映`):''}
    </div>
    ${decisionDates(item)}
    ${decisionProof(item.reason,item.evidence)}
    <div class="spread">
      <small>出所　${e(decisionText(item.source))}${item.source_ref?' ・ '+e(item.source_ref):''}</small>
      ${btn('decisions-correct','理由・根拠を訂正',item.event_id,'plain')}
    </div>
    ${decisionCorrections(item)}
  </li>`;
}

function decisionGroup(g) {
  const title=decisionText(g.title);
  const project=g.project_id?`${decisionText(g.project_name)} ・ ${decisionShort(g.project_id)}`:'案件指定なし';
  return `<section class="decision-group" data-record-id="${e(g.id)}">
    <div class="spread">
      <div class="title">
        <small>${e(decisionKinds[g.kind]||g.kind)} ・ ${e(decisionShort(g.id))}</small>
        <h2>${e(title)}</h2>
        ${g.kind==='delivery'?`<small>判断時の案件　${e(project)}</small>`:''}
      </div>
      ${g.current?`<div class="decision-current"><small>最新の${e(g.events[0]?.field||'記録')}</small><strong>${e(decisionDate(g.current))}</strong></div>`:''}
    </div>
    <details class="decision-ids"><summary>台帳IDを確認</summary>
      <small>対象　${e(g.id)}</small>
      ${g.project_id?`<small>案件　${e(g.project_id)}</small>`:''}
    </details>
    <ol class="decision-events">${g.events.map(decisionEvent).join('')}</ol>
  </section>`;
}

function decisionResults(v) {
  const count=v.groups.reduce((n,g)=>n+g.events.length,0);
  return `<div id="decisions-results" class="column">
    <div id="decisions-message" class="${v.ambiguous?'alert':'muted'}" role="status">
      ${e(v.message||(!v.groups.length?'該当する記録がなく、理由は不明です。':''))}
      ${count?`<small>判断 ${count}件${v.deadlines_only?' ・ 期限の変更のみ':''}${v.ambiguous?' ・ 対象ごとに古い順':''}</small>`:''}
    </div>
    ${v.groups.map(decisionGroup).join('')}
  </div>`;
}

function decisionForm() {
  const f=decisionsFilter;
  const projects=data.portfolio.projects;
  return `<section>
    <label class="decision-query">調べたいこと
      <input type="search" id="decisions-query" value="${e(f.query)}" maxlength="500" autocomplete="off"
        placeholder="例　なぜA社の提出日を変更したか">
    </label>
    <div class="decision-filters">
      <label>対象<select id="decisions-kind" ${f.id?'disabled':''}>
        <option value="">すべて</option>
        ${Object.entries(decisionKinds).map(([key,label])=>`<option value="${key}" ${key===f.kind?'selected':''}>${label}</option>`).join('')}
      </select></label>
      <label>判断時の案件（提出のみ）<select id="decisions-project" ${f.kind&&f.kind!=='delivery'?'disabled':''}>
        <option value="">すべて</option>
        ${projects.map(p=>`<option value="${e(p.id)}" ${p.id===f.project_id?'selected':''}>${e(p.name)} ・ ${e(decisionShort(p.id))}</option>`).join('')}
      </select></label>
      <label><input type="checkbox" id="decisions-deadlines" ${f.deadlines_only?'checked':''}>期限の変更のみ</label>
    </div>
    ${f.id?`<p class="muted">提出1件に絞り込み中　${e(f.id)}</p>`:''}
    <div class="row">
      ${btn('decisions-search','履歴を検索','','primary')}
      ${btn('decisions-clear','条件をクリア','','plain')}
      <small>このPCの台帳だけを検索します。</small>
    </div>
    <small id="decisions-dirty" hidden>条件を変更しました。「履歴を検索」で結果を更新してください。</small>
  </section>`;
}

function decisionFilters() {
  const query=$('decisions-query').value.trim();
  const project_id=$('decisions-project').value;
  const kind=project_id?'delivery':$('decisions-kind').value;
  return {...(query?{query}:{}),...(kind?{kind}:{}),...(project_id?{project_id}:{}),
    ...(decisionsFilter.id?{id:decisionsFilter.id}:{}),...($('decisions-deadlines').checked?{deadlines_only:true}:{})};
}

document.addEventListener('input',event=>{
  if(!event.target.closest?.('#decisions .decision-filters,#decisions .decision-query')) return;
  const kind=$('decisions-kind'),project=$('decisions-project');
  if(event.target===kind) {
    project.disabled=!!kind.value&&kind.value!=='delivery';
    if(project.disabled) project.value='';
  }
  if(event.target===project&&project.value) kind.value='delivery';
  const next=decisionFilters();
  const changed=['kind','query','project_id','deadlines_only'].some(k=>next[k]!==decisionsFilter[k]);
  $('decisions-dirty').hidden=!changed;
  if($('decisions-results')) $('decisions-results').hidden=changed;
});
document.addEventListener('keydown',event=>{
  if(event.target.id==='decisions-query'&&event.key==='Enter'&&!event.isComposing&&!event.repeat) {
    event.preventDefault();
    $('decisions').querySelector('[data-do=decisions-search]').click();
  }
});

async function decisionsPage() {
  const version=serial;
  let body;
  try {
    const v=await api('work_decisions',decisionsFilter);
    if(version!==serial) return '';
    decisionsShown=v;
    body=decisionResults(v);
  } catch(err) {
    if(version===serial) decisionsShown=null;
    body=`<section id="decisions-error" role="alert">
      <h2>判断履歴を読み込めませんでした</h2><p>${e(err.message)}</p>
      ${btn('decisions-retry','再試行')}</section>`;
  }
  return `<div id="decisions" class="column">${decisionForm()}${body}</div>`;
}

function decisionCorrection(id) {
  const group=decisionsShown?.groups.find(g=>g.events.some(r=>r.event_id===id));
  const item=group?.events.find(r=>r.event_id===id);
  if(!item||!$('decisions-dirty').hidden) throw Error('検索結果を更新してください。');
  const op_id=newId();
  dialog('判断の理由・根拠を訂正',`<h3>${e(group.title)}</h3>
    <small>対象　${e(group.id)} ・ 判断日時　${e(decisionDate(item.at,true))}</small>
    ${decisionDates(item)}
    <p>原記録を残し、訂正の履歴を追加します。期限や予定は変わりません。</p>
    <label>判断の理由<textarea name="reason" required rows="2">${e(item.reason==='不明'?'':item.reason)}</textarea></label>
    <label>判断の根拠<textarea name="evidence" required rows="2">${e(item.evidence==='不明'?'':item.evidence)}</textarea></label>
    ${input('note','訂正する理由','required maxlength="500" placeholder="例　会議名の誤記を修正"')}
    <div id="decisions-reload" hidden>
      <small>入力を残して再試行するか、入力を破棄して最新の判断を確認できます。</small>
      ${btn('decisions-retry','入力を破棄して読み直す','','plain')}
    </div>`,'訂正を記録',async f=>{
    const reason=f.reason.trim(),evidence=f.evidence.trim(),note=f.note.trim();
    if(!reason||!evidence||!note) throw Error('判断の理由・根拠と訂正する理由を入力してください。');
    if(reason===item.reason&&evidence===item.evidence) throw Error('訂正する理由または根拠を変更してください。');
    try {
      await change('work_correct',{event_id:id,expected_revision:item.revision,reason,evidence,note,confirmed:true,op_id},
        '訂正を記録しました。原記録は訂正履歴で確認できます。');
    } catch(err) {
      if($('editor').open&&$('decisions-reload')) $('decisions-reload').hidden=false;
      throw err;
    }
  });
}

async function decisionsAction(action,id) {
  if(action==='decisions-correct') return decisionCorrection(id);
  const direct=action==='decisions-delivery';
  if(direct) {
    decisionsFilter={kind:'delivery',id};
    goTo('decisions');
  } else if(action==='decisions-clear') decisionsFilter={};
  else if(action==='decisions-search'||action==='decisions-retry') decisionsFilter=decisionFilters();
  else return;
  await refresh();
  if($('editor').open) $('editor').close();
  if(direct) window.scrollTo(0,0);
  if($('decisions-error')) $('decisions-error').querySelector('button').focus();
  else $('decisions-query')?.focus({preventScroll:true});
}
