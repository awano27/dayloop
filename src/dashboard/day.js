'use strict';

// Which step of the day the user is at. The server decides the period from the clock.
function dayPhase() {
  if(closed()) return 'closed';
  if(data.brief.period==='evening') return 'close';
  const pending=data.tasks.some(isOpen)||!data.tasks.length;
  if(pending&&(!data.day?.plan_confirmed_at||data.brief.plan_changed)) return 'plan';
  return pending?'work':'close';
}
// A closed day can be confirmed again while a promise still waits for an answer.
const closable = () => !closed()||due().length+updates().length>0;
const clockTime = iso => localInput(new Date(iso)).slice(11,16);
function dayRail() {
  const ts=data.tasks, done=ts.filter(t=>t.state==='done').length, open=ts.filter(isOpen).length;
  const now=dayPhase(), day=data.day||{}, changed=data.brief.plan_changed;
  const confirmed=day.plan_confirmed_at&&!changed;
  const lead=id=>now===id?'primary small':'small';
  const phases=[
    {id:'plan',when:'朝',title:'計画する',done:closed()||!!confirmed,
      note:e(confirmed?`計画確定 ${clockTime(day.plan_confirmed_at)}`:closed()?'未確定のまま終了':
        changed?'確定後に変更あり':ts.length?'計画は未確定':'仕事を登録します'),
      actions:closed()?'':btn('preview-day','仮計画を見る','','plain')+
        (confirmed?'':btn('plan',changed?'変更後の計画を確認':'計画を確定',data.date,ts.length?lead('plan'):'small'))},
    {id:'work',when:'日中',title:'進める',done:closed()||ts.length>0&&!open,
      note:`<div class="progress"><strong>${done} / ${ts.length}</strong><small>完了 ・ 返答待ちで止まっている作業 ${data.waiting_count}件</small></div>
        <progress aria-label="完了したタスク" max="${ts.length||1}" value="${done}"></progress>`,actions:''},
    {id:'close',when:'夕',title:'終える',done:closed(),
      note:e(closed()?`日誌を保存 ${clockTime(day.closed_at)}`:open?`未確定 ${open}件`:
        ts.length?'日誌を保存できます':'日誌を保存します'),
      actions:closable()?btn('closure','終業前の確認',data.date,lead('close')):''},
  ];
  return `<ol class="rail" aria-label="1日の流れ">${phases.map((p,i)=>{
    const state=p.done?'done':p.id===now?'now':'todo';
    return `<li class="phase" data-phase="${p.id}" data-state="${state}" ${state==='now'?'aria-current="step"':''}>
      <span class="phase-mark" aria-hidden="true">${p.done?icon('check'):i+1}</span>
      <div class="phase-head"><small>${p.when}</small><strong>${p.title}</strong>${p.done?'<span class="sr-only">（済み）</span>':''}</div>
      <div class="phase-note">${p.note}</div>
      ${p.actions?`<div class="row">${p.actions}</div>`:''}</li>`;
  }).join('')}</ol>`;
}

// The demo opens mid-afternoon with no instructions on screen, so the card lists what to try.
function demoGuide() {
  const steps=[
    ['急な依頼を引き受けるか決める','「4つの案を比較する」で選んで登録',!data.candidates.length],
    ['相手の返答を記録する','仕入先の行の「返答あり」',data.commitments.some(c=>c.status!=='waiting')],
    ['1日を終える','「終業前の確認」で日誌を保存',closed()],
  ];
  return `<section class="demo-guide"><div class="eyebrow">デモモード ・ 15時の計画</div>
    <ol>${steps.map(([title,text,done])=>`<li class="${done?'done':''}"><strong>${title}${done?'<span class="sr-only">（済み）</span>':''}</strong><small>${text}</small></li>`).join('')}</ol>
    <small>一時フォルダのサンプルです。外部連携は無効です。</small></section>`;
}

const minutesOf = hhmm => Number(hhmm.slice(0,2))*60+Number(hhmm.slice(3,5));
// An ISO stamp as minutes from the start of the shown day. Other days fall outside 0 to 1440.
function minutesToday(stamp) {
  const d=new Date(stamp);
  return Number.isNaN(d.getTime())?null:Math.round((d-new Date(data.date+'T00:00'))/60000);
}
const timeBrief = cap => cap.calendar_status==='off'?'休業日':
  `${knownCalendar(cap.calendar_status)&&!cap.invalid_events?'空き':'参考'} ${Math.max(0,cap.free_min-cap.reserved_min)}分`;
function dayTimeline() {
  const cal=data.calendar, cap=data.capacity;
  if(cal.off||cap.calendar_status==='off') return '';
  const from=minutesOf(cal.start), to=minutesOf(cal.end);
  if(!(to>from)) return '';
  const kinds={work:'作業の目安',hold:'仮確保',buffer:'予約の余白',meeting:'予定'};
  const spans=[
    ...cal.busy.map(m=>({kind:'meeting',from:minutesOf(m.start),to:minutesOf(m.end),label:m.subject})),
    ...data.events.map(x=>({kind:'meeting',from:minutesToday(x.start),to:minutesToday(x.end),label:x.subject})),
    ...cap.reservations.map(s=>({kind:'hold',from:minutesOf(s.start),to:minutesOf(s.end),label:s.title,id:s.id})),
    ...cap.booking_holds.map(s=>({kind:'buffer',from:minutesOf(s.start),to:minutesOf(s.end),label:s.title,id:s.id})),
    ...cap.slots.map(s=>({kind:'work',from:minutesOf(s.start),to:minutesOf(s.end),label:s.title,id:s.id})),
  ].filter(s=>s.from!=null&&s.to!=null&&s.to>from&&s.from<to&&s.to>s.from)
    .map(s=>({...s,from:Math.max(s.from,from),to:Math.min(s.to,to)})).sort((a,b)=>a.from-b.from);
  const clock=m=>`${String(Math.floor(m/60)).padStart(2,'0')}:${String(m%60).padStart(2,'0')}`;
  const at=minutesToday(planningNow()), nowShown=!closed()&&at!=null&&at>=from&&at<=to;
  const dues=cap.deadlines.map(d=>({id:d.id,at:minutesToday(d.deadline),label:`${d.recipient} / ${d.artifact}`}))
    .filter(d=>d.at!=null&&d.at>=0&&d.at<1440).map(d=>({...d,pin:Math.min(Math.max(d.at,from),to)})).sort((a,b)=>a.at-b.at);
  // Deadlines on one spot share a mark, or only the last one could be pressed.
  const flags=[...new Set(dues.map(d=>d.pin))].map(pin=>dues.filter(d=>d.pin===pin));
  const step=to-from>600?120:60;
  const ticks=[];
  for(let m=Math.ceil(from/step)*step;m<=to;m+=step) ticks.push(m);
  const used=[...new Set(spans.map(s=>s.kind))];
  // Each mark opens what it stands for. One the page cannot find opens the whole allocation.
  const mark=(css,[action,id],place,text,inner='')=>
    `<button type="button" class="${css}" data-do="${action}" data-id="${e(id)}" ${place} title="${e(text)}" aria-label="${e(text)}">${inner}</button>`;
  const opens=s=>s.kind==='meeting'?['calendar',data.date]:task(s.id)?['edit-task',s.id]:['replan',''];
  return `<div class="timeline" data-from="${from}" data-to="${to}" role="group" aria-label="今日の時間割　${e(`${cal.start}〜${cal.end}${nowShown?`、現在 ${clock(at)}`:''}`)}">
    <div class="lane">
      ${nowShown&&at>from?`<span class="seg past" data-from="${from}" data-to="${at}"></span>`:''}
      ${spans.map(s=>mark(`seg ${s.kind}`,opens(s),`data-from="${s.from}" data-to="${s.to}"`,
        `${clock(s.from)}〜${clock(s.to)}　${s.label}（${kinds[s.kind]}）`,`<b>${e(s.label)}</b>`)).join('')}
    </div>
    ${flags.map(group=>mark('due',group.length===1&&openDeliveries().some(x=>x.id===group[0].id)?['delivery',group[0].id]:['replan',''],
      `data-at="${group[0].pin}"`,group.map(d=>`${clock(d.at)}　提出期限　${d.label}`).join('、'))).join('')}
    ${nowShown?`<span class="now" data-at="${at}" aria-hidden="true"><i>${clock(at)}</i></span>`:''}
    ${ticks.map(m=>`<span class="tick" data-at="${m}" aria-hidden="true">${m/60}</span>`).join('')}
  </div>
  ${used.length||dues.length?`<p class="legend" aria-hidden="true">${used.map(k=>`<span class="key ${k}">${kinds[k]}</span>`).join('')}${dues.length?'<span class="key due">提出期限</span>':''}</p>`:''}`;
}
// Positions come from data attributes because the page's CSP refuses inline styles in markup.
function placeTimeline() {
  for(const strip of document.querySelectorAll('.timeline')) {
    const from=Number(strip.dataset.from), length=Number(strip.dataset.to)-from;
    const share=m=>`${(Number(m)-from)/length*100}%`;
    for(const mark of strip.querySelectorAll('[data-at]')) mark.style.left=share(mark.dataset.at);
    placeDeadlines(strip,length);
    for(const span of strip.querySelectorAll('.lane [data-from]')) {
      span.style.left=share(span.dataset.from);
      span.style.width=`${(span.dataset.to-span.dataset.from)/length*100}%`;
      span.classList.toggle('tight',span.offsetWidth<44);
      span.classList.toggle('slim',span.offsetWidth<24);
    }
  }
}
// A deadline's mark is 24 px wide to press, less where another one is near. Marks that cover each other
// all open the whole allocation, because a press cannot tell which one was meant.
function placeDeadlines(strip,length) {
  const width=strip.clientWidth, marks=[...strip.querySelectorAll('.due')];
  if(!width) return;
  const x=marks.map(mark=>Number(mark.dataset.at)/length*width);
  const covered=i=>i>0&&x[i]-x[i-1]<12;
  for(const mark of marks) mark.own??={do:mark.dataset.do,id:mark.dataset.id,text:mark.title};
  marks.forEach((mark,i)=>{
    let first=i, last=i;
    while(covered(first)) first--;
    while(covered(last+1)) last++;
    const alone=first===last, text=marks.slice(first,last+1).map(m=>m.own.text).join('、');
    mark.dataset.do=alone?mark.own.do:'replan';
    mark.dataset.id=alone?mark.own.id:'';
    mark.title=text;
    mark.setAttribute('aria-label',text);
    // One stop for the Tab key is enough for all of them.
    mark.tabIndex=i===first?0:-1;
    const room=Math.min(24,x[i]-(x[first-1]??-Infinity),(x[last+1]??Infinity)-x[i]);
    mark.style.width=room+'px';
    mark.style.marginLeft=-room/2+'px';
  });
}
window.addEventListener('resize',placeTimeline);
// A folded panel has no width, so its strip is measured again when it opens.
document.addEventListener('click',event=>{ if(event.target.closest('.fold-toggle')) placeTimeline(); });
