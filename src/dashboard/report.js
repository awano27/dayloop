'use strict';

// The draft and its source rows travel together. Never persist a user's edits
// to the ledger, browser storage, or the request that regenerates a draft.
const reportKinds={standup:'朝会',daily:'日報',weekly:'週報',project:'案件別進捗',handoff:'引き継ぎ'};
const reportSources={task:'仕事',delivery:'提出',commitment:'相手待ち',resume:'再開メモ',update:'変更案',sync:'取込状況'};
let reportQuery, reportView, reportText='', reportError='', reportCopied;
let reportLatest,reportDecision='';
const reportKept=new Map();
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
    <p class="muted">作成時と反映した行の根拠です。ここに表示する根拠はコピーされません。</p>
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
  if(reportDecision) return reportDecision;
  if(reportEdited()) return '編集した本文を保持しています。変更は選んだ行だけ反映できます。';
  return '共有前に本文を確認してください。外部への送信は行いません。';
}

function pendingReportChanges() {
  if(!reportMatches()||reportError) return [];
  return reportDiff.changes(reportView,reportLatest,reportText,reportKept);
}
const reportLine=x=>`【${x.label}】${x.row.line}`;
function reportChangeList() {
  const items=pendingReportChanges();
  if(!items.length) return '';
  const done=items.filter(x=>x.completed).length;
  const headline=done?`作成後に完了 ${done}件${done<items.length?' ・ その他の変更 '+(items.length-done)+'件':''}`:
    `作成後の変更 ${items.length}件`;
  const lines=rows=>rows.map(x=>e(reportLine(x))).join('<br>')||'対象行なし';
  return `<h3>${headline}</h3><small>以下の変更は未反映です。行ごとに選んでください。</small>
    ${items.map(x=>`<article class="report-change">
      <strong>${e(x.item.label)}　</strong><small>${e(reportSources[x.item.kind])} ・ ${e(x.item.id.slice(-6))}</small>
      ${x.conflict?`<p class="danger">競合　${x.invalidHeaders?'見出しが変わっています。見出しを元に戻して反映するか、今の本文を残してください。':'編集または削除した行があります。置き換える内容を確認してください。'}</p>`:''}
      <p><b>変更前</b> ${lines(x.removed)}</p>
      <p><b>変更後</b> ${lines(x.added)}</p>
      <div class="row">${x.invalidHeaders?'':btn('report-apply','この変更を反映',x.id,'primary')}
        ${btn('report-keep','今の文面を使う',x.id)}</div></article>`).join('')}`;
}

function reportContents() {
  const {kind,date,project_id}=reportQuery, r=reportView;
  const changes=r?reportChangeList():'';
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
        <button type="button" class="primary" data-do="report-copy" ${reportMatches()&&!reportError&&reportText.trim()?'':'disabled'}>${changes?'未反映のまま本文をコピー':'本文をコピー'}</button>
      </div>
      <p class="muted">${e(r.period)}</p>
      ${r.project_id?`<p class="muted">対象案件　${e(project?.name)} ・ ${e(r.project_id)}</p>`:''}
      <p id="report-status" role="status">${e(reportHint())}</p>
      <button type="button" class="plain" data-do="report-restore" ${reportMatches()&&!reportError?'hidden':''}>この下書きの条件に戻す</button>
      <label>報告の本文<textarea id="report-draft" rows="16" spellcheck="false" aria-describedby="report-note">
${e(reportText)}</textarea></label>
      <small id="report-note">編集はこのタブ内だけに残ります。終了や再読み込みの前に必要な本文をコピーしてください。</small>
    </section>
    <div class="column report-side"><div id="report-changes" aria-live="polite">${changes}</div>
      <section>${reportEvidence(r)}</section></div>
  </div>`:''}`;
}

function reportSetQuery() {
  reportQuery={kind:$('report-kind').value,date:$('report-date').value,project_id:$('report-project').value};
}
function reportSync() {
  if(!$('report-draft')) return;
  const changes=reportChangeList();
  $('report-changes').innerHTML=changes;
  document.querySelector('[data-do=report-copy]').textContent=changes?'未反映のまま本文をコピー':'本文をコピー';
  $('report-status').className='';
  const note=reportHint();
  if($('report-status').textContent!==note) $('report-status').textContent=note;
  document.querySelector('[data-do=report-copy]').disabled=!reportMatches()||!!reportError||!reportText.trim();
  document.querySelector('[data-do=report-restore]').hidden=reportMatches()&&!reportError;
}
document.addEventListener('input',event=>{
  if(event.target.id==='report-draft') {
    reportText=event.target.value;
    reportDecision='';
    reportSync();
  } else if(['report-kind','report-date','report-project'].includes(event.target.id)) {
    reportDecision='';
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

async function reportLoad(compare=false) {
  const {kind,date,project_id}=reportQuery;
  const version=serial;
  const controls=$('report-view')?.querySelectorAll('input,select,textarea')||[];
  for(const field of controls) field.disabled=true;
  try {
    const next=await api('work_report',{kind,date,...(project_id?{project_id}:{})});
    if(version!==serial) return;
    if(compare&&!reportDiff.sameScope(reportView,next)) {
      reportLatest=undefined;
      reportError='報告の対象期間が変わりました。今の本文を確認してから下書きを作り直してください。';
      return;
    }
    reportLatest=next;
    reportError='';
    if(!compare) {
      reportView=next;
      reportText=next.draft;
      reportCopied=undefined;
      reportKept.clear();
      reportDecision='';
    }
  } catch(error) {
    if(version===serial) reportError=error.message+'　条件を確認して「下書きを作る」で再試行してください。';
  } finally {
    for(const field of controls) field.disabled=false;
  }
}
async function reportPage() {
  reportQuery??={kind:'standup',date:data.date,project_id:''};
  if(!reportView) await reportLoad();
  else if(reportMatches()) await reportLoad(true);
  return `<div id="report-view" class="column">${reportContents()}</div>`;
}

async function decideReport(id,apply) {
  const chosen=pendingReportChanges().find(x=>x.id===id);
  if(!chosen) return;
  const finish=async()=>{
    // Re-read the selected source without sending any user edits.
    const choices=new Map();
    if(apply) chosen.ambiguous.forEach(({row},i)=>{
      const value=$('resolve-line-'+i)?.value;
      if(!value) throw Error('置き換える行を選んでください。');
      choices.set(row,Number(value));
    });
    const original=reportText;
    await reportLoad(true);
    const latest=pendingReportChanges().find(x=>x.id===id);
    const closing=$('editor').open;
    if(closing) $('editor').close();
    if(original!==reportText||!latest||chosen.sig!==latest.sig) {
      reportDecision='台帳または本文が変わりました。差分をもう一度確認してください。';
    } else if(apply) {
      const updated=reportDiff.apply(reportView,chosen,choices);
      reportView=updated.base;
      reportText=updated.text;
      reportKept.delete(id);
      reportDecision='「'+chosen.item.label+'」の変更を反映しました。';
    } else {
      reportKept.set(id,chosen.sig);
      reportDecision='「'+chosen.item.label+'」は今の文面を残しました。';
    }
    $('report-view').innerHTML=reportContents();
    const target=$('report-changes').querySelector('button')||$('report-draft');
    if(!reportError) {
      if(closing) afterCloseFocus=target;
      if(target===$('report-draft')&&apply) {
        const line=chosen.added[0]?.line;
        const pos=line?reportText.indexOf(line):-1;
        if(pos!==-1) target.setSelectionRange(pos,pos+line.length);
      }
      target.focus({preventScroll:true});
      target.scrollIntoView({block:'nearest'});
    }
  };
  if(!apply||!chosen.conflict) return finish();
  const current=[...chosen.matched.values()].map(n=>chosen.lines[n]);
  const select=chosen.ambiguous.map(({row,positions},i)=>
    `<label>${e(reportLine(row))} に対応する行<select id="resolve-line-${i}" required>
       <option value="">選んでください</option>
       ${positions.map(n=>`<option value="${n}">${n+1}行目　${e(chosen.lines[n])}</option>`).join('')}
       <option value="-1">すでに削除したので本文の行を消さない</option></select></label>`).join('');
  return dialog('編集した行の変更を確認',`<p>${e(chosen.item.label)} の該当行を置き換えます。ほかの行は残ります。</p>
    <p>現在の本文<br>${current.map(e).join('<br>')||'対象行の削除・書き換えあり'}</p>${select}
    <p>変更後<br>${chosen.added.map(x=>e(reportLine(x))).join('<br>')||'対象行なし'}</p>`,
    '確認して反映',finish);
}

async function reportAction(action,id) {
  if(action==='report-apply'||action==='report-keep') return decideReport(id,action==='report-apply');
  if(action==='report-restore') {
    const {kind,date,project_id}=reportView;
    reportQuery={kind,date,project_id:project_id||''};
    reportError='';
    await reportLoad(true);
    $('report-view').innerHTML=reportContents();
    $('report-draft').focus();
  }
  if(action==='report-build') {
    reportSetQuery();
    if(!$('report-date').reportValidity()||!$('report-project').reportValidity()) return;
    const build=async()=>{
      await reportLoad();
      $('report-view').innerHTML=reportContents();
      const target=reportError?$('report-kind'):$('report-draft');
      if($('editor').open) {
        afterCloseFocus=target;
        $('editor').close();
      }
      target.focus();
    };
    if(reportEdited()||reportKept.size) return ask('下書きを作り直しますか',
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
