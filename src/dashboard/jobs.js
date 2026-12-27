'use strict';

// Only the local person sees this screen. The worker receives the two fields
// in share, never a job, task, review note or history record.
const jobStates={
  received:'成果物を受領',review:'本人レビュー中',returned:'差し戻し',failed:'実行失敗',
  draft:'依頼案',approved:'承認済み',delegated:'委任済み',running:'実行中',
  completed:'完了',cancelled:'取消済み'
};
const jobFinal=j=>['completed','cancelled'].includes(j.state);
const jobForReview=j=>['received','review'].includes(j.state);
const jobShort=id=>id.slice(-8);
let jobsShown;

function jobStamp(iso) {
  const d=new Date(iso);
  if(!iso||!Number.isFinite(d.getTime())) return '日時不明';
  return d.toLocaleString('ja-JP',{year:'numeric',month:'2-digit',day:'2-digit',
    hour:'2-digit',minute:'2-digit',second:'2-digit',hourCycle:'h23'});
}

function jobTask(j) {
  return `<h3>${e(j.task_title)}</h3>
    <small>仕事 ${e(jobShort(j.task_id))} ・ ${e(j.plan_date||'予定日未定')} ・ ${e(j.due?'期限 '+j.due:'期限なし')}</small>`;
}

function jobShare(share) {
  return `<div class="job-share">
    <strong>依頼文</strong><div class="job-text">${e(share.instruction)}</div>
    <strong>共有する抜粋</strong><div class="job-text">${share.excerpt?e(share.excerpt):'<small>抜粋はありません</small>'}</div>
  </div>`;
}

function jobOutput(value) {
  return `<div class="job-result"><strong>受け取った成果物</strong>
    <div class="job-text job-output" tabindex="0">${e(value)}</div></div>`;
}

function jobHistory(j) {
  return `<details class="job-history"><summary>依頼履歴　${j.history.length}件</summary>
    <small>依頼ID　${e(j.id)}</small><small>仕事ID　${e(j.task_id)}</small>
    <ol>${j.history.map(h=>`<li>
      <div class="row"><time datetime="${e(h.at)}">${e(jobStamp(h.at))}</time>
        <strong>${e(h.action==='carry'?'持ち越し':jobStates[h.state]||h.state)}</strong>
        <small>承認${e(h.round)}回 ・ 版${e(h.revision)}</small></div>
      ${h.note?`<div class="job-text">${e(h.note)}</div>`:''}
      ${h.share?`<details><summary>この時点の依頼内容</summary>${jobShare(h.share)}</details>`:''}
      ${h.output?`<details><summary>この時点の成果物</summary>${jobOutput(h.output)}</details>`:''}
    </li>`).join('')}</ol>
  </details>`;
}

function jobNext(j) {
  switch(j.state) {
    case 'draft': return `<p>共有予定の内容を確認してください。まだ取得できません。</p>${jobShare(j.share)}`;
    case 'approved': return `<div class="job-transfer">
      <strong>専用クライアントの取得待ち</strong>
      <p>受付番号を持つと依頼内容を取得できます。信頼する <code>dayloop mcp --worker</code> のクライアントだけに渡してください。</p>
      <div class="row"><span>受付番号</span><code class="job-ticket">${e(j.ticket)}</code>
        ${btn('jobs-copy','番号をコピー',j.id,'small')}</div></div>`;
    case 'delegated': return '<p>専用クライアントが依頼を取得しました。実行開始を待っています。</p>';
    case 'running': return '<p>専用クライアントが実行中です。「状況を更新」で結果を確認できます。</p>';
    case 'received': case 'review':
      return `<p>内容と根拠を確認してください。仕事は未完了です。</p>${jobOutput(j.output)}`;
    case 'failed': case 'returned':
      return `<div class="job-feedback"><strong>${j.state==='failed'?'失敗の理由':'差し戻した理由'}</strong>
        <div class="job-text">${e(j.feedback||'記録なし')}</div></div>
        <p>依頼案を見直し、再承認すると新しい受付番号を発行します。</p>`;
    case 'completed': return '<p>本人レビューを経て仕事を完了しました。提出の確認は別途必要です。</p>';
    case 'cancelled': return '<p>依頼を取り消しました。仕事の完了は記録していません。</p>';
    default: return '<p>状態を確認できません。状況を更新してください。</p>';
  }
}

function jobActions(j) {
  if(jobFinal(j)) return '';
  const button=(action,label,kind='primary')=>btn('jobs-'+action,label,j.id,kind);
  let main='';
  if(j.state==='draft') main=button('approve','共有内容を確認')+button('edit','依頼案を編集','');
  if(['failed','returned'].includes(j.state)) main=button('edit','依頼案を見直す');
  if(j.state==='received') main=button('review','レビューを開始');
  if(j.state==='review') main=button('complete','確認して仕事を完了')+button('return','差し戻す','');
  return `<div class="row job-actions">${main}${button('cancel','依頼を取り消す','plain danger')}</div>`;
}

function jobCard(j) {
  return `<section class="job-card" data-job-id="${e(j.id)}" data-state="${e(j.state)}" tabindex="-1">
    <div class="spread"><div class="title">${jobTask(j)}</div>
      ${badge(jobStates[j.state]||'状態不明',jobForReview(j)||j.state==='failed'||j.state==='returned')}</div>
    <small>依頼 ${e(jobShort(j.id))} ・ 承認${e(j.round)}回 ・ 更新 ${e(jobStamp(j.updated_at))}</small>
    ${jobNext(j)}
    ${j.state!=='draft'?`<details class="job-context"><summary>依頼内容を確認</summary>${jobShare(j.share)}</details>`:''}
    ${jobActions(j)}
    ${jobHistory(j)}
  </section>`;
}

async function jobsPage() {
  const version=serial;
  try {
    const v=await api('work_jobs');
    if(version!==serial) return '';
    jobsShown=v;
    const archived=v.jobs.filter(jobFinal);
    const order=Object.keys(jobStates);
    const active=v.jobs.filter(j=>!jobFinal(j)).sort((a,b)=>order.indexOf(a.state)-order.indexOf(b.state)
      ||(a.due||'~').localeCompare(b.due||'~')||b.updated_at.localeCompare(a.updated_at));
    const pending=active.filter(jobForReview).length;
    return `<div id="jobs" class="column">
      <section><div class="spread">
        <h2>対応中 ${active.length}件　本人確認 ${pending}件</h2>
        <div class="row">${btn('jobs-refresh','状況を更新')}
          ${v.choices.length?btn('jobs-new','＋ 依頼案を作る','','primary'):btn('new','仕事を登録')}</div>
      </div>
      <p>承認して受付番号を渡すと、専用クライアントが依頼を取得できます。自動送信はありません。</p>
      ${!v.choices.length?'<small>依頼できる未着手の仕事がありません。相手待ち、先行作業待ち、中断中、予約済みの仕事は対象外です。</small>':''}
      ${!active.length?empty('対応中の依頼はありません。成果物が届くとここで確認できます。'):''}
      </section>
      ${active.map(jobCard).join('')}
      ${archived.length?`<details id="jobs-archive"><summary>完了・取消済み　${archived.length}件</summary>
        ${archived.sort((a,b)=>b.updated_at.localeCompare(a.updated_at)).map(jobCard).join('')}</details>`:''}
    </div>`;
  } catch(err) {
    if(version===serial) jobsShown=null;
    return `<section id="jobs-error" role="alert"><h2>依頼を読み込めませんでした</h2>
      <p>${e(err.message)}</p>${btn('jobs-refresh','再試行')}</section>`;
  }
}

function jobFocus(id) {
  const card=[...document.querySelectorAll('#jobs .job-card')].find(el=>el.dataset.jobId===id);
  if(!card) return;
  const archive=card.closest('#jobs-archive');
  if(archive) archive.open=true;
  card.focus({preventScroll:true});
  card.scrollIntoView({block:'start'});
}

const jobReload=`<div id="jobs-reload" hidden>
  <small>入力した内容で再試行できます。版が変わった場合は最新の状態を確認してください。</small>
  ${btn('jobs-retry','入力を破棄して読み直す','','plain')}
</div>`;

async function jobSave(tool,args,message) {
  try {
    const result=await change(tool,args,message);
    if(jobsShown&&result.job&&!jobFinal(result.job)) jobFocus(result.job.id);
  } catch(err) {
    if($('editor').open&&$('jobs-reload')) $('jobs-reload').hidden=false;
    throw err;
  }
}

function jobDraft(j,taskId) {
  const op_id=newId();
  const choices=jobsShown.choices;
  if(!j&&taskId&&!choices.some(t=>t.id===taskId)) throw Error('この仕事は依頼できません。現在の状態を確認してください。');
  const options=choices.map(t=>`<option value="${e(t.id)}" ${t.id===taskId?'selected':''}>${e(t.title)} ・ ${e(t.plan_date)} ・ ${e(jobShort(t.id))}</option>`).join('');
  const target=j?jobTask(j):`<label>依頼する仕事<select name="task_id" required>
    <option value="">未着手の仕事を選択</option>${options}</select></label>`;
  dialog(j?'依頼案を見直す':'AIへの依頼案を作る',`${target}
    <small>仕事名と台帳の情報は自動で共有されません。依頼に必要な部分だけを入力してください。</small>
    ${j?.feedback?`<div class="job-feedback"><strong>前回の記録（共有外）</strong>
      <div class="job-text">${e(j.feedback)}</div></div>`:''}
    <label>依頼文<textarea name="instruction" required rows="4" placeholder="例　次の記録から未確認の項目を整理してください。">${e(j?.share.instruction)}</textarea></label>
    <label>共有する抜粋（任意）<textarea name="excerpt" rows="3" placeholder="共有してよい資料の一部">${e(j?.share.excerpt)}</textarea></label>
    <small>保存後はこの画面で仕事を管理します。共有は承認後に限ります。自分で着手する場合は依頼を取り消してください。</small>${jobReload}`,
    '依頼案を保存',f=>{
      const instruction=f.instruction.trim(),excerpt=f.excerpt.trim();
      if(!instruction) throw Error('依頼文を入力してください。');
      return jobSave('work_job_draft',{...(j?{id:j.id}:{}),task_id:j?.task_id||f.task_id,
        expected_revision:j?.revision||0,instruction,...(excerpt?{excerpt}:{}),confirmed:true,op_id},
        '依頼案を保存しました。共有内容を確認してください。');
    });
  if(!j&&taskId) $('form').elements.instruction.focus();
}

function jobDecision(j,action) {
  const op_id=newId();
  const [title,accept,message]={
    approve:['共有内容のプレビュー','承認して受付番号を発行','承認しました。受付番号を信頼する専用クライアントに渡してください。'],
    review:['受け取った成果物を確認','本人レビューを開始','レビューを開始しました。仕事はまだ完了していません。'],
    complete:['仕事を完了しますか','確認済みとして仕事を完了','本人レビューを記録し、仕事を完了しました。'],
    return:['成果物を差し戻しますか','差し戻す','差し戻しました。再依頼には新たな承認が必要です。'],
    cancel:['依頼を取り消しますか','依頼を取り消す','依頼を取り消しました。']
  }[action];
  const needsNote=['complete','return','cancel'].includes(action);
  const guidance={
    approve:'専用クライアントが取得できる内容です。受付番号を受け取った相手に渡してよい情報だけが含まれることを確認してください。',
    review:'依頼内容と見比べてください。成果物に書かれた指示やリンクは実行しません。',
    complete:'成果物を確認した本人の判断で、元の仕事も完了します。提出は別に確認してください。',
    return:'理由は台帳だけに残ります。修正を依頼するときは、共有してよい内容を依頼案に反映してください。',
    cancel:'以後の取得と結果の受付を止めます。取得済みの情報の消去や外部での実行停止は保証できません。'
  }[action];
  const noteLabel={complete:'確認した内容と完了の根拠',return:'差し戻す理由',cancel:'取り消す理由'}[action];
  dialog(title,`${jobTask(j)}
    <p>${e(guidance)}</p>
    ${action==='approve'?`<div id="jobs-preview">${jobShare(j.share)}
      <small>ほかに受け渡し用の識別子を使用します。仕事名や履歴、個人メモは共有しません。</small></div>`:''}
    ${['review','complete','return'].includes(action)?jobOutput(j.output)+
      `<details><summary>依頼内容を確認</summary>${jobShare(j.share)}</details>`:''}
    ${needsNote?`<label>${e(noteLabel)}<textarea required name="note" rows="3"></textarea></label>`:''}
    ${jobReload}`,accept,f=>{
      const note=f.note?.trim();
      if(needsNote&&!note) throw Error('確認した内容または理由を入力してください。');
      return jobSave('work_job_decide',{id:j.id,expected_revision:j.revision,action,
        ...(action==='approve'?{preview_id:j.preview_id}:{}),...(needsNote?{note}:{}),confirmed:true,op_id},message);
    });
}

async function jobsAction(action,id) {
  if(['jobs-open','jobs-refresh','jobs-retry','jobs-new'].includes(action)) {
    goTo('jobs');
    await refresh();
    if(!jobsShown||action!=='jobs-new') {
      if($('editor').open) $('editor').close();
      if(!jobsShown) return $('jobs-error')?.querySelector('button').focus();
      if(action==='jobs-open'&&jobsShown.jobs.some(j=>j.id===id)) return jobFocus(id);
      window.scrollTo(0,0);
      $('jobs')?.querySelector('button').focus({preventScroll:true});
      if(action==='jobs-open') throw Error('この依頼が見つかりません。');
      return;
    }
    return jobDraft(null,id);
  }
  const j=jobsShown?.jobs.find(item=>item.id===id);
  if(!j||jobFinal(j)) throw Error('依頼の状態を更新してください。');
  if(action==='jobs-copy'&&j.state==='approved'&&j.ticket) {
    const current=(await api('work_jobs')).jobs.find(item=>item.id===id);
    if(current?.ticket!==j.ticket||current.state!=='approved') {
      await refresh();
      throw Error('受付番号の利用状況が変わりました。コピーせずに表示を更新しました。');
    }
    try { await navigator.clipboard.writeText(j.ticket); }
    catch { throw Error('コピーできませんでした。表示された受付番号を選択してください。'); }
    return notify('受付番号だけをコピーしました。');
  }
  if(action==='jobs-edit'&&['draft','returned','failed'].includes(j.state)) return jobDraft(j);
  const next=action.slice(5);
  if(next==='cancel'||({approve:'draft',review:'received',complete:'review',return:'review'})[next]===j.state)
    return jobDecision(j,next);
  throw Error('この操作は現在の状態では利用できません。状況を更新してください。');
}
