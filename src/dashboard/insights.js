'use strict';

// Keep the exact evidence, sample versions and policy shown together. Never
// silently refresh a suggestion before sending a user's decision about it.
let insightsShown;
const insightStates={pending:'未確認',confirmed:'確認済み',excluded:'除外済み',missing:'欠測'};
const insightMins=(n,signed=false)=>Number.isFinite(n)?(signed&&n>0?'+':'')+n+'分':'—';
const insightTime=s=>s&&Number.isFinite(Date.parse(s))?new Date(s).toLocaleString('ja-JP',{
  year:'numeric',month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false
}):'日時不明';

function insightProof(s) {
  return `<div class="insight-proof">
    <small>仕事ID　${e(s.task_id)}</small>
    ${s.intervals.map(i=>`<small>${e(insightTime(i.start))} 〜 ${e(insightTime(i.end))}　${e(i.why)}${i.task_id!==s.task_id?' ・ 引き継ぎ元 '+e(i.task_id):''}</small>`).join('')}
    ${s.evidence?`<p>${e(s.evidence)}</p>`:''}
  </div>`;
}

function insightSample(s) {
  const valid=s.status!=='missing'&&s.measured_min>0;
  const action=s.status==='pending'?'時間を確認':s.status==='excluded'?'再び含める':'実績を修正';
  return `<div class="item" data-sample="${e(s.task_id)}" role="group" aria-label="${e(s.title)}">
    <div class="title">
      <strong>${e(s.title)}</strong>
      <small>完了　${e(insightTime(s.closed_at))} ・ ${e(s.task_id.slice(-8))}</small>
      <p>着手時の見積 ${insightMins(s.estimate_min)} ・ 計測 ${insightMins(s.measured_min)}
        ${s.status==='confirmed'?` ・ 実績 ${insightMins(s.actual_min)} ・ 差 ${insightMins(s.delta_min,true)}`:''}</p>
      ${s.reason?`<small>${e(s.reason)}</small>`:''}
      <details><summary>計測の根拠</summary>${insightProof(s)}</details>
    </div>
    <div class="row">
      ${badge(insightStates[s.status],s.status==='pending')}
      ${valid?btn('insights-review',action,s.task_id):''}
      ${valid&&s.status!=='excluded'?btn('insights-exclude','除外',s.task_id,'plain'):''}
    </div>
  </div>`;
}

function insightSignalList(signals) {
  const sets=[
    ['割り込み',signals.interruptions,'割り込み終了から復帰まで','resume_min',signals.median_resume_min],
    ['持ち越し',signals.carries],
    ['初回返答',signals.replies,'登録から受領まで','minutes',signals.median_reply_min]
  ];
  return `<details id="insights-signals" ${$('insights-signals')?.open?'open':''}>
    <summary>割り込み ${signals.interruptions.length}件 ・ 持ち越し ${signals.carries.length}件 ・ 初回返答 ${signals.replies.length}件</summary>
    <div class="insight-signals">
    ${sets.map(([title,rows,span,key,median])=>{
      const count=rows.filter(r=>Number.isFinite(r[key])).length;
      return `<div><h3>${title}　${rows.length}件</h3>
        ${span?`<small>${span}の中央値　${insightMins(median)}（${count}件）</small>`:''}
        ${rows.map(r=>`<div class="item"><div class="title">
          <strong>${e(r.title)}</strong>
          <small>${e(insightTime(r.at))}${key?' ・ '+(Number.isFinite(r[key])?insightMins(r[key]):'時間は欠測'):''}</small>
          <details><summary>根拠</summary><p>${e(r.evidence||'記録なし')}</p><small>台帳ID　${e(r.id)}</small></details>
        </div></div>`).join('')||empty('期間内の記録はありません。')}
      </div>`;
    }).join('')}
    </div></details>`;
}

function insightPolicy({policy:p,suggestion:x,stats}) {
  const offered=stats.comparable>=x.minimum&&x.minutes>0;
  return `<div id="insights-policy">
    <div class="spread">
      <h3>新しい仕事の見積に足す時間</h3>
      ${badge(p.enabled?insightMins(p.minutes)+'を採用中':p.revision?'停止中':'未採用')}
    </div>
    ${offered?`<p>今回の提案　<strong>＋${insightMins(x.minutes)}</strong></p>`:''}
    <p>${e(x.reason)}</p>
    ${p.revision&&p.reason?`<details><summary>前回の判断</summary>
      <p>${e(p.reason)}</p>
      ${p.from&&p.to&&p.stats?`<small>${e(p.from)} 〜 ${e(p.to)} ・ 比較 ${e(p.stats.comparable)}件 ・ 差の中央値 ${insightMins(p.stats.median_delta_min,true)}</small>`:''}
    </details>`:''}
    ${offered||p.enabled?`<p class="muted">登録時に選んだ仕事にだけ加算します。既存の見積や提出期限は変わりません。</p>
      <div class="row">
        ${offered&&(!p.enabled||x.minutes!==p.minutes)?btn('insights-adopt','提案を確認','','primary'):''}
        ${p.enabled?btn('insights-edit','追加時間を修正')+btn('insights-stop','追加を停止','','plain'):''}
      </div>`:''}
  </div>`;
}

async function insightsPanel(date) {
  const version=serial;
  try {
    const v=await api('work_insights',{date});
    if(version!==serial) return '';
    const {samples,stats:s}=v;
    const pending=samples.filter(r=>r.status==='pending');
    const expanded=$('insights-samples')?.open??(pending.length>0);
    const samplesInOrder=[...pending,...samples.filter(r=>r.status!=='pending')];
    insightsShown=v;
    return `<section id="insights" aria-labelledby="insights-heading">
      <div class="spread"><h2 id="insights-heading">見積と実作業時間</h2>
        <small>${e(v.from)} 〜 ${e(v.to)}（${e(v.days)}日間）</small></div>
      <div class="insight-overview">
        <div><h3>実績から見積を引いた差</h3>
          <p class="insight-value">${insightMins(s.median_delta_min,true)} <small>中央値 ・ 比較できた ${e(s.comparable)}件</small></p>
          <p>完了 ${e(s.completed)}件 ・ 計測 ${e(s.measured)}件 ・ 欠測 ${e(s.missing)}件</p>
          <p>確認済み ${e(s.confirmed)}件 ・ 未確認 ${pending.length}件 ・ 除外 ${e(s.excluded)}件</p>
          <small>着手時に見積があり、実作業時間を確認した仕事だけで比較します。プラスの値は見積より長くかかった分数です。</small>
        </div>
        ${insightPolicy(v)}
      </div>
      <details id="insights-samples" ${expanded?'open':''}>
        <summary>仕事ごとの実績　${samples.length}件${pending.length?'（未確認 '+pending.length+'件）':''}</summary>
        <p class="muted">着手と再開から計測します。相手待ちや中断中は含めません。開始・終了の記録が足りない仕事は欠測です。</p>
        ${samplesInOrder.map(insightSample).join('')||empty('期間内に完了した仕事はありません。')}
      </details>
      ${insightSignalList(v.signals)}
    </section>`;
  } catch(err) {
    if(version===serial) insightsShown=null;
    return `<section id="insights"><h2>実績を読み込めませんでした</h2>
      <p class="danger">${e(err.message)}</p>${btn('insights-retry','もう一度読み込む')}</section>`;
  }
}

function insightReload() {
  return `<div id="insights-reload" hidden>
    <small>入力を破棄して最新の台帳を読み直すこともできます。</small>
    ${btn('insights-retry','最新の記録を読み込む','','plain')}</div>`;
}

async function insightSave(action,args,message) {
  try { await change(action,args,message); }
  catch(err) {
    if($('editor').open&&$('insights-reload')) $('insights-reload').hidden=false;
    throw err;
  }
}

function insightReview(s,exclude) {
  if(!s||s.status==='missing'||!(s.measured_min>0)) throw Error('計測区間を再確認してください。');
  const op_id=newId();
  const minutes=s.actual_min??s.measured_min;
  const evidence=exclude?'見積との比較から除外する':'計測した作業区間を確認';
  dialog(exclude?'実績を比較から除外しますか':'実作業時間を確認',
    `<h3>${e(s.title)}</h3><p>着手時の見積 ${insightMins(s.estimate_min)} ・ 計測 ${insightMins(s.measured_min)}</p>
    ${exclude?'<p>計測記録は残り、後から比較に戻せます。</p>':
      input('actual_min','実作業時間（分）',`type="number" min="1" max="${e(s.measured_min)}" required value="${e(minutes)}"`)+
      '<small>未記録の休憩や待ち時間があれば、その分を引いてください。区間を確かめられない場合は除外できます。</small>'}
    ${input('evidence','判断の根拠',`required maxlength="500" value="${e(evidence)}"`)}
    <details><summary>計測した区間と前回の判断</summary>${insightProof(s)}</details>
    ${insightReload()}`,exclude?'比較から除外する':'実績を確定する',f=>
    insightSave('work_time_review',{id:s.task_id,expected_revision:s.revision,action:exclude?'exclude':'confirm',
      ...(!exclude?{actual_min:Number(f.actual_min)}:{}),evidence:f.evidence.trim(),confirmed:true,op_id},
      exclude?'比較から除外しました':'実作業時間を記録しました'));
}

function insightAllowance(v,action) {
  const {policy:p,suggestion:x}=v;
  const stop=action==='stop', adopt=action==='adopt';
  if(adopt?!(v.stats.comparable>=x.minimum&&x.minutes>0):!p.enabled) throw Error('最新の提案を確認してください。');
  const initial=adopt?x.minutes:p.minutes, op_id=newId();
  const reason=stop?'新しい仕事への加算を停止する':adopt?'確認した実績をもとに追加時間を決める':'次回の見積に使う時間を調整する';
  dialog(stop?'追加時間の利用を停止しますか':adopt?'提案を確認して採用':'追加時間を修正',
    `<p>${e(v.from)} 〜 ${e(v.to)} ・ 比較できた ${e(v.stats.comparable)}件</p>
    <p>${e(x.reason)}</p>${p.enabled?`<p>採用中　＋${insightMins(p.minutes)}</p>`:''}
    ${stop?'<p>登録時の追加ボタンを表示しなくなります。既存の仕事と計測記録は残ります。</p>':
      input('minutes','新しい見積に足す時間（分）',`type="number" min="1" max="120" required value="${e(initial)}"`)+
      '<small>1〜120分で調整できます。新規登録で本人が選んだときだけ、入力した見積に加算します。</small>'}
    ${input('reason','判断の理由',`required maxlength="500" value="${e(reason)}"`)}
    ${insightReload()}`,stop?'追加を停止する':adopt?'この時間を採用する':'追加時間を更新する',f=>
    insightSave('work_allowance',{date:v.date,revision:x.revision,expected_revision:p.revision,
      action:adopt&&Number(f.minutes)!==x.minutes?'edit':action,...(!stop?{minutes:Number(f.minutes)}:{}),
      reason:f.reason.trim(),confirmed:true,op_id},stop?'追加を停止しました':'新規登録で追加時間を選べます'));
}

async function insightsAction(action,id) {
  if(action==='insights-retry') {
    await refresh();
    if($('editor').open) $('editor').close();
    return;
  }
  const v=insightsShown;
  if(!v) throw Error('実績を読み込み直してください。');
  if(action==='insights-review'||action==='insights-exclude')
    return insightReview(v.samples.find(row=>row.task_id===id),action==='insights-exclude');
  if(['insights-adopt','insights-edit','insights-stop'].includes(action))
    return insightAllowance(v,action.slice('insights-'.length));
}
