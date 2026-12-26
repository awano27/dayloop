'use strict';

// The draft and its source rows travel together. Never persist a user's edits
// to the ledger, browser storage, or the request that regenerates a draft.
const reportKinds={standup:'朝会',daily:'日報',weekly:'週報',project:'案件別進捗',handoff:'引き継ぎ'};
const reportSources={task:'仕事',delivery:'提出',commitment:'相手待ち',resume:'再開メモ',update:'変更案',sync:'取込状況'};
let reportQuery, reportView, reportText='', reportError='', reportCopied;
const reportEdited=()=>!!reportView && reportText!==reportView.draft;
const reportMatches=()=>reportView && reportQuery.kind===reportView.kind &&
  reportQuery.date===reportView.date && reportQuery.project_id===(reportView.project_id||'');

function reportProjectLabel(p) {
  const d=data.portfolio.deliveries.find(item=>item.project_id===p.id);
  return [p.name, deliveryShort(p.id), d?.recipient, d?.artifact].filter(Boolean).join(' ・ ');
}

function reportTime(at) {
  const date=new Date(at);
  if(!/T.*(?:Z|[+-]\d\d:\d\d)$/.test(at)||isNaN(date.getTime())) return at;
  return date.toLocaleString('ja-JP',{year:'numeric',month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',hour12:false});
}

function reportEvidence(r) {
  const total=r.sections.reduce((n,s)=>n+s.rows.length,0);
  return `<details id="report-evidence">
    <summary>台帳の根拠を確認　${total}件</summary>
    <p class="muted">作成時の下書きに対応します。ここに表示する根拠はコピーされません。</p>
    ${total?'':empty('この条件に該当する記録はありません。')}
    ${r.sections.map(s=>`<div data-section="${e(s.key)}">
      <h3>${e(s.label)}　${s.rows.length}件</h3>
      ${s.rows.map(row=>`<div class="report-source">
        <strong>${e(row.line)}</strong>
        <p>${e(row.evidence||'根拠の記録なし')}</p>
        <small>${e(reportSources[row.kind]||row.kind)}　${e(row.label)} ・ ${e(row.source||'出所不明')}</small>
        <small>台帳ID　${e(row.id)}</small>
        ${row.at?`<small>日時　<time datetime="${e(row.at)}">${e(reportTime(row.at))}</time></small>`:''}
      </div>`).join('')}
    </div>`).join('')}
  </details>`;
}

function reportHint() {
  if(reportError) return '再試行するまで、以前の下書きを保持します。';
  if(!reportMatches()) return '条件が変わりました。下書きを作り直してください。';
  if(!reportText.trim()) return 'コピーする本文を入力してください。';
  if(reportEdited()) return '編集中の本文を保持しています。根拠は下書き作成時の記録です。';
  return '共有前に本文を確認してください。外部への送信は行いません。';
}

function reportContents() {
  const {kind,date,project_id}=reportQuery, r=reportView;
  const projects=data.portfolio.projects;
  const project=projects.find(p=>p.id===r?.project_id);
  return `<section>
    <div class="report-filters">
      <label>形式<select id="report-kind">${Object.entries(reportKinds).map(([k,v])=>
        `<option value="${k}" ${kind===k?'selected':''}>${v}</option>`).join('')}</select></label>
      <label>基準日<input id="report-date" type="date" required value="${e(date)}"></label>
      <label>案件<select id="report-project" ${kind==='project'?'required':''}>
        <option value="">${kind==='project'?'案件を選択':'すべての案件'}</option>
        ${projects.map(p=>`<option value="${e(p.id)}" ${p.id===project_id?'selected':''}>${e(reportProjectLabel(p))}</option>`).join('')}
      </select></label>
      ${btn('report-build','下書きを作る')}
    </div>
    <p id="report-no-project" class="muted" ${kind==='project'&&!projects.length?'':'hidden'}>「今日」で提出の約束に案件を登録してください。</p>
    <p id="report-error" role="alert" class="danger" ${reportError?'':'hidden'}>${e(reportError)}</p>
  </section>
  ${r?`<div class="layout">
    <section>
      <div class="spread"><h2>${e(r.title)}</h2>
        <button type="button" class="primary" data-do="report-copy" ${reportMatches()&&!reportError&&reportText.trim()?'':'disabled'}>本文をコピー</button>
      </div>
      <p class="muted">${e(r.period)}</p>
      ${r.project_id?`<p class="muted">対象案件　${e(project?.name)} ・ ${e(r.project_id)}</p>`:''}
      <p id="report-status" role="status">${e(reportHint())}</p>
      <button type="button" class="plain" data-do="report-restore" ${reportMatches()&&!reportError?'hidden':''}>この下書きの条件に戻す</button>
      <label>報告の本文<textarea id="report-draft" rows="16" spellcheck="false" aria-describedby="report-note">
${e(reportText)}</textarea></label>
      <small id="report-note">編集はこのタブ内だけに残ります。終了や再読み込みの前に必要な本文をコピーしてください。</small>
    </section>
    <section>${reportEvidence(r)}</section>
  </div>`:''}`;
}

function reportSetQuery() {
  reportQuery={kind:$('report-kind').value,date:$('report-date').value,project_id:$('report-project').value};
}
function reportSync() {
  if(!$('report-draft')) return;
  $('report-status').className='';
  const note=reportHint();
  if($('report-status').textContent!==note) $('report-status').textContent=note;
  document.querySelector('[data-do=report-copy]').disabled=!reportMatches()||!!reportError||!reportText.trim();
  document.querySelector('[data-do=report-restore]').hidden=reportMatches()&&!reportError;
}
document.addEventListener('input',event=>{
  if(event.target.id==='report-draft') {
    reportText=event.target.value;
    reportSync();
  } else if(['report-kind','report-date','report-project'].includes(event.target.id)) {
    reportSetQuery();
    const required=reportQuery.kind==='project';
    $('report-project').required=required;
    $('report-project').options[0].textContent=required?'案件を選択':'すべての案件';
    $('report-no-project').hidden=!required||!!data.portfolio.projects.length;
    reportSync();
  }
});
window.addEventListener('beforeunload',event=>{
  if(reportEdited() && reportCopied!==reportText) {
    event.preventDefault();
    event.returnValue=true;
  }
});

async function reportLoad() {
  const {kind,date,project_id}=reportQuery;
  const version=serial;
  const controls=$('report-view')?.querySelectorAll('input,select,textarea')||[];
  for(const field of controls) field.disabled=true;
  try {
    const next=await api('work_report',{kind,date,...(project_id?{project_id}:{})});
    if(version!==serial) return;
    reportView=next;
    reportText=next.draft;
    reportError='';
    reportCopied=undefined;
  } catch(error) {
    if(version===serial) reportError=error.message+'　条件を確認して「下書きを作る」で再試行してください。';
  } finally {
    for(const field of controls) field.disabled=false;
  }
}
async function reportPage() {
  reportQuery??={kind:'standup',date:data.date,project_id:''};
  if(!reportEdited()&&(!reportView||reportMatches())&&!reportError) await reportLoad();
  return `<div id="report-view" class="column">${reportContents()}</div>`;
}

async function reportAction(action) {
  if(action==='report-restore') {
    const {kind,date,project_id}=reportView;
    reportQuery={kind,date,project_id:project_id||''};
    reportError='';
    $('report-view').innerHTML=reportContents();
    $('report-draft').focus();
  }
  if(action==='report-build') {
    reportSetQuery();
    if(!$('report-date').reportValidity()||!$('report-project').reportValidity()) return;
    const build=async()=>{
      await reportLoad();
      $('report-view').innerHTML=reportContents();
      if($('editor').open) $('editor').close();
      if(reportError) $('report-kind').focus();
      else $('report-draft').focus();
    };
    if(reportEdited()) return ask('下書きを作り直しますか',
      '作り直すと今の編集内容が置き換わります。必要な本文は先にコピーしてください。','作り直す',build);
    return build();
  }
  if(action==='report-copy') {
    const draft=$('report-draft'), status=$('report-status');
    const text=draft.value;
    if(!reportMatches()||reportError||!text.trim()) return;
    try {
      await navigator.clipboard.writeText(text);
      reportCopied=text;
      if(!reportMatches()) return reportSync();
      status.className='';
      status.textContent=text===draft.value?'本文をコピーしました。送信はしていません。':'コピー後に本文が変更されました。';
    } catch {
      status.className='danger';
      status.textContent='コピーできませんでした。再試行するか、選択した本文を Ctrl+C でコピーしてください。';
      draft.focus();
      draft.select();
    }
  }
}
