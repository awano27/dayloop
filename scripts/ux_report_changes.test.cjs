// Run with node --test scripts/ux_report_changes.test.cjs. No npm dependencies.
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const script = fs.readFileSync(path.join(__dirname,'../src/dashboard/report_changes.js'),'utf8');
const diff = vm.runInNewContext(script+'\nreportDiff');
const task=(id,line,kind='task')=>({id,kind,label:'原稿',line,source:'manual',evidence:'台帳'});
const baseTask=task('a','原稿（予定）'), doneTask=task('a','原稿（完了）');
const draft=(planned=[],done=[],consult=[])=>({
  date:'2026-12-26', kind:'standup',project_id:'p',from:'2026-12-25',to:'2026-12-26',
  sections:[{key:'done',label:'完了実績',rows:done},{key:'planned',label:'予定',rows:planned},
    {key:'consult',label:'相談事項',rows:consult}]
});
const body=r=>r.sections.map(s=>'【'+s.label+'】\n'+(s.rows.map(x=>'・'+x.line).join('\n')||'該当する記録なし')).join('\n\n');
const source=draft([baseTask]), target=draft([],[doneTask]);
const marker='営業部にも共有予定です。';
test('an unrelated edit or re-ordered collection causes no prompt',()=>{
  const other=task('b','資料（予定）');
  const before=draft([baseTask,other]);
  assert.equal(diff.changes(before,draft([other,baseTask]),body(before)+marker).length,0);
  for(const k of ['project_id','kind','date','from','to'])
    assert.equal(diff.changes(source,{...target,[k]:'elsewhere'},body(source)).length,0);
});
test('changing a task never consumes another kind with the same ID',()=>{
  const wait=task('a','返答を確認','commitment');
  const before=draft([baseTask,wait]), after=draft([wait],[doneTask]);
  const [c]=diff.changes(before,after,body(before)+'\n'+marker);
  const saved=diff.apply(before,c);
  assert.equal(saved.text,body(after)+'\n'+marker);
  assert.equal(diff.changes(saved.base,after,saved.text).length,0);
});
test('a changed task can have multiple rows and untouched personal text',()=>{
  const risk=task('a','原稿の納期を相談');
  const before=draft([baseTask],[],[risk,task('a','残りを確認')]);
  const [change]=diff.changes(before,target,body(before)+'\n\n'+marker+'  \n');
  assert.equal(change.removed.length,3);
  assert.equal(change.conflict,false);
  assert.equal(diff.apply(before,change).text,body(target).replace('【相談事項】\n該当する記録なし','【相談事項】')+'\n\n'+marker+'  \n');
});
test('manual plans prevent an empty section marker after the last task completes',()=>{
  for(const note of ['・来週の会議準備','来週の会議準備']) {
    const text=body(source).replace('・原稿（予定）','・原稿（予定）\n'+note);
    const [change]=diff.changes(source,target,text);
    assert.equal(diff.apply(source,change).text,body(target).replace('【予定】\n該当する記録なし','【予定】\n'+note));
  }
});
test('a kept version stays quiet until the source changes again',()=>{
  const text=body(source).replace(baseTask.line,marker);
  const [c]=diff.changes(source,target,text);
  assert.equal(c.conflict,true);
  const kept=new Map([[c.id,c.sig]]);
  assert.equal(diff.changes(source,target,text,kept).length,0);
  assert.equal(diff.changes(source,draft([],[task('a','訂正後の完了')]),text,kept).length,1);
});
test('a missing or doubled heading is a conflict and cannot erase text',()=>{
  for(const heading of ['変更した見出し','【予定】\n【予定】']) {
    const [c]=diff.changes(source,target,body(source).replace('【予定】',heading));
    assert.equal(c.invalidHeaders,true);
    assert.throws(()=>diff.apply(source,c),/見出し/);
  }
});
test('same titles retain ordinal position or require a choice',()=>{
  const twin=task('b',baseTask.line);
  const before=draft([baseTask,twin]), after=draft([baseTask],[task('b',doneTask.line)]);
  const row='・'+baseTask.line;
  const [c]=diff.changes(before,after,body(before).replace(row,row+'\n'+marker));
  assert.equal(c.conflict,false);
  assert.ok(diff.apply(before,c).text.includes(row+'\n'+marker+'\n\n'));
  const [missing]=diff.changes(before,after,body(before).replace(row,''));
  assert.equal(missing.conflict,true);
  assert.equal(missing.ambiguous.length,1);
  assert.ok(diff.apply(before,missing,new Map([[missing.ambiguous[0].row,-1]])).text.includes(row));
});
test('manually entered new content is not duplicated',()=>{
  const text=body(source).replace('該当する記録なし','・'+doneTask.line);
  const [c]=diff.changes(source,target,text);
  assert.equal(diff.apply(source,c).text,body(target));
});
test('a completely rewritten line is matched by the person, not by guessing',()=>{
  for(const prefix of ['・','']) {
    const rewritten=prefix+'校正を依頼する予定';
    const text=body(source).replace('・'+baseTask.line,rewritten+'\n'+marker);
    const [c]=diff.changes(source,target,text);
    const [ambiguous]=c.ambiguous;
    assert.equal(c.conflict,true);
    assert.throws(()=>diff.apply(source,c),/選んで/);
    const pos=c.lines.indexOf(rewritten);
    assert.ok(ambiguous.positions.includes(pos));
    const updated=diff.apply(source,c,new Map([[ambiguous.row,pos]])).text;
    assert.ok(!updated.includes(rewritten)&&updated.includes(marker)&&updated.includes(doneTask.line));
    const kept=diff.apply(source,c,new Map([[ambiguous.row,-1]])).text;
    assert.ok(kept.includes(rewritten)&&kept.includes(marker));
  }
});
test('changes applied in either order preserve prose and section structure',()=>{
  const before=draft([baseTask,task('b','確認（予定）')]);
  const after=draft([],[doneTask,task('b','確認（完了）')]);
  for(const first of [0,1]) {
    let data={text:body(before)+'\n'+marker,base:before};
    for(const i of [first,0]) data=diff.apply(data.base,diff.changes(data.base,after,data.text)[i]);
    assert.ok(data.text.endsWith(marker));
    assert.equal(data.text.match(/（完了）/g).length,2);
    assert.equal(data.text.match(/該当する記録なし/g).length,2);
    assert.equal(diff.changes(data.base,after,data.text).length,0);
  }
});
