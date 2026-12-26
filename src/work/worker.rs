//! The restricted stdio peer can pick up one approved request using its
//! ticket. There is intentionally no queue listing, ledger query or approval.
use super::*;

pub(crate) fn specs() -> Vec<Value> {
    let s = json!({"type":"string"});
    let op = json!({"type":"string","description":"操作ごとに一意。再送時は同じ内容とIDを使う"});
    vec![
        spec(
            "worker_claim",
            "本人から渡された番号で承認済み依頼を1件取得",
            json!({"ticket":s,"op_id":op}),
            &["ticket", "op_id"],
            false,
        ),
        spec(
            "worker_start",
            "取得した依頼の実行開始を記録",
            json!({"claim_id":s,"op_id":op}),
            &["claim_id", "op_id"],
            false,
        ),
        spec(
            "worker_result",
            "成果物をテキストで返却。本人レビュー待ちにする",
            json!({"claim_id":s,"output":s,"op_id":op}),
            &["claim_id", "output", "op_id"],
            false,
        ),
        spec(
            "worker_fail",
            "取得した依頼の失敗を記録",
            json!({"claim_id":s,"error":s,"op_id":op}),
            &["claim_id", "error", "op_id"],
            false,
        ),
    ]
}

// A receipt is scoped to one ticket or claim. Even the original op ID cannot
// replay a private preview after the owner revokes or replaces the approval.
fn replay(
    store: &Store,
    scope: &str,
    op: &str,
    payload: &str,
    name: &str,
) -> Result<Option<Value>> {
    let prior:Option<(String,i64,String,String)>=store.connection().query_row(
        "SELECT job_id,round,payload,result FROM work_worker_operations WHERE scope=?1 AND op_id=?2",
        params![scope,op],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    let Some((id, round, original, result)) = prior else {
        return Ok(None);
    };
    ensure!(original == payload, "操作IDを確認してください");
    let row = find(store, jobs::KIND, &id)?.context("依頼を確認してください")?;
    ensure!(
        row["round"] == round && !matches!(jobs::state(&row)?, "draft" | "cancelled" | "returned"),
        "期限切れの操作です"
    );
    if name == "worker_claim" {
        ensure!(
            matches!(jobs::state(&row)?, "delegated" | "running"),
            "受領済みの処理です"
        );
    }
    if name == "worker_start" {
        ensure!(jobs::state(&row)? == "running", "実行が終了しています");
    }
    Ok(Some(serde_json::from_str(&result)?))
}

pub(crate) fn dispatch(store: &Store, name: &str, v: &Value) -> Result<Value> {
    validate(specs().into_iter(), name, v)?;
    let claim = name == "worker_claim";
    let scope = text(v, if claim { "ticket" } else { "claim_id" })?;
    let op = text(v, "op_id")?;
    let payload = json!([name, v]).to_string();
    store.write_atomic(||{
        if let Some(result)=replay(store,scope,op,&payload,name)? {
            return Ok(result);
        }
        let key=if claim {"$.ticket"}else{"$.claim_id"};
        let raw:String=store.connection().query_row(
            "SELECT data FROM work_records WHERE kind='ai_job' AND json_extract(data,?1)=?2",
            params![key,scope],|r|r.get(0))?;
        let mut row:Value=serde_json::from_str(&raw)?;
        let mut note=None;
        let (action,next)=match (jobs::state(&row)?,name) {
            ("approved","worker_claim")=>{
                jobs::ready(store,&row)?;
                row["ticket"]=Value::Null;
                row["claim_id"]=json!(uid());
                ("claim","delegated")
            },
            ("delegated","worker_start")=>("start","running"),
            ("running","worker_result")=>{
                let output=v["output"].as_str().context("成果物が必要です")?;
                ensure!(!output.trim().is_empty() && output.len()<=32768,"成果物の長さを確認してください");
                row["output"]=json!(output);
                row["claim_id"]=Value::Null;
                ("result","received")
            },
            ("delegated"|"running","worker_fail")=>{
                note=Some(text(v,"error")?);
                row["feedback"]=json!(note);
                row["claim_id"]=Value::Null;
                ("fail","failed")
            },
            _=>bail!("この状態では処理できません"),
        };
        row["state"]=json!(next);
        let saved=save(store,jobs::KIND,action,row,note,None)?;
        let response=if claim {
            // A strict outbound allowlist, independent of the owner schema.
            json!({"claim_id":saved["claim_id"],"share":{
                "instruction":saved["share"]["instruction"],"excerpt":saved["share"]["excerpt"]}})
        } else {
            json!({"state":next})
        };
        store.connection().execute(
            "INSERT INTO work_worker_operations(scope,op_id,job_id,round,payload,result) VALUES(?1,?2,?3,?4,?5,?6)",
            params![scope,op,text(&saved,"id")?,saved["round"].as_i64(),payload,response.to_string()])?;
        Ok(response)
    })
}
