'use strict';

// Keep the proposal and its revision together. Confirmation never fetches a
// newer proposal behind the user's back, even if another client has written.
let forecastShown;
const forecastStatus={...calendarLabels,closed:'終了済み',invalid:'予定が不明'};
const forecastOpen=t=>isOpen(t)||t.state==='backlog';
const forecastDayLabel=date=>date?new Date(date+'T12:00:00').toLocaleDateString('ja-JP',
  {month:'numeric',day:'numeric',weekday:'short'}):'予定日未定';
const forecastMinutes=n=>Number.isFinite(n)?n+'分':'未判定';
const forecastPeriod=r=>r.start+'〜'+r.end;
const forecastMissing=d=>!['off','closed','confirmed','complete'].includes(d.status);

function forecastOptions(view) {
  const {suggestions,risks,days}=view;
  const missing=days.filter(forecastMissing);
  const short=days.filter(d=>d.shortage_min>0).length;
  const summary=short?`${short}日で時間が不足します`:risks.length?'先に確認したい仕事があります':
    missing.length?'未確認の予定があります':'確認した範囲で不足はありません';
  const unknown=missing.length?`<p class="muted">予定を確認できない ${missing.length}日は、空き時間に含めていません。</p>`:'';
  return `<section id="forecast-suggestions">
    <div class="spread"><h2>${summary}</h2>
      <small>${e(forecastDayLabel(view.date))} 〜 ${e(forecastDayLabel(view.through))}</small></div>
    ${unknown}
    ${suggestions.length?`<p>前倒し案を1件選んでください。確定するたびに残りの予定を計算し直します。</p>
      ${suggestions.map(s=>`<div class="item forecast-proposal">
        <div class="title"><strong>${e(s.title)}</strong>
          <span>${e(forecastDayLabel(s.from))} から ${e(forecastDayLabel(s.to))} ${e(forecastPeriod(s))} へ</span>
          <details><summary>この案の根拠</summary><small>${e(s.reason)}</small></details></div>
        ${badge((s.kind==='part'?'一部 ':'全体 ')+forecastMinutes(s.minutes))}
        ${btn('forecast-advance','前倒しを確認',s.id,'primary')}</div>`).join('')}`:
      risks.length?'<p>今の条件で前倒しできる枠がありません。下の理由を確認し、必要なら作業範囲や期限を相談してください。</p>':
      !days.some(d=>d.slots.length)?empty('この期間に割り当てた仕事はありません。'):''}
  </section>`;
}

function forecastRisks(view) {
  if(!view.risks.length) return '';
  return `<section id="forecast-risks"><h2>確認・相談する仕事　${view.risks.length}件</h2>
    ${view.risks.map(r=>{
      const t=task(r.task_id);
      const wait=data.blockers[r.task_id]||[];
      return `<div class="item">
        <div class="title"><strong>${e(r.title)}</strong>
          <small>${e(forecastDayLabel(r.date))} ・ ${e(r.reason)}</small></div>
        ${r.shortage_min>0?badge(forecastMinutes(r.shortage_min)+'不足',true):''}
        ${r.delivery_id?btn('delivery','提出の約束を確認',r.delivery_id):''}
        ${wait.map(c=>btn('promise',c.counterparty+'に確認',c.id)).join('')}
        ${t&&forecastOpen(t)?btn('forecast-estimate',t.estimate_min?'残り時間を調整':'見積を入力',t.id):''}
        ${t&&forecastOpen(t)?btn('forecast-dependency','前提と分割',t.id):''}
      </div>`;
    }).join('')}</section>`;
}

function forecastDay(d) {
  const missing=forecastMissing(d), unavailable=['off','closed'].includes(d.status);
  const known=!missing&&!unavailable&&Number.isFinite(d.available_min);
  const status=forecastStatus[d.status]||'未確認';
  const capacity=known?'空き '+forecastMinutes(d.remaining_min):status;
  const open=document.getElementById('forecast-'+d.date)?.open;
  return `<div class="forecast-day" data-date="${e(d.date)}">
    <details id="forecast-${e(d.date)}" ${open?'open':''}>
      <summary><time datetime="${e(d.date)}">${e(forecastDayLabel(d.date))}</time>
        ${d.shortage_min>0?badge(forecastMinutes(d.shortage_min)+'不足',true):''}
        ${missing?badge(status,true):!known||!d.shortage_min?`<span>${e(capacity)}</span>`:''}
        ${known&&!d.shortage_min&&d.issues.length?badge('要確認',true):''}
      </summary>
      <div class="forecast-detail">
        ${known?`<small>${e(status)} ・ 予定 ${e(forecastMinutes(d.busy_min))}</small>
          <p>予定を除いた枠 ${e(forecastMinutes(d.available_min))} ・ 空き ${e(forecastMinutes(d.remaining_min))}</p>
          ${d.reserved_min?`<small>割り当てのうち ${e(forecastMinutes(d.reserved_min))}は仮確保です。</small>`:''}`:
          missing?'<p>勤務枠と予定を確認するまで、新しい仕事を入れられるか判断できません。</p>':''}
        ${d.issues.map(issue=>`<p class="danger">${e(issue)}</p>`).join('')}
        ${d.slots.map(s=>`<div class="forecast-slot"><time>${e(forecastPeriod(s))}</time>
          <span>${e(s.title)} ${s.tentative?badge('仮確保',true):''}</span></div>`).join('')}
        ${known&&d.free.length?`<p class="muted">空き枠　${e(d.free.map(forecastPeriod).join('、'))}</p>`:''}
        ${unavailable&&!d.issues.length?'<small>割り当て先から除外しています。</small>':''}
      </div>
    </details>
    ${d.status==='closed'?'':`<button type="button" class="small" data-do="calendar" data-id="${e(d.date)}"
      aria-label="${e(forecastDayLabel(d.date))}の勤務枠と予定を確認">${missing?'予定を確認':'勤務枠'}</button>`}
  </div>`;
}

function forecastWeek(days,title) {
  if(!days.length) return '';
  const known=days.filter(d=>['confirmed','complete'].includes(d.status)).length;
  return `<section class="forecast-week"><div class="spread"><h2>${title}</h2><small>計算できる日 ${known}日</small></div>
    ${days.map(forecastDay).join('')}</section>`;
}

// An explicit requirement for continuous work on a deliverable wins over
// the task preference. Do not automatically split an ordinary task.
function forecastRules(id,stored) {
  const linked=openDeliveries().filter(d=>d.lineage_ids.includes(id));
  const fixed=linked.some(d=>d.continuous!==false);
  const preference=stored?.continuous??(fixed||!linked.length);
  return {fixed,continuous:fixed||preference,preference};
}
function forecastDependencies(deps) {
  const rows=new Map(deps.items.map(r=>[r.task_id,r]));
  const tasks=data.portfolio.tasks.filter(forecastOpen);
  const byId=new Map(data.portfolio.tasks.map(t=>[t.id,t]));
  const active=$('forecast-dependencies')?.open||Object.keys(deps.errors||{}).length;
  return `<section><details id="forecast-dependencies" ${active?'open':''}>
    <summary>仕事の順序と分割　${tasks.length}件</summary>
    <p class="muted">先に終える仕事や、連続した時間が必要かどうかを設定します。</p>
    ${tasks.map(t=>{
      const r=rows.get(t.id),error=deps.errors?.[t.id];
      const names=(r?.predecessor_ids||[]).map(id=>byId.get(id)?.title||r.predecessor_titles?.[id]||id);
      return `<div class="item" data-row="${e(t.id)}" tabindex="-1">
        <div class="title"><strong>${e(t.title)}</strong>
          <small>${e(forecastDayLabel(t.plan_date))} ・ ${e(t.id.slice(-8))} ・ ${forecastRules(t.id,r).continuous?'連続':'分割可'}</small>
          ${names.length?`<p>先に　${e(names.join('、'))}</p>`:''}
          ${error?`<p class="danger">${e(error)}</p>`:''}
        </div>${btn('forecast-dependency','前提と分割',t.id)}
      </div>`;
    }).join('')||empty('予定中または未計画の仕事はありません。')}
  </details></section>`;
}

async function forecastPage() {
  const version=serial;
  try {
    const v=await api('work_forecast',{date:data.date});
    if(version!==serial) return '';
    forecastShown=v;
    return `<div id="forecast-view" class="column">
      ${forecastOptions(v)}${forecastRisks(v)}
      <div class="forecast-weeks">
        ${forecastWeek(v.days.filter(d=>d.week==='this'),'今日から今週末')}
        ${forecastWeek(v.days.filter(d=>d.week==='next'),'来週')}
      </div>
      ${forecastDependencies(v.dependencies)}
    </div>`;
  } catch(err) {
    if(version===serial) forecastShown=null;
    return `<section><h2>見通しを取得できませんでした</h2><p>${e(err.message)}</p>
      ${btn('forecast-refresh','もう一度読み込む')}</section>`;
  }
}

const forecastRetry=id=>`<div id="forecast-retry" hidden>${btn('forecast-refresh','最新の状態を読み込む',id,'plain')}</div>`;
async function forecastCommit(action,args,message) {
  try { return await change(action,args,message); }
  catch(err) {
    if($('editor').open&&$('forecast-retry')) $('forecast-retry').hidden=false;
    throw err;
  }
}

function forecastAdvance(id) {
  const v=forecastShown,s=v?.suggestions.find(item=>item.id===id);
  if(!s) throw Error('前倒し案を再表示してください。');
  const op_id=newId(),part=s.kind==='part';
  dialog('前倒しの内容を確認',`<h3>${e(s.title)}</h3>
    <p>元の予定　${e(dateLabel(s.from))}<br>前倒し先　${e(dateLabel(s.to))} ${e(forecastPeriod(s))}</p>
    <p class="alert">${part?`先に進める${e(forecastMinutes(s.minutes))}を新しい仕事にし、元の見積をその分だけ減らします。先行分の完了後に残りの仕事を始められます。`:
      `この仕事の${e(forecastMinutes(s.minutes))}をまとめて移します。提出期限は変わりません。`}</p>
    ${input('reason','前倒しする理由',`required maxlength="500" value="${e(s.reason)}"`)}
    <small>この台帳の予定だけを変更します。外部カレンダーは更新しません。</small>
    ${forecastRetry('')}`,'この案で前倒しする',f=>forecastCommit('work_advance',
      {date:v.date,revision:v.revision,suggestion_id:s.id,reason:f.reason.trim(),op_id,confirmed:true},
      '前倒しを記録し、見通しを更新しました'));
}

async function forecastDependency(id) {
  const t=task(id);
  if(!t||!forecastOpen(t)) throw Error('対象の仕事を再表示してください。');
  const deps=page==='forecast'&&forecastShown?forecastShown.dependencies:await api('work_dependencies');
  const r=deps.items.find(item=>item.task_id===id), selected=new Set(r?.predecessor_ids||[]);
  const byId=new Map(data.portfolio.tasks.map(x=>[x.id,x]));
  const ids=new Set([...selected,...data.portfolio.tasks.filter(forecastOpen).map(x=>x.id)]);
  ids.delete(id);
  const op_id=newId(),rule=forecastRules(id,r);
  dialog('仕事の順序と分割',`<h3>${e(t.title)}</h3><small>${e(forecastDayLabel(t.plan_date))} ・ ${e(id.slice(-8))}</small>
    ${r?.inherited_from?'<p class="muted">元の仕事の条件を引き継いでいます。変更はこの仕事から適用します。</p>':''}
    ${deps.errors?.[id]?`<p class="danger">${e(deps.errors[id])}</p>`:''}
    <fieldset id="forecast-prerequisites"><legend>この仕事の前に完了するもの</legend>
      ${ids.size>6?input('filter_tasks','仕事を絞り込む','type="search"'):''}
      ${[...ids].map(key=>{
        const other=byId.get(key),title=other?.title||r?.predecessor_titles?.[key]||key;
        return `<label><input type="checkbox" name="predecessor_ids" value="${e(key)}" ${selected.has(key)?'checked':''}>
          ${e(title)} <small>${other?e(states[other.state]):'以前の記録'} ・ ${e(key.slice(-8))}</small></label>`;
      }).join('')||'<small>先に終える仕事の候補はありません。</small>'}
      <small id="forecast-selected" aria-live="polite"></small>
    </fieldset>
    <label><input name="continuous" type="checkbox" ${rule.continuous?'checked':''} ${rule.fixed?'disabled':''}>連続した時間を確保する</label>
    <small>${rule.fixed?'関連する提出で連続作業が必要です。':'チェックを外すと、複数の空き枠に分けた試算や、一部だけの前倒しを許可します。'}</small>
    ${r?.evidence?`<p class="muted">現在の根拠　${e(r.evidence)}</p>`:''}
    ${input('evidence','設定の根拠','required maxlength="500" placeholder="例　金額を確認してから見積を作成"')}
    ${forecastRetry(id)}`,'この条件で保存',f=>forecastCommit('work_dependency',{
      task_id:id,expected_revision:r?.revision??0,confirmed:true,op_id,evidence:f.evidence.trim(),
      continuous:rule.fixed?rule.preference:!!f.continuous,predecessor_ids:new FormData($('form')).getAll('predecessor_ids')
    },'前提と分割の条件を保存しました'));
  const list=$('forecast-prerequisites');
  const choices=[...list.querySelectorAll('[name=predecessor_ids]')];
  function update() {
    const search=($('form').elements.filter_tasks?.value||'').trim().toLowerCase();
    for(const x of choices) x.parentElement.hidden=!x.checked&&!x.parentElement.textContent.toLowerCase().includes(search);
    $('forecast-selected').textContent=choices.length?`選択中 ${choices.filter(x=>x.checked).length}件。前提を外すにはチェックを外します。`:'';
  }
  list.oninput=update;
  update();
  ($('form').elements.filter_tasks||choices[0]||$('form').elements.continuous)?.focus();
}

async function forecastAction(action,id) {
  if(action==='forecast-advance') return forecastAdvance(id);
  if(action==='forecast-dependency') return forecastDependency(id);
  if(action==='forecast-estimate') {
    const t=task(id);
    if(!t||!forecastOpen(t)) throw Error('対象の仕事を再表示してください。');
    return dialog('見積を入力',`<p>${e(t.title)} ・ ${e(forecastDayLabel(t.plan_date))}</p>
      ${input('minutes','残りの作業時間（分）',`type="number" min="1" max="10080" required value="${e(t.estimate_min??'')}"`)}
      ${forecastRetry('')}`,'保存して再計算',f=>forecastCommit('adjust_estimate',
        {id,state:t.state,previous_min:t.estimate_min,estimate_min:Number(f.minutes)},'見積を入力し、見通しを更新しました'));
  }
  if(action==='forecast-refresh') {
    await refresh();
    if($('editor').open) $('editor').close();
    if(id) return forecastDependency(id);
  }
}
