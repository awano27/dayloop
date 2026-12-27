'use strict';

// Only the per-booking attestation lives in the ledger. Reply text stays
// in this document, keyed by the accepted task ID (never the task title).
const replyDrafts=new Map();
let latestReply=null;
const replyInfo=id=>data.portfolio.replies.find(r=>r.id===id);
const replyScope='本文はこのタブだけに残ります。再読み込み・終了で消えます。';
const replyWhen=r=>dateLabel(r.date)+' '+r.start+'〜'+r.end+' ・ '+choiceNames[r.choice];
function retainReply(result,text) {
  latestReply=result.task.id;
  replyDrafts.set(latestReply,text);
}
function replyButtons(r,inside=false) {
  const saved=replyDrafts.has(r.id);
  return `<div class="row">
    ${saved&&!inside?btn('reply-open','返信案を開く',r.id,'primary'):''}
    ${saved?btn('reply-copy','コピーする',r.id):''}
    ${r.recorded_at?'':btn('reply-record','返信したと記録',r.id,'plain')}</div>`;
}
function replyPanel(receiptOnly=false) {
  const pending=data.portfolio.replies.filter(r=>!r.recorded_at&&(!receiptOnly||r.id===latestReply));
  if(!pending.length) return '';
  const row=r=>`<div class="reply-item">
    <h3>${e(r.title)}</h3>
    <small>${e(replyWhen(r))}${latestReply!==r.id&&replyDrafts.has(r.id)?' ・ 未送信':''}</small>
    ${replyDrafts.has(r.id)?'':'<small>本文はこの画面に残っていません。送信状況を確認してください。</small>'}
    ${replyButtons(r)}</div>`;
  const shown=pending.find(r=>r.id===latestReply);
  const heading=shown?'予定を登録しました。返信は未送信です。':
    pending.every(r=>replyDrafts.has(r.id))?'未送信の返信案　'+pending.length+'件':'返信したか確認　'+pending.length+'件';
  return `<section id="reply-result" tabindex="-1" aria-labelledby="reply-heading">
    <h2 id="reply-heading">${heading}</h2>
    ${pending.slice(0,2).map(row).join('')}
    ${pending.length>2?`<details><summary>ほかの返信確認　${pending.length-2}件</summary>${pending.slice(2).map(row).join('')}</details>`:''}
    ${pending.some(r=>replyDrafts.has(r.id))?`<small>${replyScope}</small>`:''}
    <small>コピーだけでは返信済みになりません。</small>
    <span id="reply-feedback" role="status"></span></section>`;
}
function taskReply(t) {
  const r=replyInfo(t.id);
  if(!r) return '';
  const status=r.recorded_at?'返信済み（本人の記録） '+fmt(r.recorded_at):
    replyDrafts.has(r.id)?'返信は未送信です。':'返信したか確認してください。';
  return `<div class="reply-item"><strong>${e(status)}</strong>
    <small>${e(replyWhen(r))}</small>${replyButtons(r)}</div>`;
}
function openReply(r,back) {
  if(!replyDrafts.has(r.id)) throw Error('このタブに返信案がありません。');
  dialog('返信案を確認',`<h3>${e(r.title)}</h3><small>${e(replyWhen(r))}</small>
    <p>${r.recorded_at?'返信済み（本人の記録）':'返信は未送信です。Dayloopからは送信しません。'}</p>
    <label>返信案<textarea id="saved-reply" data-kept rows="6" maxlength="4000"></textarea></label>
    <small>${replyScope}</small>
    ${replyButtons(r,true)}<p id="saved-copy" role="status"></p>`,'',null,back);
  const field=$('saved-reply');
  field.back=back;
  field.value=replyDrafts.get(r.id);
  field.oninput=()=>{replyDrafts.set(r.id,field.value); $('saved-copy').textContent='';};
}
async function replyAction(action,id) {
  const r=replyInfo(id);
  if(!r) throw Error('予定を再表示してください。');
  const fromTask=$('editor').open?$('task-action')?.reopen||$('saved-reply')?.back:null;
  if(action==='reply-open') return openReply(r,fromTask);
  if(action==='reply-copy') {
    const text=replyDrafts.get(id);
    const inside=$('editor').open&&$('saved-reply');
    if(!text?.trim()) {
      if(!inside) openReply(r,fromTask);
      throw Error('コピーする本文を入力してください。');
    }
    try {
      await navigator.clipboard.writeText(text);
      const message=r.recorded_at?'コピーしました。':'コピーしました。返信は未送信です。';
      const feedback=inside?$('saved-copy'):$('editor').open?$('warning'):$('reply-feedback');
      if(feedback) feedback.textContent=message;
      notify(message);
    } catch {
      if(!inside) openReply(r,fromTask);
      $('saved-copy').textContent='自動コピーできませんでした。選択した本文を Ctrl+C でコピーするか、もう一度お試しください。';
      $('saved-reply').focus();
      $('saved-reply').select();
    }
    return;
  }
  if(action==='reply-record'&&!r.recorded_at) {
    const back=$('editor').open&&$('saved-reply')?()=>openReply(r,fromTask):fromTask;
    const op_id=newId();
    dialog('返信したことを記録しますか',`<h3>${e(r.title)}</h3><p>${e(replyWhen(r))}</p>
      <p>メールやチャットなどで返信を済ませた場合だけ記録してください。Dayloopからは送信しません。本文は台帳に保存しません。</p>`,
      '返信したと記録',()=>change('work_reply_record',{id,expected_revision:r.revision,confirmed:true,op_id},
        '返信済みと記録しました。送信は行っていません。'),back);
  }
}
