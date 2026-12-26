'use strict';

// Work exclusively on the supplied report snapshots and the text in this tab.
// A task can contribute several rows (e.g. both planned and consult). Names
// and even generated lines can be identical for two different tasks.
const reportDiff=(()=>{
  const emptyLine='該当する記録なし';
  const keyOf=row=>JSON.stringify([row.kind,row.id]);
  const bucket=(map,key)=>{ if(!map.has(key)) map.set(key,[]); return map.get(key); };
  const sameScope=(a,b)=>['kind','date','project_id','from','to'].every(k=>(a[k]??'')===(b[k]??''));
  function groups(report) {
    const map=new Map();
    for(const section of report.sections) {
      for(const row of section.rows) {
        bucket(map,keyOf(row)).push({row,section:section.key,label:section.label,line:'・'+row.line});
      }
    }
    return map;
  }
  function signature(items) {
    return JSON.stringify(items.map(x=>[x.section,x.line,x.row.evidence,x.row.source,x.row.at]));
  }

  // Match the nth equal line inside its own section. If an occurrence was
  // edited or removed, never silently choose a different same-name task.
  function locate(report,lines) {
    const headers=report.sections.map(s=>'【'+s.label+'】');
    const positions=headers.map(h=>lines.indexOf(h));
    const ranges=new Map();
    if(positions.some((p,i)=>p<0||lines.lastIndexOf(headers[i])!==p||i>0&&p<=positions[i-1])) return null;
    for(const [i,s] of report.sections.entries()) {
      const from=positions[i]+1, end=positions[i+1]??lines.length;
      const generated=new Map(),actual=new Map(),unmatched=[];
      for(const row of s.rows) bucket(generated,'・'+row.line).push(row);
      for(let n=from;n<end;n++) {
        bucket(actual,lines[n]).push(n);
        if(lines[n].trim()&&lines[n]!==emptyLine&&!generated.has(lines[n])) unmatched.push(n);
      }
      const indexes=new Map();
      for(const [line,rows] of generated) {
        const occurrences=actual.get(line)||[];
        if(occurrences.length===rows.length) rows.forEach((r,n)=>indexes.set(r,occurrences[n]));
      }
      ranges.set(s.key,{from,end,actual,generated,indexes,unmatched});
    }
    return ranges;
  }

  function changes(base,latest,value,kept=new Map()) {
    if(!base||!latest||!sameScope(base,latest)) return [];
    const old=groups(base), fresh=groups(latest), lines=value.split('\n');
    const ranges=locate(base,lines);
    const out=[];
    for(const id of new Set([...old.keys(),...fresh.keys()])) {
      const previous=old.get(id)||[], next=fresh.get(id)||[];
      const sig=signature(next);
      if(kept.get(id)===sig||signature(previous)===sig) continue;
      const added=next.slice(),removed=[];
      for(const row of previous) {
        const match=added.findIndex(x=>x.section===row.section&&x.line===row.line);
        if(match>=0) added.splice(match,1);
        else removed.push(row);
      }
      // An evidence-only update does not change what the person would copy.
      if(!added.length&&!removed.length) continue;
      const item=(next[0]||previous[0]).row;
      let conflict=!ranges;
      const matched=new Map(),ambiguous=[];
      for(const x of removed) {
        if(!ranges) break;
        const range=ranges.get(x.section);
        const pos=range.indexes.get(x.row);
        if(pos!==undefined) { matched.set(x,pos); continue; }
        conflict=true;
        const candidates=range.unmatched.filter(n=>lines[n].startsWith(x.line));
        const original=range.generated.get(x.line);
        if(candidates.length===1&&original.length===1&&
            ![...matched.values()].includes(candidates[0])) {
          matched.set(x,candidates[0]);
        } else if(range.actual.has(x.line)||range.unmatched.length) {
          // A user may have replaced the entire sentence, including its
          // bullet and title. Do not infer that a missing label was deleted.
          ambiguous.push({row:x,positions:[...(range.actual.get(x.line)||[]),...range.unmatched]});
        }
      }
      const completed=item.kind==='task'&&added.some(x=>x.section==='done');
      out.push({id,sig,item,previous,next,added,removed,completed,conflict,matched,ambiguous,
        invalidHeaders:!ranges,ranges,lines});
    }
    return out.sort((a,b)=>Number(b.completed)-Number(a.completed));
  }

  function apply(base,change,choices=new Map()) {
    const {id,added,removed,matched,ranges,lines}=change;
    if(!ranges) throw Error('本文の見出しが変わりました。元の見出しに戻すか「今の文面を使う」を選んでください。');
    for(const {row,positions} of change.ambiguous) {
      const index=choices.get(row);
      if(index!==-1&&!positions.includes(index)) throw Error('置き換える行を選んでください。');
    }
    const result=lines.slice(), sections=[];
    const insert=new Map();
    for(const s of base.sections) {
      const range=ranges.get(s.key);
      const positions=removed.filter(x=>x.section===s.key)
        .map(x=>choices.has(x)?choices.get(x):matched.get(x)).filter(n=>n!==undefined&&n>=0).sort((a,b)=>a-b);
      if(new Set(positions).size!==positions.length) throw Error('同じ行が複数回選択されています。');
      const rows=s.rows.filter(row=>keyOf(row)!==id);
      const updated=change.next.filter(x=>x.section===s.key).map(x=>x.row);
      const original=s.rows.findIndex(row=>keyOf(row)===id);
      rows.splice(original<0?rows.length:original,0,...updated);
      sections.push({...s,rows});
      // Don't duplicate a new line the person has already entered by hand.
      const surplus=new Map();
      const additions=[];
      for(const x of added.filter(x=>x.section===s.key)) {
        if(!surplus.has(x.line)) surplus.set(x.line,Math.max(0,
          (range.actual.get(x.line)?.length||0)-(range.generated.get(x.line)?.length||0)));
        if(surplus.get(x.line)) surplus.set(x.line,surplus.get(x.line)-1);
        else additions.push(x.line);
      }
      for(const pos of positions) result[pos]=additions.shift()??null;
      const placeholder=range.actual.get(emptyLine)?.[0];
      if(!rows.length&&positions.length&&placeholder===undefined&&
        !result.slice(range.from,range.end).some(line=>line?.trim())) result[positions[0]]=emptyLine;
      if(!s.rows.length&&placeholder!==undefined&&rows.length) result[placeholder]=additions.shift()??null;
      if(additions.length) {
        const known=[...range.indexes.values()];
        const pos=known.length?Math.max(...known)+1:range.from;
        insert.set(pos,additions);
      }
    }
    const body=[];
    for(let n=0;n<=result.length;n++) {
      if(insert.has(n)) body.push(...insert.get(n));
      if(n<result.length&&result[n]!==null) body.push(result[n]);
    }
    return {text:body.join('\n'),base:{...base,sections}};
  }
  return {changes,apply,sameScope};
})();
